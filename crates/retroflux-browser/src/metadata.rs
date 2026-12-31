//! Automatic lookups follow the visible selection, not discovery or launch.
//! Like RetroArch 69a4f0e (gfx/gfx_thumbnail.c), let fast scrolling settle
//! first. Never put network I/O on the ordered library writer.
mod client;
#[cfg(test)]
mod tests;

use super::*;
use retroflux_library::{Enrichment, content_stem};
use std::collections::VecDeque;
use std::sync::Weak;
use std::time::Instant;

const SETTLE: Duration = Duration::from_millis(300);
const BACKOFF: Duration = Duration::from_secs(60);
const RECENT: usize = 256;

impl Browser {
    /// Request automatic Retroflux DB metadata for a visible game. Call when
    /// visibility or selection changes. This authorizes sending the system ID
    /// and filename stem and adding missing data to the shared ES-DE library.
    /// Poll while [loading](Self::loading) and at [retry deadlines](Self::metadata_deadline).
    /// Browsers that never call this method stay entirely local.
    pub fn request_metadata(&mut self, visible: bool) {
        let game = match self.page.selected() {
            Some(Entry::Game(game)) if visible => Some(game),
            _ => None,
        };
        self.metadata.select(game, Instant::now());
    }

    /// Wake for a deferred retry even when there is no other work to poll.
    pub fn metadata_deadline(&self) -> Option<Instant> {
        self.metadata.retry
    }

    pub(super) fn poll_metadata(&mut self) {
        let Some(Entry::Game(game)) = self.page.selected() else {
            self.request_metadata(false);
            return;
        };
        if self.metadata.selected.as_deref() != Some(&game.path) {
            self.request_metadata(false);
            return;
        }
        if let Some(data) = self.metadata.poll(game, &self.catalog, Instant::now()) {
            let game = game.clone();
            let path = game.path.clone();
            if !self.queue_edit(game, saves::Edit::Metadata(Box::new(data))) {
                self.metadata.write_failed(&path);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Downloads {
    // A new token invalidates even a request for the same path after Back.
    selected: Option<Arc<PathBuf>>,
    due: Option<Instant>,
    worker: Option<Worker>,
    busy: bool,
    retry_after: Option<Instant>,
    retry: Option<Instant>,
    retried: bool,
    recent: VecDeque<blake3::Hash>,
}

impl Downloads {
    fn select(&mut self, game: Option<&Game>, now: Instant) {
        if self.selected.as_deref() == game.map(|g| &g.path) {
            return;
        }
        self.selected = game.map(|g| Arc::new(g.path.clone()));
        self.due = None;
        self.retry = None;
        self.retried = false;
        if let Some(path) = &self.selected
            && !self
                .recent
                .contains(&blake3::hash(path.as_os_str().as_encoded_bytes()))
        {
            if self.retry_after.is_some_and(|at| at > now + SETTLE) {
                self.retry = self.retry_after;
            } else {
                self.due = Some(now + SETTLE);
            }
        }
    }

    pub(super) fn remember(&mut self, path: &Path) {
        self.recent
            .push_front(blake3::hash(path.as_os_str().as_encoded_bytes()));
        self.recent.truncate(RECENT);
    }

    pub(super) fn write_failed(&mut self, path: &Path) {
        // Don't penalize other games for a busy writer or a read-only list.
        if self
            .selected
            .as_deref()
            .is_some_and(|selected| selected == path)
            && !self.retried
        {
            self.retry = Some(Instant::now() + BACKOFF);
        }
    }

    fn back_off(&mut self, now: Instant) {
        let at = now + BACKOFF;
        self.retry_after = Some(at);
        // One retry per selection, not a periodic request from an idle device.
        self.retry = (!self.retried).then_some(at);
        self.due = None;
    }

    pub(super) fn pending(&self) -> bool {
        self.due.is_some() || (self.busy && self.selected.is_some())
    }

    fn poll(&mut self, game: &Game, catalog: &Catalog, now: Instant) -> Option<Enrichment> {
        if self.busy {
            let (token, result) = match self.worker.as_ref()?.results.try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.busy = false;
                    self.back_off(now);
                    return None;
                }
            };
            self.busy = false;
            match result {
                // Unreadable storage is neither a provider outage nor evidence
                // of local data. Allow a fresh check on the next visit.
                Err(Failure::Storage) => (),
                Err(Failure::Service) => self.back_off(now),
                Ok(data) if token.upgrade().is_some() => {
                    if data.is_none() {
                        self.remember(&game.path);
                    }
                    return data;
                }
                Ok(_) => (),
            }
        }
        if self.retry.is_some_and(|at| now >= at) {
            self.retry = None;
            self.retried = true;
            self.due = Some(now);
        }
        if self.due.is_some_and(|at| now >= at) {
            self.due = None;
            if self.worker.is_none() {
                let mut client = None;
                self.worker = Worker::start(catalog.clone(), move |system, stem, token| {
                    client
                        .get_or_insert_with(client::Client::default)
                        .lookup(system, stem, || token.upgrade().is_some())
                });
            }
            let token = Arc::downgrade(self.selected.as_ref()?);
            self.busy = self
                .worker
                .as_ref()
                .is_some_and(|worker| worker.requests.try_send((token, game.clone())).is_ok());
            if !self.busy {
                self.worker = None;
                self.back_off(now);
            }
        }
        None
    }
}

type Token = Weak<PathBuf>;
type Lookup = Result<Option<Enrichment>, ()>;

enum Failure {
    Storage,
    Service,
}

type Reply = Result<Option<Enrichment>, Failure>;

struct Worker {
    requests: mpsc::SyncSender<(Token, Game)>,
    results: Receiver<(Token, Reply)>,
}

impl Worker {
    fn start(
        catalog: Catalog,
        mut lookup: impl FnMut(&str, &str, &Token) -> Lookup + Send + 'static,
    ) -> Option<Self> {
        let (requests, jobs) = mpsc::sync_channel::<(Token, Game)>(1);
        let (send, results) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("retroflux-metadata".into())
            .spawn(move || {
                for (token, game) in jobs {
                    let result = catalog
                        .needs_metadata(&game)
                        .map_err(|_| Failure::Storage)
                        .and_then(|eligible| {
                            if eligible
                                && token.upgrade().is_some()
                                && let Some(stem) =
                                    content_stem(&game.path).and_then(|s| s.to_str())
                            {
                                lookup(&game.system.id, stem, &token).map_err(|_| Failure::Service)
                            } else {
                                Ok(None)
                            }
                        });
                    if send.send((token, result)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { requests, results })
    }
}
