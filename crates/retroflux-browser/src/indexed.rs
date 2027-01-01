//! One active order across two serial lanes. The UI holds visible rows and
//! a small navigation halo, never a full large directory or virtual collection.
use super::*;
use retroflux_library::AllGamesView;
use std::sync::Mutex;
use virtual_list::Worker;

mod demand;
#[cfg(test)]
mod tests;
mod view;
use demand::{Change, Demand};

const HALO: usize = 16;
// The largest theme grid is 32x32 plus a partially clipped row.
pub(super) const MAX_VISIBLE: usize = 32 * 33;

#[derive(Clone, PartialEq)]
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
    fallback: usize,
}

#[derive(Clone)]
enum Target {
    Open(Box<Open>),
    Group { index: usize, forward: bool },
    Fill(Vec<usize>),
    Descriptions(Arc<[Game]>),
}

enum Reply {
    Rows(Batch),
    Descriptions { refilter: bool },
}

struct Batch {
    local: Option<Box<Local>>,
    descend: Option<blake3::Hash>,
    focus: Option<usize>,
    filtered: bool,
    listing: Listing,
    partial: bool,
}

// Surveys can be the first consumer, or race the first visit. Serialize only
// opening/maintenance on their workers, never polling or ordinary movement.
#[derive(Clone, Default)]
pub(super) struct ManagedIndex(Arc<Mutex<bool>>);

impl ManagedIndex {
    // A stock tile must not initiate full index maintenance at startup.
    pub(super) fn current(
        &self,
        catalog: &Catalog,
        extensions: &[&str],
    ) -> io::Result<Option<AllGamesView>> {
        if !*self.0.lock().map_err(|_| io::ErrorKind::Other)? {
            return Ok(None);
        }
        match catalog.all_games_view(extensions, HALO) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            result => result.map(Some),
        }
    }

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
    worker: Option<Worker<Target, Reply>>,
    // Only an in-flight read or close can outlive its page. Keep its release
    // fence so repeated Back/Open cannot accumulate abandoned workers.
    closing: [Option<Receiver<thread::Result<()>>>; 2],
    pub(super) managed: Option<ManagedIndex>,
    retries: usize,
    pending: Option<Target>,
    lane: usize,
    demand: Demand,
}

fn halo(index: usize, total: usize, radius: usize) -> std::ops::Range<usize> {
    index.saturating_sub(radius)..(index + radius + 1).min(total)
}

impl Indexed {
    fn new(worker: Worker<Target, Reply>, managed: Option<ManagedIndex>) -> Self {
        Self {
            worker: Some(worker),
            closing: [None, None],
            managed,
            retries: 0,
            pending: None,
            lane: 0,
            demand: Demand::default(),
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
            let lane = self.lane;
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
        if lane != state.lane {
            state.retire();
            state.lane = lane;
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
        self.page.listing = Listing::Reading;
        self.change_order(Change::Enter(anchor));
        true
    }

    pub(super) fn moved(&mut self) {
        if matches!(self.page.listing, Listing::Window(_)) {
            self.change_order(Change::Move);
        }
    }

    /// Replace the visible logical rows, including wrapped carousel tiles.
    /// The latest viewport also applies after an in-flight read or refresh:
    /// callers don't have to repeat it for each completion.
    pub fn request_rows(&mut self, visible: &[usize]) {
        if matches!(self.page.listing, Listing::Window(_)) {
            self.change_order(Change::Viewport(visible));
        }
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
        if matches!(self.page.listing, Listing::Window(_)) {
            self.change_order(Change::Jump(None));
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
        self.change_order(Change::Jump(Some(forward)));
        true
    }

    pub(super) fn refresh_indexed(&mut self) {
        if matches!(self.page.listing, Listing::Window(_)) {
            self.change_order(Change::Commit);
        }
    }

    pub(super) fn update_indexed_descriptions(&mut self) {
        let Listing::Window(window) = &self.page.listing else {
            return;
        };
        // SQL cards are read from the working projection on demand. Discovery
        // snapshots also need the fields for rows outside the current halo.
        if window.revision.is_some() && !matches!(self.page.arrange, Arrange::Search(_)) {
            return;
        }
        let changes: Arc<[_]> = self
            .commits
            .take_descriptions()
            .filter(|g| self.page.location.contains_games_from(&g.path))
            .collect();
        if !changes.is_empty() {
            let state = self.indexed.as_mut().unwrap();
            debug_assert!(state.pending.is_none());
            state.send(Target::Descriptions(changes));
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
            Ok(Reply::Rows(batch)) => batch,
            Ok(Reply::Descriptions { refilter }) => {
                self.change_order(if refilter {
                    Change::Commit
                } else {
                    Change::Filled { resolved: false }
                });
                return None;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return self.retry_order(),
            Err(error) => {
                self.details = None;
                self.failed(error.kind());
                return Some(Update::Listing);
            }
        };
        if let Some(local) = batch.local {
            self.install_local(*local);
        }
        if let Some(index) = batch.focus {
            let state = self.indexed.as_mut().unwrap();
            let initial = matches!(self.page.listing, Listing::Reading);
            // A missing cursor on entry can fall back to the first row.
            // A live selection, possibly behind a details or action overlay,
            // must never silently retarget another game.
            if let Target::Open(open) = &target {
                if !initial
                    && !batch.filtered
                    && let Anchor::Identity(path) = &open.anchor
                    && batch.listing.get(index).and_then(Entry::path) != Some(path)
                {
                    self.details = None;
                    self.failed(io::ErrorKind::NotFound);
                    return Some(Update::Listing);
                }
                if batch.filtered || matches!(open.anchor, Anchor::Removed(_)) {
                    self.details = None;
                }
                // Back out after unfavoriting the last game, not when a
                // title change simply leaves the filter with no matches.
                if !initial
                    && self.page.location == Location::Favorites
                    && batch.listing.count() == Some(0)
                    && let Some(Entry::Game(game)) = self.page.listing.get(state.demand.last_index)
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
                // Both ends of a move are in the *old* order. Subtract all
                // acknowledged removals before each endpoint, not just a
                // possibly removed anchor (including moves across a gap).
                let filtered = batch.filtered.then_some(state.demand.last_index);
                let destination = self.page.rebased(self.page.index, filtered);
                let movement = destination as isize
                    - self.page.rebased(state.demand.last_index, None) as isize;
                state.demand.last_index = index;
                let end = batch.listing.count().unwrap().saturating_sub(1);
                focus = if batch.filtered || matches!(open.anchor, Anchor::Removed(_)) {
                    destination
                } else {
                    index.saturating_add_signed(movement)
                }
                .min(end);
                // A shrinking snapshot can move the whole order onto the UI.
                // Continue from the rebased focus here, not on the empty worker.
                if let Listing::Ready(entries) = &batch.listing
                    && !entries.is_empty()
                    && let Some(forward) = state.demand.group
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
            let jumped = matches!(target, Target::Group { .. });
            self.change_order(Change::Installed { jumped });
            if !initial
                && self.page.selected().is_some()
                && !matches!(
                    self.indexed.as_ref().unwrap().pending,
                    Some(Target::Group { .. })
                )
            {
                self.remember();
            }
            return Some(Update::Listing);
        }
        let Listing::Window(window) = &mut self.page.listing else {
            return None;
        };
        let Listing::Window(fill) = batch.listing else {
            unreachable!()
        };
        if fill.revision != window.revision {
            return self.retry_order();
        }
        debug_assert!(matches!(target, Target::Fill(_)));
        let unresolved = !window.rows.contains_key(&self.page.index);
        let keep = halo(self.page.index, window.total, HALO);
        let visible = &self.indexed.as_ref().unwrap().demand.visible;
        window.rows.extend(fill.rows);
        window
            .rows
            .retain(|i, _| keep.contains(i) || visible.binary_search(i).is_ok());
        let resolved = unresolved && self.page.selected().is_some();
        self.change_order(Change::Filled { resolved });
        if resolved {
            self.remember();
        }
        Some(Update::Rows)
    }

    fn retry_order(&mut self) -> Option<Update> {
        // Reconcile a stale order by identity. An intervening commit can
        // invalidate that reconciliation too, but never retry indefinitely.
        if self.indexed.as_ref().unwrap().retries < 2 {
            self.change_order(Change::Retry);
            None
        } else {
            self.details = None;
            self.failed(io::ErrorKind::WouldBlock);
            Some(Update::Listing)
        }
    }
}
