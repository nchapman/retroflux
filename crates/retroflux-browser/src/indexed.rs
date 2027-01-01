//! One active order across two serial lanes. The UI holds visible rows and
//! a small navigation halo, never a full large directory or virtual collection.
use super::*;
use retroflux_library::AllGamesView;
use std::sync::Mutex;
use virtual_list::Worker;

#[cfg(test)]
mod tests;
mod view;

const HALO: usize = 16;
// The largest theme grid is 32x32 plus a partially clipped row.
const MAX_VISIBLE: usize = 32 * 33;

#[derive(Clone)]
enum Anchor {
    First,
    Identity(PathBuf),
    History(blake3::Hash, bool),
    // An acknowledged membership change may move focus to the next row.
    Removed(usize),
}

#[derive(Clone)]
struct Open {
    location: Location,
    arrange: Arrange,
    anchor: Anchor,
}

#[derive(Clone)]
enum Target {
    Open(Box<Open>),
    Group { index: usize, forward: bool },
    Fill(Vec<usize>),
}

struct Batch {
    local: Option<Local>,
    descend: Option<blake3::Hash>,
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

pub(super) struct Indexed {
    worker: Option<Worker<Target, Batch>>,
    // Only an in-flight read or close can outlive its page. Keep its release
    // fence so repeated Back/Open cannot accumulate abandoned workers.
    closing: [Option<Receiver<thread::Result<()>>>; 2],
    pub(super) managed: Option<ManagedIndex>,
    retries: usize,
    pending: Option<Target>,
    last: Box<Open>,
    last_index: usize,
    pending_group: Option<bool>,
    visible: Vec<usize>,
}

fn halo(index: usize, total: usize, radius: usize) -> std::ops::Range<usize> {
    index.saturating_sub(radius)..(index + radius + 1).min(total)
}

impl Indexed {
    fn new(worker: Worker<Target, Batch>, managed: Option<ManagedIndex>) -> Self {
        Self {
            worker: Some(worker),
            closing: [None, None],
            managed,
            retries: 0,
            pending: None,
            last: Box::new(Open {
                location: Location::Root,
                arrange: Arrange::Default,
                anchor: Anchor::First,
            }),
            last_index: 0,
            pending_group: None,
            visible: Vec::new(),
        }
    }

    fn lane(&self, location: &Location) -> usize {
        // Only managed global queries can reconcile the entire library.
        usize::from(
            self.managed.is_some()
                && matches!(
                    location,
                    Location::AllGames | Location::Favorites | Location::Recent
                ),
        )
    }

    fn retire(&mut self) {
        if let Some(worker) = self.worker.take() {
            let lane = self.lane(&self.last.location);
            debug_assert!(self.closing[lane].is_none());
            self.closing[lane] = Some(worker.detach());
            self.pending = None;
        }
    }

    pub(super) fn shutdown(mut self, deadline: std::time::Instant) -> io::Result<()> {
        self.retire();
        for done in self.closing.into_iter().flatten() {
            session::wait(&done, deadline, "index shutdown")?
                .map_err(|_| io::Error::other("index worker panicked"))?;
        }
        Ok(())
    }

    // Drop only the jump. An Open may be restoring a stale order, even
    // when originally triggered by the jump itself.
    fn cancel_group(&mut self) -> bool {
        self.pending_group = None;
        if matches!(self.pending, Some(Target::Group { .. })) {
            self.pending = None;
            return true;
        }
        false
    }

    fn submit(&mut self, target: Target) {
        self.retries = 0;
        self.send(target);
    }

    fn send(&mut self, target: Target) {
        let reopen = matches!(target, Target::Open(_));
        self.worker.as_mut().unwrap().submit(target.clone(), reopen);
        self.pending = Some(target);
    }
}

impl Browser {
    /// Use an already open working catalog for every read and edit. All
    /// Games, Favorites and Recent require a complete index for `extensions`; no implicit scan
    /// or XML fallback. The caller owns maintenance and final publication.
    pub fn indexed(catalog: Catalog, local_base: PathBuf, extensions: &[&str]) -> io::Result<Self> {
        if !catalog.defers_publication() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let mut browser = Self::with_catalog(catalog, local_base, extensions);
        let worker = view::spawn(&browser, None)?;
        browser.indexed = Some(Indexed::new(worker, None));
        Ok(browser)
    }

    pub(super) fn enable_managed_index(&mut self) -> io::Result<()> {
        let managed = ManagedIndex::default();
        let worker = view::spawn(self, Some(managed.clone()))?;
        self.indexed = Some(Indexed::new(worker, Some(managed)));
        Ok(())
    }

    pub(super) fn indexed_loading(&self) -> bool {
        matches!(self.page.listing, Listing::Reading | Listing::Window(_))
            && self
                .indexed
                .as_ref()
                .is_some_and(|state| state.pending.is_some())
    }

    pub(super) fn start_indexed(&mut self) -> bool {
        let Some(state) = &mut self.indexed else {
            return false;
        };
        let lane = state.lane(&self.page.location);
        if lane != state.lane(&state.last.location) {
            state.retire();
        }
        if state.worker.is_none() {
            // Leave the latest page queued, including its history step, until
            // this lane is free. The other lane never waits for that release.
            if state.closing[lane]
                .as_ref()
                .is_some_and(|done| matches!(done.try_recv(), Err(TryRecvError::Empty)))
            {
                return true;
            }
            state.closing[lane] = None;
            let managed = state.managed.clone();
            let worker = view::spawn(self, managed).expect("indexed runtime already started");
            self.indexed.as_mut().unwrap().worker = Some(worker);
        }
        let anchor = if let Some(key) = self.page.location.cursor_key() {
            self.history
                .as_mut()
                .and_then(History::take_step)
                .map(|(key, descend)| Anchor::History(key, descend))
                .or_else(|| {
                    self.cursors
                        .iter()
                        .find(|(k, _)| *k == key)
                        .map(|(_, path)| Anchor::Identity(path.clone()))
                })
                .unwrap_or(Anchor::First)
        } else {
            self.root_cursor
                .take()
                .map_or(Anchor::First, |key| Anchor::History(key, false))
        };
        let state = self.indexed.as_mut().unwrap();
        state.pending_group = None;
        state.visible.clear();
        state.last_index = 0;
        *state.last = Open {
            location: self.page.location.clone(),
            arrange: self.page.arrange.clone(),
            anchor,
        };
        state.submit(Target::Open(state.last.clone()));
        self.page.listing = Listing::Reading;
        true
    }

    fn anchor(&mut self) {
        let state = self.indexed.as_mut().unwrap();
        // While crossing an unloaded gap, a commit can remove the last
        // resolved row. Recheck that anchor rather than losing the jump.
        if self.page.listing.count() == Some(0) {
            state.last.anchor = Anchor::First;
            return;
        }
        if self.page.selected().is_some() {
            state.last_index = self.page.index;
        }
        if let Some(entry) = self.page.listing.get(state.last_index) {
            state.last.anchor = match entry {
                Entry::Game(game)
                    if (self.page.location == Location::Favorites && !game.is_favorite())
                        || self.page.arrange.excludes(game) =>
                {
                    Anchor::Removed(state.last_index)
                }
                _ => match entry.path() {
                    Some(path) => Anchor::Identity(path.to_owned()),
                    None => Anchor::History(History::key(&self.root, entry), false),
                },
            };
        }
    }

    pub(super) fn moved(&mut self) {
        if !matches!(self.page.listing, Listing::Window(_)) {
            return;
        }
        self.anchor();
        // A direct move supersedes a group jump. A fill never moves focus.
        let state = self.indexed.as_mut().unwrap();
        state.cancel_group();
        if matches!(state.pending, Some(Target::Open(_))) {
            state.submit(Target::Open(state.last.clone()));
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
            None | Some(Target::Group { .. }) => (),
            Some(Target::Fill(indices))
                if missing(&self.page.index)
                    && indices.binary_search(&self.page.index).is_err() => {}
            Some(_) => return,
        }
        visible.clone_into(&mut state.visible);
        state.visible.sort_unstable();
        // Layout may not repeat its demand if the jump is cancelled.
        if matches!(state.pending, Some(Target::Group { .. })) {
            return;
        }
        let mut indices: Vec<_> = halo(self.page.index, window.total, HALO)
            .chain(visible.iter().copied())
            .filter(missing)
            .collect();
        indices.sort_unstable();
        indices.dedup();
        state.submit(Target::Fill(indices));
    }

    /// Move to the next or previous contiguous title group. Windowed pages
    /// resolve this asynchronously against the complete worker-owned order.
    pub fn jump_group(&mut self, forward: bool) -> bool {
        if let Listing::Ready(entries) = &self.page.listing {
            return !entries.is_empty()
                && self.select(view::title_group(entries, self.page.index, forward));
        }
        self.window_group(forward)
    }

    /// Keep the current selection when opening an action overlay. Cancel
    /// even a jump waiting on a refresh, without cancelling the refresh.
    pub fn cancel_group_jump(&mut self) {
        if let Some(state) = &mut self.indexed
            && state.cancel_group()
        {
            // A jump can supersede a fill, including one for the selection.
            let visible = std::mem::take(&mut state.visible);
            self.request_rows(&visible);
        }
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
            self.anchor();
            let state = self.indexed.as_mut().unwrap();
            state.submit(Target::Open(state.last.clone()));
        }
    }

    pub(super) fn poll_indexed(&mut self) -> Option<Update> {
        if !self.indexed_loading() {
            let state = self.indexed.as_mut()?;
            match self.page.listing {
                // Drain a cancelled jump or abandoned read before a new job
                // can queue behind a reply whose wake we've already consumed.
                Listing::Window(_) | Listing::Queued => state.worker.as_mut()?.discard(),
                // Back to a cached parent needs neither the view nor its reply.
                _ => state.retire(),
            }
            return None;
        }
        // Only membership-changing edits must settle before interpreting a
        // missing identity. A later toggle can still restore the last favorite.
        if (self.page.location == Location::Favorites || self.page.arrange == Arrange::Unplayed)
            && self
                .saves
                .as_ref()
                .is_some_and(|s| s.affects(&self.page.location))
        {
            return None;
        }
        let state = self.indexed.as_mut().unwrap();
        let reply = state.worker.as_mut()?.poll()?;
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
        if let Some(local) = batch.local {
            self.install_local(local);
        }
        if let Some(index) = batch.focus {
            let state = self.indexed.as_mut().unwrap();
            let initial = matches!(self.page.listing, Listing::Reading);
            // A missing cursor on entry can fall back to the first row.
            // A live selection, possibly behind a details or action overlay,
            // must never silently retarget another game.
            if let Target::Open(open) = &target {
                if !initial
                    && let Anchor::Identity(path) = &open.anchor
                    && batch.listing.get(index).and_then(Entry::path) != Some(path)
                {
                    self.details = None;
                    self.failed(io::ErrorKind::NotFound);
                    return Some(Update::Listing);
                }
                if let Anchor::Removed(_) = open.anchor {
                    self.details = None;
                }
                // Back out after unfavoriting the last game, not when a
                // title change simply leaves the filter with no matches.
                if !initial
                    && self.page.location == Location::Favorites
                    && batch.listing.count() == Some(0)
                    && let Some(Entry::Game(game)) = self.page.listing.get(state.last_index)
                    && !game.is_favorite()
                {
                    self.details = None;
                    let warning = self.notice;
                    self.back();
                    self.notice = warning;
                    return Some(Update::Listing);
                }
            }
            // A jump to an unloaded row has no identity yet. Replay the
            // movement from the restored game, not from its obsolete offset.
            let mut focus = index;
            if !initial && let Target::Open(open) = &target {
                let movement = self.page.index as isize - state.last_index as isize;
                state.last_index = index;
                let end = batch.listing.count().unwrap().saturating_sub(1);
                focus = match open.anchor {
                    Anchor::Removed(row) => self.page.index - usize::from(row < self.page.index),
                    _ => index.saturating_add_signed(movement),
                }
                .min(end);
                // A shrinking snapshot can move the whole order onto the UI.
                // Continue from the rebased focus here, not on the empty worker.
                if let Listing::Ready(entries) = &batch.listing
                    && !entries.is_empty()
                    && let Some(forward) = state.pending_group
                {
                    focus = view::title_group(entries, focus, forward);
                }
            }
            self.restoring = false;
            self.page.index = focus;
            self.page.listing = batch.listing;
            if batch.partial {
                self.notice = Some(Notice::PartialRead);
            }
            if initial && let Some(key) = batch.descend {
                if let Some(entry @ Entry::Folder(location)) = self.page.selected()
                    && History::key(&self.root, entry) == key
                {
                    self.restoring = true;
                    self.enter(location.clone());
                    return Some(Update::Listing);
                }
                if let Some(history) = &mut self.history {
                    history.cancel();
                }
            }
            // Continue on the new view without resetting the stale-read
            // retry budget. A newer direct move cancels either continuation.
            if matches!(self.page.listing, Listing::Window(_))
                && matches!(target, Target::Open(_))
                && self.page.listing.count() != Some(0)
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
            if matches!(self.page.listing, Listing::Window(_)) {
                self.anchor();
            }
            return Some(Update::Listing);
        }
        let state = self.indexed.as_mut().unwrap();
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
