//! Default All Games is a leaf. Keep one worker per browser (not per visit),
//! and only the visible rows and a small navigation halo on the UI side
//! unless a failed reconciliation requires an ordinary partial listing.
use super::*;
use retroflux_library::{AllGamesView, System};
use std::collections::BTreeMap;
use std::sync::Mutex;
use virtual_list::Worker;

#[cfg(test)]
mod tests;

const HALO: usize = 16;
// The largest theme grid is 32x32 plus a partially clipped row.
const MAX_VISIBLE: usize = 32 * 33;

#[derive(Clone)]
enum Anchor {
    First,
    Identity(String, PathBuf),
    History(blake3::Hash),
}

#[derive(Clone)]
enum Target {
    Open(Anchor),
    Group { index: usize, forward: bool },
    Fill(Vec<usize>),
}

struct Batch {
    focus: Option<usize>,
    listing: Listing,
    partial: bool,
}

// Surveys can be the first consumer, or race the first visit. Serialize only
// opening/maintenance on their workers, never polling or ordinary movement.
#[derive(Clone, Default)]
pub(super) struct ManagedIndex(Arc<Mutex<bool>>);

impl ManagedIndex {
    pub(super) fn open(
        &self,
        catalog: &Catalog,
        extensions: &[&str],
    ) -> io::Result<Option<AllGamesView>> {
        let mut reconciled = self.0.lock().map_err(|_| io::ErrorKind::Other)?;
        if *reconciled {
            match catalog.all_games_view(extensions, HALO) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                result => return result.map(Some),
            }
        }
        // A persisted order alone says nothing about changes between sessions.
        *reconciled = false;
        match catalog.index_all_games(extensions) {
            Ok(_) => *reconciled = true,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Err(error),
            // The index is all-or-nothing. Ordinary reads can skip bad systems
            // without switching away from the working catalog.
            Err(_) => return Ok(None),
        }
        match catalog.all_games_view(extensions, HALO) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err(io::ErrorKind::WouldBlock.into())
            }
            result => result.map(Some),
        }
    }
}

fn fallback(catalog: &Catalog, extensions: &[&str], anchor: &Anchor) -> io::Result<Batch> {
    let report = catalog.all_games_report(extensions)?;
    let focus = report.games.iter().position(|game| match anchor {
        Anchor::First => true,
        Anchor::Identity(system, path) => {
            game.system.id == *system
                && game.path.strip_prefix(&game.system.root).ok() == Some(path.as_path())
        }
        Anchor::History(key) => {
            history::game_key(game.path.strip_prefix(catalog.root()).unwrap_or(&game.path)) == *key
        }
    });
    let page = PageRead::games(report);
    Ok(Batch {
        focus: Some(focus.unwrap_or(0)),
        listing: Listing::Ready(page.entries),
        partial: page.partial,
    })
}

pub(super) struct Indexed {
    worker: Worker<Target, Batch>,
    pub(super) managed: Option<ManagedIndex>,
    retries: usize,
    pending: Option<Target>,
    last: Anchor,
    last_index: usize,
    pending_group: Option<bool>,
    visible: Vec<usize>,
}

fn halo(index: usize, total: usize, radius: usize) -> std::ops::Range<usize> {
    index.saturating_sub(radius)..(index + radius + 1).min(total)
}

fn read(view: &mut AllGamesView, target: Target) -> io::Result<Batch> {
    let total = view.len();
    let mut window = Window {
        total,
        revision: view.revision(),
        rows: BTreeMap::new(),
    };
    let focus = match &target {
        Target::Open(anchor) => Some(match anchor {
            Anchor::First => 0,
            Anchor::Identity(system, path) => view.position(system, path)?.unwrap_or(0),
            Anchor::History(key) => view
                .find_path(|path| history::game_key(path) == *key)?
                .unwrap_or(0),
        }),
        Target::Group { index, forward } => Some(view.title_group(*index, *forward)?),
        Target::Fill(_) => None,
    };
    let indices = match target {
        Target::Fill(indices) => indices,
        _ => halo(focus.unwrap(), total, HALO).collect(),
    };
    // Cards determine identity. Materialize only missing rows so that artwork,
    // metadata, actions and launch all see the same exact game snapshot.
    let mut remaining = indices.as_slice();
    while let Some(&first) = remaining.first() {
        let cards = view.show(first)?.to_vec();
        if cards.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        while let Some(&index) = remaining.first()
            && let Some(card) = cards.get(index - first)
        {
            window.rows.insert(index, Entry::Game(view.game(card)?));
            remaining = &remaining[1..];
        }
    }
    Ok(Batch {
        focus,
        listing: Listing::Window(window),
        partial: false,
    })
}

impl Indexed {
    fn new(worker: Worker<Target, Batch>, managed: Option<ManagedIndex>) -> Self {
        Self {
            worker,
            managed,
            retries: 0,
            pending: None,
            last: Anchor::First,
            last_index: 0,
            pending_group: None,
            visible: Vec::new(),
        }
    }

    pub(super) fn shutdown(self, deadline: std::time::Instant) -> io::Result<()> {
        self.worker.stop_until(deadline)
    }

    fn submit(&mut self, target: Target) {
        self.retries = 0;
        self.send(target);
    }

    fn send(&mut self, target: Target) {
        let reopen = matches!(target, Target::Open(_));
        self.worker.submit(target.clone(), reopen);
        self.pending = Some(target);
    }
}

impl Browser {
    /// Use an already open working catalog for every read and edit. Default
    /// All Games requires a complete index for `extensions`; no implicit scan
    /// or XML fallback. The caller owns maintenance and final publication.
    pub fn indexed(catalog: Catalog, local_base: PathBuf, extensions: &[&str]) -> io::Result<Self> {
        if !catalog.defers_publication() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let worker = Worker::new(catalog.clone(), extensions, HALO, read)?;
        let mut browser = Self::with_catalog(catalog, local_base, extensions);
        browser.indexed = Some(Indexed::new(worker, None));
        Ok(browser)
    }

    pub(super) fn enable_managed_index(&mut self) -> io::Result<()> {
        let catalog = self.catalog.clone();
        let extensions = self.extensions.clone();
        let managed = ManagedIndex::default();
        let index = managed.clone();
        let mut view = None;
        let worker = Worker::spawn(move |target, _| {
            if let Target::Open(anchor) = &target {
                let extensions: Vec<_> = extensions.iter().map(String::as_str).collect();
                view = index.open(&catalog, &extensions)?;
                if view.is_none() {
                    return fallback(&catalog, &extensions, anchor);
                }
            }
            read(view.as_mut().ok_or(io::ErrorKind::WouldBlock)?, target)
        })?;
        self.indexed = Some(Indexed::new(worker, Some(managed)));
        Ok(())
    }

    fn indexed_page(&self) -> bool {
        self.indexed.is_some()
            && self.page.location == Location::AllGames
            && self.page.arrange == Arrange::Default
    }

    pub(super) fn indexed_loading(&self) -> bool {
        self.indexed_page()
            && self
                .indexed
                .as_ref()
                .is_some_and(|state| state.pending.is_some())
    }

    pub(super) fn start_indexed(&mut self) -> bool {
        if !self.indexed_page() {
            return false;
        }
        let key = history::location_key(&Location::AllGames);
        let saved = self
            .history
            .as_mut()
            .and_then(History::take_game_cursor)
            .map(Anchor::History);
        let anchor = saved
            .or_else(|| {
                let (_, path) = self.cursors.iter().find(|(k, _)| *k == key)?;
                let mut parts = path.strip_prefix(&self.root).ok()?.components();
                let system = System::new(
                    self.root.join(parts.next()?),
                    self.catalog.data_dir().to_owned(),
                );
                Some(Anchor::Identity(system.id, parts.as_path().to_owned()))
            })
            .unwrap_or(Anchor::First);
        let state = self.indexed.as_mut().unwrap();
        state.pending_group = None;
        state.last = anchor.clone();
        state.submit(Target::Open(anchor));
        self.page.listing = Listing::Reading;
        true
    }

    fn anchor(&mut self) {
        if let Some(Entry::Game(game)) = self.page.selected()
            && let Some(state) = &mut self.indexed
        {
            state.last_index = self.page.index;
            state.last = Anchor::Identity(
                game.system.id.clone(),
                game.path
                    .strip_prefix(&game.system.root)
                    .unwrap()
                    .to_owned(),
            );
        }
    }

    pub(super) fn moved(&mut self) {
        if !matches!(self.page.listing, Listing::Window(_)) {
            return;
        }
        self.anchor();
        // A direct move supersedes a group jump. A fill never moves focus.
        let state = self.indexed.as_mut().unwrap();
        state.pending_group = None;
        match state.pending {
            Some(Target::Group { .. }) => state.pending = None,
            Some(Target::Open(_)) => state.submit(Target::Open(state.last.clone())),
            _ => (),
        }
        self.request_rows(&[]);
    }

    /// Request visible logical rows, including wrapped carousel tiles. Safe
    /// to repeat every frame. Fully resident pages need no extra work.
    pub fn request_rows(&mut self, visible: &[usize]) {
        let Listing::Window(window) = &self.page.listing else {
            return;
        };
        let state = self.indexed.as_mut().unwrap();
        let missing = |i: &usize| *i < window.total && !window.rows.contains_key(i);
        let visible = &visible[..visible.len().min(MAX_VISIBLE)];
        if !visible.iter().any(missing)
            && !halo(self.page.index, window.total, HALO / 2).any(|i| missing(&i))
        {
            return;
        }
        match &state.pending {
            Some(Target::Fill(indices))
                if missing(&self.page.index)
                    && indices.binary_search(&self.page.index).is_err() => {}
            Some(_) => return,
            None => (),
        }
        state.visible.clear();
        state.visible.extend_from_slice(visible);
        state.visible.sort_unstable();
        let mut indices: Vec<_> = halo(self.page.index, window.total, HALO)
            .chain(visible.iter().copied())
            .filter(missing)
            .collect();
        indices.sort_unstable();
        indices.dedup();
        state.submit(Target::Fill(indices));
    }

    /// Request an asynchronous title jump on a windowed page.
    pub fn window_group(&mut self, forward: bool) -> bool {
        let Listing::Window(window) = &self.page.listing else {
            return false;
        };
        let index = self.page.index;
        if self.details.is_some() || window.total == 0 || (!forward && index == 0) {
            return false;
        }
        let state = self.indexed.as_mut().unwrap();
        // A refresh can replace the worker request, but not the jump.
        state.pending_group = Some(forward);
        if !matches!(state.pending, Some(Target::Open(_))) {
            state.submit(Target::Group { index, forward });
        }
        true
    }

    pub(super) fn refresh_indexed(&mut self) {
        if let Listing::Window(_) = self.page.listing {
            let state = self.indexed.as_mut().unwrap();
            state.submit(Target::Open(state.last.clone()));
        }
    }

    pub(super) fn poll_indexed(&mut self) -> Option<Update> {
        if !self.indexed_loading()
            || !matches!(self.page.listing, Listing::Reading | Listing::Window(_))
        {
            return None;
        }
        let state = self.indexed.as_mut().unwrap();
        let reply = state.worker.poll()?;
        let target = state.pending.take()?;
        let batch = match reply {
            Ok(batch) => batch,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && state.retries < 2 => {
                // A stale offset needs a fresh identity lookup. A concurrent
                // edit can also invalidate that reconciliation before publish.
                state.retries += 1;
                state.send(Target::Open(state.last.clone()));
                return None;
            }
            Err(error) => {
                self.details = None;
                self.failed(error.kind());
                return Some(Update::Listing);
            }
        };
        if let Some(index) = batch.focus {
            let initial = matches!(self.page.listing, Listing::Reading);
            // A missing cursor on entry can fall back to the first row.
            // A live selection, possibly behind a details or action overlay,
            // must never silently retarget another game.
            if !initial
                && let Target::Open(Anchor::Identity(system, path)) = &target
                && !matches!(batch.listing.get(index), Some(Entry::Game(g))
                    if g.system.id == *system && g.path == g.system.root.join(path))
            {
                self.details = None;
                self.failed(io::ErrorKind::NotFound);
                return Some(Update::Listing);
            }
            // A jump to an unloaded row has no identity yet. Replay the
            // movement from the restored game, not from its obsolete offset.
            let mut focus = index;
            if !initial && matches!(target, Target::Open(_)) {
                let movement = self.page.index as isize - state.last_index as isize;
                state.last_index = index;
                let end = batch.listing.count().unwrap().saturating_sub(1);
                focus = index.saturating_add_signed(movement).min(end);
            }
            self.restoring = false;
            self.page.index = focus;
            self.page.listing = batch.listing;
            if batch.partial {
                self.notice = Some(Notice::PartialRead);
            }
            // Continue on the new view without resetting the stale-read
            // retry budget. A newer direct move cancels either continuation.
            if matches!(self.page.listing, Listing::Window(_))
                && matches!(target, Target::Open(_))
                && let Some(forward) = state.pending_group
            {
                state.send(Target::Group {
                    index: focus,
                    forward,
                });
            } else if let Listing::Window(window) = &self.page.listing
                && self.page.selected().is_none()
                && window.total > 0
            {
                let indices = halo(focus, window.total, HALO)
                    .filter(|i| !window.rows.contains_key(i))
                    .collect();
                state.send(Target::Fill(indices));
            } else {
                state.pending_group = None;
                if !initial {
                    self.remember();
                }
            }
            self.anchor();
            return Some(Update::Listing);
        }
        let Listing::Window(window) = &mut self.page.listing else {
            return None;
        };
        let Listing::Window(fill) = batch.listing else {
            unreachable!()
        };
        if fill.revision != window.revision {
            state.submit(Target::Open(state.last.clone()));
            return None;
        }
        debug_assert!(matches!(target, Target::Fill(_)));
        let unresolved = !window.rows.contains_key(&self.page.index);
        window.rows.extend(fill.rows);
        let keep = halo(self.page.index, window.total, HALO);
        window
            .rows
            .retain(|i, _| keep.contains(i) || state.visible.binary_search(i).is_ok());
        if unresolved && self.page.selected().is_some() {
            self.anchor();
            self.remember();
        }
        Some(Update::Rows)
    }
}
