//! Automatic lookups follow the visible selection, not discovery or launch.
//! Like RetroArch 69a4f0e (gfx/gfx_thumbnail.c), let fast scrolling settle
//! first. Never put network I/O on the ordered library writer.
pub(super) mod client;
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

type Window<'a> = [Option<&'a Game>; 3];

impl Page {
    // Never wrap to a distant end of the list or look through a folder.
    fn metadata_games(&self, nearby: bool) -> Window<'_> {
        let (Some(Entry::Game(selected)), Listing::Ready(entries)) =
            (self.selected(), &self.listing)
        else {
            return [None; 3];
        };
        let neighbour = |index: usize| match entries.get(index) {
            Some(Entry::Game(game)) if nearby => Some(game),
            _ => None,
        };
        [
            Some(selected),
            neighbour(self.index + 1),
            self.index.checked_sub(1).and_then(neighbour),
        ]
    }
}

impl Browser {
    /// Request automatic Retroflux DB metadata for the selected game only.
    /// Call when visibility or selection changes. This authorizes sending the
    /// system ID and filename stem and adding missing data to the shared ES-DE
    /// library. Poll while [loading](Self::loading) and at
    /// [retry deadlines](Self::metadata_deadline). Browsers that never request
    /// metadata stay entirely local.
    pub fn request_metadata(&mut self, visible: bool) {
        self.schedule_metadata(visible, false);
    }

    /// Like [Self::request_metadata], also authorizing the immediately following
    /// and preceding game rows. The selected game has priority after scrolling.
    pub fn request_nearby_metadata(&mut self, visible: bool) {
        self.schedule_metadata(visible, true);
    }

    fn schedule_metadata(&mut self, visible: bool, nearby: bool) {
        let games = if visible {
            self.page.metadata_games(nearby)
        } else {
            [None; 3]
        };
        self.metadata
            .select(games, self.saves.as_ref(), Instant::now());
    }

    /// Wake for a deferred retry even when there is no other work to poll.
    pub fn metadata_deadline(&self) -> Option<Instant> {
        // A retry cannot start during a lookup. Don't leave an expired wake
        // deadline spinning while the current request is still in flight.
        self.metadata.retry.filter(|_| !self.metadata.busy)
    }

    pub(super) fn poll_metadata(&mut self) {
        if self.metadata.targets.is_empty() {
            return;
        }
        let games = self.page.metadata_games(self.metadata.targets.len() > 1);
        if !self.metadata.matches(games) {
            self.request_metadata(false);
            return;
        }
        if let Some((game, data)) = self.metadata.poll(games, &self.catalog, Instant::now()) {
            let path = game.path.clone();
            if !self.queue_edit(game, saves::Edit::Metadata(Box::new(data))) {
                self.metadata.write_failed(&path);
            }
        }
    }
}

struct Target {
    // Keep the token only while this game stays inside the authorized window.
    path: Arc<PathBuf>,
    state: State,
}

#[derive(PartialEq, Eq)]
enum State {
    Waiting,
    Finished,
    RetryWrite,
}

#[derive(Default)]
pub(super) struct Downloads {
    targets: Vec<Target>,
    due: Option<Instant>,
    worker: Option<Worker>,
    busy: bool,
    retry_after: Option<Instant>,
    retry: Option<Instant>,
    retried: bool,
    recent: VecDeque<blake3::Hash>,
}

impl Downloads {
    fn matches(&self, games: Window<'_>) -> bool {
        self.targets
            .iter()
            .map(|t| &*t.path)
            .eq(games.into_iter().flatten().map(|g| &g.path))
    }

    fn select(&mut self, games: Window<'_>, saves: Option<&Saves>, now: Instant) {
        if self.matches(games) {
            return;
        }
        let old = std::mem::take(&mut self.targets);
        for game in games.into_iter().flatten() {
            let path = old
                .iter()
                .find(|t| *t.path == game.path)
                .map(|t| t.path.clone())
                .unwrap_or_else(|| Arc::new(game.path.clone()));
            let waiting = !self
                .recent
                .contains(&blake3::hash(path.as_os_str().as_encoded_bytes()))
                && !saves.is_some_and(|s| s.saving_metadata(&path));
            let state = if waiting {
                State::Waiting
            } else {
                State::Finished
            };
            self.targets.push(Target { path, state });
        }
        self.due = None;
        self.retry = None;
        self.retried = false;
        if self.targets.iter().any(|t| t.state == State::Waiting) {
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
        if !self.retried
            && let Some(target) = self.targets.iter_mut().find(|t| *t.path == path)
        {
            target.state = State::RetryWrite;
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
        self.due.is_some() || (self.busy && !self.targets.is_empty())
    }

    fn poll(
        &mut self,
        games: Window<'_>,
        catalog: &Catalog,
        now: Instant,
    ) -> Option<(Game, Enrichment)> {
        let result = if self.busy {
            self.receive(games, now)
        } else {
            None
        };
        if !self.busy {
            // Start the next lookup without waiting for this game's XML write.
            self.dispatch(games, catalog, now);
        }
        result
    }

    fn receive(&mut self, games: Window<'_>, now: Instant) -> Option<(Game, Enrichment)> {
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
        if matches!(result, Err(Failure::Service)) {
            self.back_off(now);
            return None;
        }
        let path = token.upgrade()?;
        let (target, game) = self
            .targets
            .iter_mut()
            .zip(games.into_iter().flatten())
            .find(|(t, _)| Arc::ptr_eq(&t.path, &path))?;
        target.state = State::Finished;
        if !self.targets.iter().any(|t| t.state == State::Waiting) {
            self.due = None;
        }
        // A storage error is not evidence of local metadata. Try again on a later visit.
        let data = result.ok()?;
        if data.is_none() {
            self.remember(&path);
        }
        Some((game.clone(), data?))
    }

    fn dispatch(&mut self, games: Window<'_>, catalog: &Catalog, now: Instant) {
        if self.retry.is_some_and(|at| now >= at) {
            self.retry = None;
            self.retried = true;
            for target in &mut self.targets {
                if target.state == State::RetryWrite {
                    target.state = State::Waiting;
                }
            }
            self.due = Some(now);
        }
        if self.due.is_some_and(|at| now >= at) {
            let Some((target, game)) = self
                .targets
                .iter()
                .zip(games.into_iter().flatten())
                .find(|(t, _)| t.state == State::Waiting)
            else {
                self.due = None;
                return;
            };
            if self.worker.is_none() {
                let mut client = None;
                self.worker = Worker::start(catalog.clone(), move |system, stem, token| {
                    client
                        .get_or_insert_with(client::Client::default)
                        .lookup(system, stem, || token.upgrade().is_some())
                });
            }
            let token = Arc::downgrade(&target.path);
            self.busy = self
                .worker
                .as_ref()
                .is_some_and(|worker| worker.requests.try_send((token, game.clone())).is_ok());
            if !self.busy {
                self.worker = None;
                self.back_off(now);
            }
        }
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
