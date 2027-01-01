//! Optional, UI-independent navigation and local state for [`retroflux_library`].
//!
//! Construct a [`Browser`], poll [`Browser::update`] while [`Browser::loading`]
//! or [`Browser::polling_history`] and at [`Browser::history_deadline`]. Render
//! [`Browser::listing`] using the logical [`Browser::index`]. A restored position
//! can span several page reads.
//! No layout, emulator or event loop is required.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use retroflux_library::Catalog;
use retroflux_library::collections::{Collection, CollectionRead};
pub use retroflux_library::{Folder, Game, ListingOptions};

mod arrange;
pub use arrange::Arrange;
mod artwork;

/// Optional worker observer for the headless artwork benchmark. Called after
/// each successful media decode, even if its request has since been cancelled.
#[cfg(feature = "artwork-bench")]
pub static ARTWORK_DECODED: std::sync::OnceLock<fn(&Path)> = std::sync::OnceLock::new();
use artwork::Artwork;
pub use artwork::{Image, raster};
mod metadata;
mod saves;
use retroflux_library::Change as Action;
use saves::Saves;
use std::time::{Duration, SystemTime};
// CollectionSystemsManager.h, LAST_PLAYED_MAX (ES-DE 0b2897d).
const RECENT_LIMIT: usize = 50;
mod summary;
pub use summary::{Counts, Summary, Survey};
mod history;
use history::History;

mod indexed;
mod session;
mod tasks;
use tasks::Wake;
pub use tasks::Wake as TaskWake;
pub mod virtual_list;

#[cfg(test)]
mod tests;

/// Only a listing refresh can change the identity of existing rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    Listing,
    /// A warning appeared or cleared without moving rows.
    Notice,
    Artwork,
    /// More rows arrived in the same logical order.
    Rows,
    /// Descriptive fields and possibly media changed without moving rows.
    Metadata,
}

/// A logical folder or a discovered game in the current listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Folder(Location),
    Game(Game),
}

impl Entry {
    fn play_target(&self) -> Option<&Game> {
        match self {
            Self::Game(game) => Some(game),
            Self::Folder(Location::Folder(folder)) => folder.linked_game.as_deref(),
            Self::Folder(_) => None,
        }
    }
}

impl From<retroflux_library::Entry> for Entry {
    fn from(entry: retroflux_library::Entry) -> Self {
        match entry {
            retroflux_library::Entry::Folder(folder) => Self::Folder(Location::Folder(folder)),
            retroflux_library::Entry::Game(game) => Self::Game(game),
        }
    }
}

/// A physical or virtual page in the navigation stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    Root,
    Recent,
    AllGames,
    Folder(Folder),
    Favorites,
    Collections,
    Playlist(Collection),
}

struct Local {
    history: Option<History>,
}

impl Location {
    // Folder links may target descendants. Playlists and SQL collections can
    // span systems, including rows that aren't in the resident window yet.
    fn contains_games_from(&self, path: &Path) -> bool {
        match self {
            Self::Folder(folder) => path.starts_with(&folder.path),
            Self::Root | Self::Collections => false,
            Self::Playlist(_) | Self::AllGames | Self::Favorites | Self::Recent => true,
        }
    }

    /// Display title, also used to group non-game rows for shoulder jumps.
    pub fn label(&self) -> &str {
        match self {
            Self::Root => "Library",
            Self::Folder(folder) => &folder.name,
            Self::AllGames => "All Games",
            Self::Recent => "Recently Played",
            Self::Favorites => "Favorites",
            Self::Collections => "Collections",
            Self::Playlist(list) => &list.name,
        }
    }

    fn read(
        self,
        root: &Path,
        preferences: Option<(&Path, &Wake)>,
        extensions: &[&str],
        catalog: &Catalog,
    ) -> ReadResult {
        let mut local = None;
        let entries = match self {
            Self::Root => {
                let files = catalog.read_root(extensions)?;
                local = preferences.map(|(base, tasks)| {
                    let dir = history::LocalDir::new(root, base, catalog.data_dir()).ok();
                    let history = dir
                        .as_ref()
                        .and_then(|dir| History::load(root, dir, tasks.clone()).ok());
                    Local { history }
                });
                let activity = catalog.has_activity();
                let mut entries = Vec::new();
                if activity {
                    entries.push(Entry::Folder(Location::Recent));
                }
                if catalog
                    .discover_collections()
                    .is_ok_and(|lists| !lists.is_empty())
                {
                    entries.push(Entry::Folder(Location::Collections));
                }
                let has_systems = !files.is_empty();
                entries.extend(files.into_iter().map(Entry::from));
                if activity {
                    entries.push(Entry::Folder(Location::Favorites));
                }
                if has_systems {
                    entries.push(Entry::Folder(Location::AllGames));
                }
                entries
            }
            Self::Folder(folder) => catalog
                .read_folder(&folder, extensions)?
                .into_iter()
                .map(Entry::from)
                .collect(),
            Self::Collections => catalog
                .discover_collections()?
                .into_iter()
                .map(|list| Entry::Folder(Location::Playlist(list)))
                .collect(),
            Self::Playlist(list) => {
                return catalog
                    .read_collection_report(&list, extensions)
                    .map(PageRead::games);
            }
            Self::Favorites => {
                return catalog.favorites_report(extensions).map(PageRead::games);
            }
            Self::AllGames => return catalog.all_games_report(extensions).map(PageRead::games),
            Self::Recent => {
                return catalog
                    .recent_report(extensions, RECENT_LIMIT)
                    .map(PageRead::games);
            }
        };
        Ok(PageRead {
            entries,
            local,
            partial: false,
        })
    }
}

struct PageRead {
    entries: Vec<Entry>,
    local: Option<Local>,
    partial: bool,
}

impl PageRead {
    fn games(read: CollectionRead) -> Self {
        Self {
            entries: read.games.into_iter().map(Entry::Game).collect(),
            local: None,
            partial: read.skipped_systems != 0,
        }
    }
}

/// Current page state. A successful, empty page is distinct from a failed read.
#[derive(Debug)]
pub enum Listing {
    Queued,
    Reading,
    Ready(Vec<Entry>),
    /// Logical offsets are stable; only the requested rows are resident.
    Window(Window),
    Failed(io::ErrorKind),
}

#[derive(Debug)]
pub struct Window {
    total: usize,
    rows: std::collections::BTreeMap<usize, Entry>,
    // SQL order identity, independent of later card-only revisions.
    revision: Option<i64>,
}

impl Listing {
    /// Logical length, including unloaded rows. None while reading or failed.
    pub fn count(&self) -> Option<usize> {
        match self {
            Self::Ready(entries) => Some(entries.len()),
            Self::Window(window) => Some(window.total),
            _ => None,
        }
    }

    /// Look up a resident row by logical index, never by cache offset.
    pub fn get(&self, index: usize) -> Option<&Entry> {
        match self {
            Self::Ready(entries) => entries.get(index),
            Self::Window(window) => window.rows.get(&index),
            _ => None,
        }
    }
}

struct Page {
    arrange: Arrange,
    location: Location,
    index: usize,
    listing: Listing,
}

fn apply_activity(game: &mut Game, saved: &Game) {
    // Keep the committed snapshot when there are no existing fields to lose.
    if game.metadata == Default::default() && game.name == saved.name {
        game.metadata.clone_from(&saved.metadata);
    } else {
        game.merge_activity(saved);
    }
}

impl Page {
    fn new(location: Location) -> Self {
        Self {
            location,
            arrange: Arrange::default(),
            index: 0,
            listing: Listing::Queued,
        }
    }

    fn selected(&self) -> Option<&Entry> {
        self.listing.get(self.index)
    }

    fn refresh_folder(&mut self, saved: &Folder) {
        let Location::Folder(folder) = &mut self.location else {
            return;
        };
        // A commit supplies metadata, not a new listing with validated links.
        let refresh = |folder: &mut Folder| {
            if folder.metadata.get("folderlink") != saved.metadata.get("folderlink") {
                folder.linked_game = None;
            }
            folder.metadata.clone_from(&saved.metadata);
            folder.name.clone_from(&saved.name);
        };
        if folder.path == saved.path {
            refresh(folder);
        } else if saved.path.parent() == Some(&folder.path)
            && let Listing::Ready(entries) = &mut self.listing
            && let Some(Entry::Folder(Location::Folder(row))) = entries.iter_mut().find(
                |entry| matches!(entry, Entry::Folder(Location::Folder(f)) if f.path == saved.path),
            )
        {
            refresh(row);
        }
    }

    fn refresh_game(&mut self, game: &Game, action: Action) {
        if let Location::Folder(folder) = &mut self.location
            && let Some(link) = folder.linked_game.as_deref_mut()
            && link.path == game.path
        {
            apply_activity(link, game);
        }
        if let Listing::Window(window) = &mut self.listing {
            for entry in window.rows.values_mut() {
                let row = match entry {
                    Entry::Game(row) => Some(row),
                    Entry::Folder(Location::Folder(folder)) => folder.linked_game.as_deref_mut(),
                    _ => None,
                };
                if let Some(row) = row
                    && row.path == game.path
                {
                    apply_activity(row, game);
                }
            }
            return;
        }
        let Listing::Ready(entries) = &mut self.listing else {
            return;
        };
        let Some(row) = entries
            .iter()
            .position(|entry| entry.play_target().is_some_and(|g| g.path == game.path))
        else {
            return;
        };
        if let Entry::Folder(Location::Folder(folder)) = &mut entries[row] {
            apply_activity(folder.linked_game.as_deref_mut().unwrap(), game);
            return;
        }
        let Entry::Game(previous) = &mut entries[row] else {
            unreachable!("only games and linked folders have play targets")
        };
        let played = !matches!(action, Action::Favorite(_));
        // Recent has an implicit order even when a filter is active.
        let order = if played && self.location == Location::Recent && !self.arrange.is_sorted() {
            &Arrange::RecentlyPlayed
        } else {
            &self.arrange
        };
        let before = previous.clone();
        apply_activity(previous, game);
        let reorder = order.order_changed(&before, previous);
        if self.arrange == Arrange::Unplayed && game.play_count() > 0 {
            entries.remove(row);
            self.index =
                (self.index - usize::from(row < self.index)).min(entries.len().saturating_sub(1));
        } else if reorder {
            let selected = entries[self.index].path().map(Path::to_owned);
            order.sort(entries);
            self.index = entries
                .iter()
                .position(|e| e.path() == selected.as_deref())
                .unwrap_or(0);
        }
    }
}

type ReadResult = io::Result<PageRead>;

/// Nonfatal library or local storage warning for the host to present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    NavigationSave,
    RecentSave,
    ZoomSave,
    FavoritesSave,
    HistoryUnavailable,
    /// One or more systems had unreadable gamelists on a virtual page.
    PartialRead,
    /// Local changes could not yet be exported to the portable library.
    Publication,
    /// Private storage is unavailable. This session can browse but not edit.
    ReadOnly,
}

/// A library navigation session with asynchronous discovery and best-effort persistence.
pub struct Browser {
    wake: Wake,
    root_cursor: Option<blake3::Hash>,
    parents: Vec<Page>,
    cursors: std::collections::VecDeque<(blake3::Hash, PathBuf)>,
    page: Page,
    details: Option<Game>,
    pending: Option<Receiver<ReadResult>>,
    closing: Option<session::Closing>,
    managed: Option<session::Managed>,
    indexed: Option<indexed::Indexed>,
    base: PathBuf,
    root: PathBuf,
    extensions: Arc<[String]>,
    history: Option<History>,
    pending_zoom: Option<u16>,
    catalog: Catalog,
    restoring: bool,
    saves: Option<Saves>,
    playing: Option<Game>,
    notice: Option<Notice>,
    artwork: Artwork,
    metadata: metadata::Downloads,
    revision: u64,
}

impl Browser {
    /// Browse with an in-memory SQLite catalog that publishes each edit immediately.
    /// For persistent sessions and batched publication use [`Self::managed`].
    ///
    /// Queue discovery of ES-DE systems under `root` and custom collections.
    /// Supply extensions without leading dots (e.g. `&["gb", "gbc"]`).
    /// They are copied and matched ASCII case-insensitively on every page.
    /// An empty list excludes all games.
    ///
    /// Supply an existing, trusted, writable `local_base` for a single writer.
    /// Local state lives in its `.retroflux` directory, keyed by canonical root.
    /// That directory must be outside the ROM and ES-DE data roots. Keep paths stable
    /// (including the working directory if relative) while workers use them.
    /// These paths are trusted, not sandboxed against concurrent replacement.
    ///
    /// Saves are best effort. Browsing can continue without storage; see
    /// [`Self::notice`]. To drain writes, call [`Self::flush_navigation`] and poll
    /// until both [`Self::loading`] and [`Self::polling_history`] are false.
    /// Drop allows up to two seconds for library edits and a short grace period
    /// for local state.
    pub fn new(
        root: PathBuf,
        local_base: PathBuf,
        extensions: &[&str],
        options: ListingOptions,
    ) -> Self {
        Self::with_catalog(Catalog::new(root, options), local_base, extensions)
    }

    fn with_catalog(catalog: Catalog, local_base: PathBuf, extensions: &[&str]) -> Self {
        let wake = Wake::default();
        Self {
            wake: wake.clone(),
            root_cursor: None,
            parents: vec![],
            cursors: Default::default(),
            page: Page::new(Location::Root),
            root: catalog.root().to_owned(),
            catalog,
            indexed: None,
            details: None,
            pending: None,
            closing: None,
            managed: None,
            base: local_base,
            extensions: extensions.iter().map(|s| (*s).to_owned()).collect(),
            history: None,
            pending_zoom: None,
            restoring: false,
            saves: None,
            playing: None,
            notice: None,
            artwork: Artwork::new(wake),
            metadata: Default::default(),
            revision: 0,
        }
    }

    /// Whether the initial root listing and local preferences are still pending.
    pub fn starting(&self) -> bool {
        self.history.is_none()
            && matches!(self.page.location, Location::Root)
            && matches!(self.page.listing, Listing::Queued | Listing::Reading)
    }

    /// Ask the writer to save the latest position without waiting for idle.
    pub fn flush_navigation(&self) {
        if let Some(history) = &self.history {
            history.flush_navigation();
        }
    }

    /// Wake after a navigation burst and while saves or notices are pending.
    /// The writer runs independently even if the menu is asleep.
    pub fn history_deadline(&self) -> Option<std::time::Instant> {
        if self.wake.connected() {
            None
        } else {
            self.history.as_ref().and_then(History::deadline)
        }
    }

    /// Whether history, activity or deferred publication still needs polling.
    /// Separate from [`Self::loading`] so a slow save need not delay presenting a page.
    pub fn polling_history(&self) -> bool {
        self.saves.as_ref().is_some_and(Saves::needs_poll)
            || self.history.as_ref().is_some_and(History::needs_poll)
    }

    /// Whether discovery, artwork or a requested metadata lookup needs more updates.
    pub fn loading(&self) -> bool {
        if self.indexed_loading() {
            return true;
        }
        self.artwork.pending()
            || self.metadata.pending()
            || matches!(self.page.listing, Listing::Queued | Listing::Reading)
    }

    /// Start queued work and poll workers. Returns true when the view should
    /// refresh, not when all work is done. Poll periodically even after `false`
    /// while [`Self::loading`] or [`Self::polling_history`] is true.
    pub fn update(&mut self) -> bool {
        match self.poll() {
            Some(Update::Metadata) => self.metadata_visible(),
            update => update.is_some(),
        }
    }

    /// Like [`Self::update`], distinguishing visual-only changes so an image
    /// arriving between pointer down and up doesn't cancel the press.
    /// [`Update::Metadata`] includes off-screen cache invalidations; check
    /// [`Self::metadata_changes`] against the current layout before repainting.
    pub fn poll(&mut self) -> Option<Update> {
        let mut result = None;
        self.poll_batch(1, |_, update| result = Some(update));
        result
    }

    /// Process ready changes in order, yielding to input after a bounded batch.
    /// Inspect metadata paths in the callback: the next read can replace them.
    /// Unlike repeated single-event polls, draining a short batch doesn't
    /// schedule another owner turn just to check for more completions.
    pub fn drain_updates(&mut self, visit: impl FnMut(&Self, Update)) {
        self.poll_batch(8, visit);
    }

    fn poll_batch(&mut self, limit: usize, mut visit: impl FnMut(&Self, Update)) {
        self.wake.rearm();
        for _ in 0..limit {
            let Some(update) = self.poll_one() else {
                return;
            };
            // A filter may remove the game behind Play without moving the index.
            if update == Update::Listing
                && let Some(game) = &self.details
                && self.page.selected().and_then(Entry::path) != Some(&game.path)
            {
                self.details = None;
            }
            visit(self, update);
        }
        // Several completions can share one notification. Never strand the
        // remainder, including when the caller requested just one event.
        self.wake.post();
    }

    fn poll_one(&mut self) -> Option<Update> {
        if self.opening_catalog() {
            if self.poll_session() {
                return Some(Update::Listing);
            }
            if self.opening_catalog() {
                return None;
            }
        }
        if self.artwork.update() {
            return Some(Update::Artwork);
        }
        if let Some(done) = self.saves.as_mut().and_then(Saves::result) {
            let failed = done.result.is_err();
            if let Ok(saved) = done.result {
                self.saved(saved.game, done.action, saved.parent);
            }
            if self.page.location == Location::Favorites {
                self.settle_favorite(&done.path);
            }
            if failed {
                self.notice = Some(saves::failure(done.action));
            }
            return Some(Update::Listing);
        }
        if self
            .saves
            .as_mut()
            .is_some_and(Saves::take_publication_change)
        {
            return Some(Update::Notice);
        }
        // Foreground reads take precedence over a stream of downloads.
        let update = self.poll_indexed().or_else(|| self.poll_metadata());
        update.or_else(|| self.update_listing().then_some(Update::Listing))
    }

    fn update_listing(&mut self) -> bool {
        if let Some(file) = self.history.as_ref().and_then(History::take_failure) {
            self.notice = Some(match file {
                history::File::Navigation => Notice::NavigationSave,
                history::File::Zoom => Notice::ZoomSave,
            });
            return true;
        }
        // A blocked filesystem read cannot be canceled. Keep its receiver even
        // after Back, and queue only the most recently requested page.
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err(io::ErrorKind::Other.into()),
                Err(TryRecvError::Empty) => return false,
            };
            self.pending = None;
            if matches!(self.page.listing, Listing::Reading) {
                match result {
                    Ok(page) => {
                        if page.partial {
                            self.notice = Some(Notice::PartialRead);
                        }
                        if let Some(local) = page.local {
                            self.install_local(local);
                        }
                        self.loaded(page.entries);
                    }
                    Err(error) => self.failed(error.kind()),
                }
                return true;
            }
        }

        if matches!(self.page.listing, Listing::Queued) {
            // A root refresh rereads local preferences. Don't restore a stale cursor.
            if matches!(self.page.location, Location::Root)
                && let Some(history) = &self.history
            {
                history.flush_navigation();
                if history.needs_poll() {
                    return false;
                }
            }
            // Only pages that could include an edited game need to wait.
            if self
                .saves
                .as_ref()
                .is_some_and(|s| s.affects(&self.page.location))
            {
                return false;
            }
            if self.start_indexed() {
                return false;
            }
            let request = self.page.location.clone();
            let arrange = self.page.arrange.clone();
            let base = self.base.clone();
            let root = self.root.clone();
            let catalog = self.catalog.clone();
            let extensions = self.extensions.clone();
            let tasks = self.wake.clone();
            let worker = self.wake.read(move || {
                let extensions: Vec<_> = extensions.iter().map(String::as_str).collect();
                request
                    .read(&root, Some((&base, &tasks)), &extensions, &catalog)
                    .map(|read| read.arranged(&arrange))
            });
            match worker {
                Ok(rx) => self.pending = Some(rx),
                Err(error) => {
                    self.failed(error.kind());
                    return true;
                }
            }
            self.page.listing = Listing::Reading;
        }
        false
    }

    fn install_local(&mut self, local: Local) {
        self.history = local.history;
        if let Some(history) = &mut self.history {
            if let Some(percent) = self.pending_zoom.take() {
                history.set_zoom(percent);
            }
        } else {
            self.notice = Some(Notice::HistoryUnavailable);
        }
    }

    fn loaded(&mut self, entries: Vec<Entry>) {
        self.restoring = false;
        let step = self.history.as_mut().and_then(|h| h.next(&entries));
        if step.is_none()
            && let Some(key) = self.page.location.cursor_key()
            && let Some((_, path)) = self.cursors.iter().find(|(k, _)| *k == key)
            && let Some(index) = entries.iter().position(|e| e.path() == Some(path))
        {
            self.page.index = index;
        }
        self.page.listing = Listing::Ready(entries);
        if let Some((index, descend)) = step {
            self.page.index = index;
            if descend && let Some(Entry::Folder(location)) = self.page.selected() {
                self.restoring = true;
                self.enter(location.clone());
            }
        }
    }

    fn failed(&mut self, kind: io::ErrorKind) {
        if self.restoring {
            self.back();
        } else {
            self.page.listing = Listing::Failed(kind);
        }
    }

    fn enter(&mut self, location: Location) {
        if let Listing::Window(window) = &mut self.page.listing {
            // Only the breadcrumb survives; the worker owns one active order.
            window.rows.retain(|&i, _| i == self.page.index);
        }
        let next = Page::new(location);
        self.parents.push(std::mem::replace(&mut self.page, next));
    }

    fn remember(&self) {
        if let Some(history) = &self.history {
            history.save(&self.parents, &self.page);
        }
    }

    /// Change the logical selection without opening a game or folder. Returns
    /// true only if the index changed. Invalid rows and details mode are ignored.
    pub fn select(&mut self, index: usize) -> bool {
        if self.details.is_some() || index >= self.page.listing.count().unwrap_or_default() {
            return false;
        }
        self.notice = None;
        if self.page.index == index {
            return false;
        }
        self.page.index = index;
        self.moved();
        if self.page.selected().is_some() {
            self.remember();
        }
        true
    }

    /// With `play`, return the game or validated folder link, if any.
    /// Otherwise enter the folder or show game details. Invalid rows return `None`.
    /// The caller, not the browser, is responsible for permission to play.
    pub fn open(&mut self, index: usize, play: bool) -> Option<Game> {
        self.notice = None;
        let entry = self.page.listing.get(index)?;
        self.page.index = index;
        let launch = entry.play_target().filter(|_| play).cloned();
        if launch.is_none() {
            match entry {
                Entry::Game(game) => self.details = Some(game.clone()),
                Entry::Folder(location) => self.enter(location.clone()),
            }
        }
        self.moved();
        self.remember();
        launch
    }

    /// Queue a fresh read of the current page, resetting its index. Reloading
    /// the root also reloads preferences and restores the saved position.
    pub fn reload(&mut self) {
        // An explicit indexed embedder owns maintenance. Managed sessions
        // reconcile on demand, never as part of the input handler.
        self.retry_session();
        self.root_cursor = None;
        if !self.catalog.defers_publication() || self.manages_catalog() {
            self.catalog.invalidate();
        }
        self.artwork.clear();
        self.revision = self.revision.wrapping_add(1);
        if let Some(key) = self.page.location.cursor_key() {
            self.cursors.retain(|(k, _)| *k != key);
        }
        if self.notice == Some(Notice::PartialRead) {
            self.notice = None;
        }
        self.page = Page::new(self.page.location.clone());
    }

    /// Whether Back can close details or return to a cached parent.
    pub fn can_go_back(&self) -> bool {
        self.details.is_some() || !self.parents.is_empty()
    }

    /// Close details first, otherwise restore the cached parent if present.
    pub fn back(&mut self) {
        if self.details.take().is_some() {
            // A save warning may have arrived while the header was hidden.
            return;
        }
        self.notice = None;
        if self.page.arrange != Arrange::Default {
            self.arrange(Arrange::Default);
            return;
        }
        self.remember_cursor();
        if let Some(page) = self.parents.pop() {
            self.restoring = false;
            if let Some(history) = &mut self.history {
                history.cancel();
            }
            self.page = page;
            self.remember();
            if matches!(self.page.listing, Listing::Window(_)) {
                if self.page.location == Location::Root {
                    self.root_cursor = self
                        .page
                        .selected()
                        .map(|entry| History::key(&self.root, entry));
                }
                self.remember_cursor();
                self.page.listing = Listing::Queued;
            }
        }
    }

    /// Favorite status for the selected game outside details mode, including pending edits.
    pub fn favorite_selected(&self) -> Option<bool> {
        self.favorite_target().map(|(_, favorite)| favorite)
    }

    fn favorite_target(&self) -> Option<(&Game, bool)> {
        if self.details.is_some() {
            return None;
        }
        let Entry::Game(game) = self.page.selected()? else {
            return None;
        };
        let favorite = self
            .saves
            .as_ref()
            .and_then(|s| s.favorite(&game.path))
            .unwrap_or_else(|| game.is_favorite());
        Some((game, favorite))
    }

    /// Queue a change to the physical game, even when selected on a virtual page.
    pub fn toggle_favorite(&mut self) {
        let Some((game, favorite)) = self.favorite_target() else {
            return;
        };
        let game = game.clone();
        self.notice = None;
        self.save(game, Action::Favorite(!favorite));
    }

    fn save(&mut self, game: Game, action: Action) {
        if !self.writable() {
            self.notice = Some(saves::failure(action));
            return;
        }
        if self.saves.is_none() {
            self.saves = Saves::new(
                self.catalog.clone(),
                self.manages_catalog(),
                self.wake.clone(),
            )
            .ok();
        }
        if !self
            .saves
            .as_mut()
            .is_some_and(|s| s.push(game, action).is_ok())
        {
            self.notice = Some(saves::failure(action));
        }
    }

    /// Loaded zoom percentage, or `None` before loading or without a valid setting.
    pub fn zoom(&self) -> Option<u16> {
        self.history.as_ref()?.zoom
    }

    /// Save zoom in the range 75–125%, clamped then rounded down to a step of 5.
    /// During startup the last request supersedes the saved value when loaded.
    pub fn set_zoom(&mut self, percent: u16) {
        let percent = percent.clamp(75, 125) / 5 * 5;
        if let Some(history) = &mut self.history {
            history.set_zoom(percent);
        } else {
            self.pending_zoom = Some(percent);
            if !self.starting() {
                self.notice = Some(Notice::HistoryUnavailable);
            }
        }
    }

    /// Record the selected game in recents. Call once after a successful launch
    /// (e.g. first frame), before changing the selection. Opening alone never counts.
    pub fn played(&mut self) {
        let Some(game) = self.page.selected().and_then(Entry::play_target) else {
            return;
        };
        self.playing = Some(game.clone());
        self.save(game.clone(), Action::Started(SystemTime::now()));
    }

    /// Finish the last successful launch, even if the selection changed.
    pub fn finished_playing(&mut self, duration: Duration) {
        if let Some(game) = self.playing.take() {
            self.save(game, Action::Finished(SystemTime::now(), duration));
        }
    }

    fn shortcut(&mut self, location: Location) {
        let root = self.parents.first_mut().unwrap_or(&mut self.page);
        let Listing::Ready(entries) = &mut root.listing else {
            return;
        };
        if location == Location::Recent {
            if !matches!(entries.first(), Some(Entry::Folder(Location::Recent))) {
                entries.insert(0, Entry::Folder(location));
                root.index += 1;
            }
        } else if !entries
            .iter()
            .any(|e| matches!(e, Entry::Folder(Location::Favorites)))
        {
            let at = entries.len()
                - usize::from(matches!(
                    entries.last(),
                    Some(Entry::Folder(Location::AllGames))
                ));
            entries.insert(at, Entry::Folder(location));
            if root.index >= at {
                root.index += 1;
            }
        }
    }

    fn saved(&mut self, game: Game, action: Action, parent: Option<Folder>) {
        self.revision = self.revision.wrapping_add(1);
        if matches!(action, Action::Started(_) | Action::Finished(..)) {
            self.shortcut(Location::Recent);
        }
        if game.is_favorite() {
            self.shortcut(Location::Favorites);
        }
        if let Some(details) = &mut self.details
            && details.path == game.path
        {
            apply_activity(details, &game);
        }
        for page in &mut self.parents {
            if let Some(folder) = &parent {
                page.refresh_folder(folder);
            }
            // An ancestor can retain a link to a nested game behind Back.
            if let Location::Folder(folder) = &page.location
                && game.path.starts_with(&folder.path)
            {
                page.refresh_game(&game, action);
            }
        }
        if let Some(folder) = &parent {
            self.page.refresh_folder(folder);
        }
        self.page.refresh_game(&game, action);
        // Root shortcuts can appear on the first favorite or play.
        if self.page.location == Location::Root
            || self.page.location.contains_games_from(&game.path)
        {
            self.refresh_indexed();
        }
    }

    // Keep the committed snapshot in its original slot while a later toggle
    // can still restore it. Even a failed final write must settle membership.
    fn settle_favorite(&mut self, path: &Path) {
        if self.saves.as_ref().and_then(|s| s.favorite(path)).is_some() {
            return;
        }
        let Listing::Ready(entries) = &mut self.page.listing else {
            return;
        };
        let Some(row) = entries.iter().position(
            |entry| matches!(entry, Entry::Game(g) if g.path == path && !g.is_favorite()),
        ) else {
            return;
        };
        entries.remove(row);
        if row == self.page.index {
            self.details = None;
        }
        if entries.is_empty() {
            self.back();
        } else {
            self.page.index =
                (self.page.index - usize::from(row < self.page.index)).min(entries.len() - 1);
            self.remember();
        }
    }

    /// Whether the current row has a game launch target, including a folder link.
    pub fn game_selected(&self) -> bool {
        self.selected_game().is_some()
    }

    /// Physical target of the highlighted game or validated folder link.
    pub fn selected_game(&self) -> Option<&Game> {
        self.page.selected().and_then(Entry::play_target)
    }

    pub fn linked_selected(&self) -> bool {
        matches!(self.page.selected(), Some(Entry::Folder(Location::Folder(f))) if f.linked_game.is_some())
    }

    /// Number of cached parents, zero at the library root.
    pub fn depth(&self) -> usize {
        self.parents.len()
    }

    /// The current page, including while loading or showing details.
    pub fn location(&self) -> &Location {
        &self.page.location
    }

    /// The root-level system or collection containing this page, even when
    /// restored directly into a nested directory. None on the root page.
    pub fn system(&self) -> Option<&Location> {
        self.parents
            .get(1)
            .map(|page| &page.location)
            .or_else(|| (!self.parents.is_empty()).then_some(&self.page.location))
    }

    /// Changes after an activity edit or explicit refresh. Use this to
    /// discard stale asynchronous summaries, not as a filesystem stamp.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Read the current page state without starting any work.
    pub fn listing(&self) -> &Listing {
        &self.page.listing
    }

    /// Zero-based logical selection. Defaults to zero even if there are no rows.
    pub fn index(&self) -> usize {
        self.page.index
    }

    /// Game being inspected after opening without play, if any.
    pub fn details(&self) -> Option<&Game> {
        self.details.as_ref()
    }

    /// Latest storage warning, if any. Navigation can dismiss it.
    pub fn notice(&self) -> Option<Notice> {
        self.notice.or_else(|| {
            if self.saves.as_ref().is_some_and(Saves::publication_failed) {
                Some(Notice::Publication)
            } else {
                self.session_notice()
            }
        })
    }

    /// Get the library system label for a discovered game.
    pub fn system_label(&self, game: &Game) -> String {
        game.system.name.clone()
    }

    /// Request the selected game's cover while visible, or clear it when hidden.
    /// Call again after selection changes and after [`Self::update`] signals a change.
    /// Poll while [`Self::loading`] for local ES-DE media, including adjacent
    /// rows. Only draw a missing-image fallback when [`Self::artwork_pending`]
    /// is false. Invalid or oversized images count as missing.
    pub fn artwork(&mut self, visible: bool) -> Option<Image> {
        if visible
            && let Some(count) = self.page.listing.count()
            && let Some(Entry::Game(game)) = self.page.selected()
        {
            let index = self.page.index;
            let neighbours = [(index + 1) % count, (index + count - 1) % count];
            self.artwork.select(
                game,
                neighbours.map(|i| match self.page.listing.get(i) {
                    Some(Entry::Game(game)) if i != index => Some(game),
                    _ => None,
                }),
            );
        } else if visible {
            self.artwork.unselect();
        } else {
            self.artwork.clear();
        }
        self.artwork.image()
    }

    /// Stop decoding and keep only the selected game's ready cover for
    /// launch and return frames. Resume normal demand with [`Self::artwork`].
    pub fn park_artwork(&mut self) {
        if let Some(Entry::Game(game)) = self.page.selected() {
            self.artwork.park(game);
        } else {
            self.artwork.clear();
        }
    }

    /// Read the last requested cover without changing decode demand.
    pub fn selected_artwork(&self) -> Option<Image> {
        self.artwork.image()
    }

    /// Whether the visible cover is still unresolved, excluding prefetches.
    pub fn artwork_pending(&self) -> bool {
        self.artwork.selected_pending()
    }
}
