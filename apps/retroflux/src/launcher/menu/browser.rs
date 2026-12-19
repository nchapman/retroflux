use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use retroflux_library::{
    Folder, Game, ListingOptions,
    collections::{self, Collection},
};
use retroflux_ui::{ListState, column, image, row, spacer, text};

use super::super::power::Battery;
use super::{MUTED, Message, Movement, View, item, menu_list, title};

mod artwork;
use artwork::Artwork;
mod favorites;
use favorites::{Favorites, PendingSave};
mod history;
use history::History;

#[cfg(test)]
mod tests;

// This is browsing policy, not a claim that a particular core supports a file.
const EXTENSIONS: &[&str] = &[
    "gb", "gbc", "gba", "nes", "fds", "sfc", "smc", "n64", "v64", "z64", "md", "gen", "sms", "gg",
    "pce", "ws", "wsc", "ngp", "ngc", "neo", "cue", "gdi", "chd", "iso", "pbp", "m3u", "zip",
    "pulse",
];

#[derive(Clone)]
enum Entry {
    Folder(Location),
    Game(Game),
}

impl Entry {
    fn name(&self) -> &str {
        match self {
            Self::Folder(location) => location.name(),
            Self::Game(game) => &game.name,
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

#[derive(Clone)]
enum Location {
    Root,
    Recent,
    Folder(Folder),
    Favorites,
    Collections,
    Playlist(Collection),
}

struct Local {
    history: Option<History>,
    favorites: Option<Favorites>,
}

impl Location {
    fn name(&self) -> &str {
        match self {
            Self::Root => "Library",
            Self::Folder(folder) => &folder.name,
            Self::Recent => "Recently Played",
            Self::Favorites => "Favorites",
            Self::Collections => "Collections",
            Self::Playlist(list) => &list.name,
        }
    }

    fn read(
        self,
        root: &Path,
        base: &Path,
        paths: Vec<PathBuf>,
        options: ListingOptions,
    ) -> ReadResult {
        let entries = match self {
            Self::Root => {
                let files = options.read_root(root, EXTENSIONS)?;
                let history = History::load(root, base).ok();
                let favorites = Favorites::load(root, base).ok();
                let mut entries = Vec::new();
                if history.as_ref().is_some_and(|h| !h.recent.is_empty()) {
                    entries.push(Entry::Folder(Location::Recent));
                }
                if favorites.as_ref().is_some_and(|f| !f.paths.is_empty()) {
                    entries.push(Entry::Folder(Location::Favorites));
                }
                if collections::discover(root).is_ok_and(|lists| !lists.is_empty()) {
                    entries.push(Entry::Folder(Location::Collections));
                }
                entries.extend(files.into_iter().map(Entry::from));
                return Ok((entries, Some(Local { history, favorites })));
            }
            Self::Folder(folder) => options
                .read_folder(&folder, EXTENSIONS)?
                .into_iter()
                .map(Entry::from)
                .collect(),
            Self::Collections => collections::discover(root)?
                .into_iter()
                .map(|list| Entry::Folder(Location::Playlist(list)))
                .collect(),
            Self::Playlist(list) => list
                .read(root, EXTENSIONS)?
                .into_iter()
                .map(Entry::Game)
                .collect(),
            Self::Recent => collections::recent(root, &paths, EXTENSIONS)?
                .into_iter()
                .map(Entry::Game)
                .collect(),
            Self::Favorites => collections::favorites(root, &paths, EXTENSIONS)?
                .into_iter()
                .map(Entry::Game)
                .collect(),
        };
        Ok((entries, None))
    }
}

enum Listing {
    Queued,
    Reading,
    Ready(Vec<Entry>),
    Failed(io::ErrorKind),
}

struct Page {
    location: Location,
    cursor: ListState,
    initial: usize,
    listing: Listing,
}

impl Page {
    fn new(location: Location) -> Self {
        Self {
            location,
            cursor: ListState::default(),
            initial: 0,
            listing: Listing::Queued,
        }
    }

    fn selected(&self) -> Option<&Entry> {
        let Listing::Ready(entries) = &self.listing else {
            return None;
        };
        entries.get(self.cursor.selected().unwrap_or(self.initial))
    }

    fn select(&mut self, index: usize) {
        // Restored parents may not have been laid out yet. select() would clamp
        // to zero and selected() won't supply the footer action until layout.
        if self.cursor.selected().is_none() {
            self.initial = index;
            self.cursor = ListState::new(index);
        } else {
            self.cursor.select(index);
        }
    }
}

// Folders and games are sorted independently. Adjacent non-letter initials
// (including naturally sorted numbers) share a group within each section.
fn group(entry: &Entry) -> (bool, Option<char>) {
    let title = match entry {
        Entry::Game(game) => game.sort_title(),
        Entry::Folder(location) => location.name(),
    };
    let letter = title
        .chars()
        .next()
        .filter(|c| c.is_alphabetic())
        .and_then(|c| c.to_lowercase().next());
    (!matches!(entry, Entry::Game(_)), letter)
}

type ReadResult = io::Result<(Vec<Entry>, Option<Local>)>;

pub(super) struct Browser {
    parents: Vec<Page>,
    page: Page,
    details: Option<Game>,
    pending: Option<Receiver<ReadResult>>,
    base: PathBuf,
    root: PathBuf,
    history: Option<History>,
    pending_zoom: Option<u16>,
    pub(super) options: ListingOptions,
    restoring: bool,
    favorites: Option<Favorites>,
    saving: Option<PendingSave>,
    notice: Option<&'static str>,
    artwork: Artwork,
}

impl Browser {
    pub fn new(root: PathBuf) -> Self {
        Self {
            parents: vec![],
            page: Page::new(Location::Root),
            root,
            details: None,
            pending: None,
            base: PathBuf::from("."),
            history: None,
            pending_zoom: None,
            options: ListingOptions::default(),
            restoring: false,
            favorites: None,
            saving: None,
            notice: None,
            artwork: Artwork::default(),
        }
    }

    pub fn starting(&self) -> bool {
        self.history.is_none()
            && matches!(self.page.location, Location::Root)
            && matches!(self.page.listing, Listing::Queued | Listing::Reading)
    }

    pub fn polling_history(&self) -> bool {
        self.history.as_ref().is_some_and(History::needs_poll)
    }

    pub fn loading(&self) -> bool {
        self.artwork.pending()
            || self.saving.is_some()
            || matches!(self.page.listing, Listing::Queued | Listing::Reading)
    }

    pub fn update(&mut self) -> bool {
        if let Some(file) = self.history.as_ref().and_then(History::take_failure) {
            self.notice = Some(match file {
                history::File::Navigation => "Could not save library position",
                history::File::Recent => "Could not save recent games",
                history::File::Zoom => "Could not save UI size",
            });
            return true;
        }
        if self.artwork.update() {
            return true;
        }
        if let Some(pending) = &self.saving {
            let Some(result) = pending.result() else {
                return false;
            };
            self.saving = None;
            match result {
                Ok(saved) => self.saved(saved),
                Err(_) => self.notice = Some("Could not save favorites"),
            }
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
                    Ok((entries, local)) => {
                        if let Some(local) = local {
                            self.history = local.history;
                            self.favorites = local.favorites;
                            self.notice = match (&mut self.history, &self.favorites) {
                                (None, None) => Some("History and favorites unavailable"),
                                (None, _) => Some("History and UI size won't save"),
                                (Some(history), favorites) => {
                                    if let Some(percent) = self.pending_zoom.take() {
                                        history.set_zoom(percent);
                                    }
                                    favorites.is_none().then_some("Could not load favorites")
                                }
                            };
                        }
                        self.loaded(entries);
                    }
                    Err(error) => self.failed(error.kind()),
                }
                return true;
            }
        }

        if matches!(self.page.listing, Listing::Queued) {
            let (tx, rx) = mpsc::channel();
            let request = self.page.location.clone();
            let base = self.base.clone();
            let root = self.root.clone();
            let paths = if matches!(request, Location::Recent) {
                self.history
                    .as_ref()
                    .map(|h| h.recent.clone())
                    .unwrap_or_default()
            } else if matches!(request, Location::Favorites) {
                self.favorites
                    .iter()
                    .flat_map(|f| f.paths.iter().cloned())
                    .collect()
            } else {
                Vec::new()
            };
            let options = self.options;
            let worker = thread::Builder::new().spawn(move || {
                let _ = tx.send(request.read(&root, &base, paths, options));
            });
            if let Err(error) = worker {
                self.failed(error.kind());
                return true;
            }
            self.pending = Some(rx);
            self.page.listing = Listing::Reading;
        }
        false
    }

    fn loaded(&mut self, entries: Vec<Entry>) {
        self.restoring = false;
        let step = self.history.as_mut().and_then(|h| h.next(&entries));
        self.page.listing = Listing::Ready(entries);
        if let Some((index, descend)) = step {
            self.page.select(index);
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
        let next = Page::new(location);
        self.parents.push(std::mem::replace(&mut self.page, next));
    }

    fn remember(&self) {
        if let Some(history) = &self.history {
            history.save(&self.parents, &self.page);
        }
    }

    pub fn navigate(&mut self, movement: Movement, repeat: bool) -> bool {
        let Listing::Ready(entries) = &self.page.listing else {
            return false;
        };
        let cursor = &mut self.page.cursor;
        let Some(index) = cursor.selected() else {
            return false;
        };
        if self.details.is_some() {
            return false;
        }
        self.notice = None;
        match movement {
            _ if matches!(
                self.page.location,
                Location::Recent | Location::Collections | Location::Playlist(_)
            ) =>
            {
                // Preserve curated and chronological order instead of jumping by initial.
                movement.apply(cursor, repeat);
            }
            Movement::List(_) => {
                movement.apply(cursor, repeat);
            }
            Movement::PreviousGroup if index > 0 => {
                // The previous row belongs to the group we want in both cases:
                // inside a group and already at its first row.
                let key = group(&entries[index - 1]);
                let first = entries[..index]
                    .iter()
                    .rposition(|e| group(e) != key)
                    .map_or(0, |i| i + 1);
                cursor.select(first);
            }
            Movement::PreviousGroup => return false,
            Movement::NextGroup => {
                let key = group(&entries[index]);
                let Some(next) = (index + 1..entries.len()).find(|&i| group(&entries[i]) != key)
                else {
                    return false;
                };
                cursor.select(next);
            }
        }
        if cursor.selected() == Some(index) {
            return false;
        }
        self.remember();
        true
    }

    pub fn open(&mut self, index: usize, play: bool) -> Option<Game> {
        let Listing::Ready(entries) = &self.page.listing else {
            return None;
        };
        self.notice = None;
        let entry = entries.get(index)?.clone();
        self.page.select(index);
        let mut launch = None;
        match entry {
            Entry::Game(game) if play => launch = Some(game),
            Entry::Game(game) => self.details = Some(game),
            Entry::Folder(location) => self.enter(location),
        }
        self.remember();
        launch
    }

    pub fn reload(&mut self) {
        self.page = Page::new(self.page.location.clone());
    }

    pub fn can_go_back(&self) -> bool {
        self.details.is_some() || !self.parents.is_empty()
    }

    pub fn back(&mut self) {
        if self.details.take().is_some() {
            // A save warning may have arrived while the header was hidden.
            return;
        }
        self.notice = None;
        if let Some(page) = self.parents.pop() {
            self.restoring = false;
            if let Some(history) = &mut self.history {
                history.cancel();
            }
            self.page = page;
            self.remember();
        }
    }

    pub fn favorite_selected(&self) -> Option<bool> {
        if self.details.is_some() {
            return None;
        }
        let Entry::Game(game) = self.page.selected()? else {
            return None;
        };
        Some(self.favorites.as_ref()?.contains(&self.root, game))
    }

    pub fn toggle_favorite(&mut self) {
        if self.saving.is_some() || self.details.is_some() {
            return;
        }
        let Some(Entry::Game(game)) = self.page.selected() else {
            return;
        };
        let Some(favorites) = &self.favorites else {
            // Never replace an unreadable list with a new, empty one.
            self.notice = Some("Could not load favorites");
            return;
        };
        let Ok(path) = game.path.strip_prefix(&self.root) else {
            return;
        };
        self.notice = None;
        match favorites.toggle(path) {
            Ok(pending) => self.saving = Some(pending),
            Err(_) => self.notice = Some("Could not save favorites"),
        }
    }

    pub fn zoom(&self) -> Option<u16> {
        self.history.as_ref()?.zoom
    }

    pub fn set_zoom(&mut self, percent: u16) {
        if let Some(history) = &mut self.history {
            history.set_zoom(percent);
        } else {
            self.pending_zoom = Some(percent);
            if !self.starting() {
                self.notice = Some("History and UI size won't save");
            }
        }
    }

    // The host calls this once, only after the core produces its first frame.
    // The library stays frozen during gameplay so the launch row is still selected.
    pub fn played(&mut self) {
        let (Some(history), Some(Entry::Game(game))) = (&mut self.history, self.page.selected())
        else {
            return;
        };
        history.played(&game.path);
        if history.recent.is_empty() {
            return;
        }
        if matches!(self.page.location, Location::Recent)
            && let Listing::Ready(entries) = &mut self.page.listing
        {
            let index = self.page.cursor.selected().unwrap_or(self.page.initial);
            entries[..=index].rotate_right(1);
            self.page.select(0);
        }
        self.sync_shortcuts();
        self.remember();
    }

    // Keep the physical selection stable when the first game is played or
    // the first/last favorite changes while a parent page is cached.
    fn sync_shortcuts(&mut self) {
        let root = self.parents.first_mut().unwrap_or(&mut self.page);
        let Listing::Ready(entries) = &mut root.listing else {
            return;
        };
        let recent = self.history.as_ref().is_some_and(|h| !h.recent.is_empty());
        let favorites = self.favorites.as_ref().is_some_and(|f| !f.paths.is_empty());
        let mut index = root.cursor.selected().unwrap_or(root.initial);
        if recent && !matches!(entries.first(), Some(Entry::Folder(Location::Recent))) {
            entries.insert(0, Entry::Folder(Location::Recent));
            index += 1;
        }
        let at = usize::from(recent);
        let present = matches!(entries.get(at), Some(Entry::Folder(Location::Favorites)));
        if favorites != present {
            if favorites {
                entries.insert(at, Entry::Folder(Location::Favorites));
                index += usize::from(index >= at);
            } else {
                entries.remove(at);
                index -= usize::from(index > at);
            }
        }
        let index = index.min(entries.len().saturating_sub(1));
        if index != root.cursor.selected().unwrap_or(root.initial) {
            root.initial = index;
            root.cursor = ListState::new(index);
        }
    }

    fn saved(&mut self, favorites: Favorites) {
        if matches!(self.page.location, Location::Favorites)
            && let Listing::Ready(entries) = &mut self.page.listing
        {
            let index = self.page.cursor.selected().unwrap_or(self.page.initial);
            // A single save can remove one item. The user may already have
            // moved elsewhere in the list while it was being written.
            let Some(removed) = entries.iter().position(|entry| match entry {
                Entry::Game(game) => !favorites.contains(&self.root, game),
                _ => false,
            }) else {
                return;
            };
            entries.remove(removed);
            let next = index - usize::from(removed < index);
            if entries.is_empty() {
                self.details = None;
                self.back();
            } else {
                let target = next.min(entries.len() - 1);
                self.page.select(target);
            }
        }
        self.favorites = Some(favorites);
        self.sync_shortcuts();
        self.remember();
    }

    pub fn game_selected(&self) -> bool {
        matches!(self.page.selected(), Some(Entry::Game(_)))
    }

    fn empty_message(&self) -> &'static str {
        match self.page.location {
            Location::Root => "No games or systems",
            Location::Folder(_) => "Empty folder",
            Location::Collections => "No collections",
            Location::Playlist(_) => "No games in this collection",
            Location::Favorites => "No favorites available",
            Location::Recent => "No recent games available",
        }
    }

    pub fn view(
        &mut self,
        width: f32,
        battery: Option<Battery>,
    ) -> (View<'_>, Option<&'static str>) {
        let cover = match self.page.selected() {
            Some(Entry::Game(game)) if self.details.is_none() && width >= 480.0 => {
                Some(game.path.as_path())
            }
            _ => None,
        };
        self.artwork.select(cover);
        if let Some(game) = &self.details {
            let filename = game.path.file_name().unwrap_or_default().to_string_lossy();
            let emulator = game.emulator.as_deref().unwrap_or("Not assigned");
            let details = column([
                title(&game.name),
                text("File", 18.0).color(MUTED),
                text(filename, 22.0),
                text("Emulator hint", 18.0).color(MUTED),
                text(emulator, 22.0),
            ])
            .gap(10.0)
            .padding_x(16.0)
            .grow();
            return (details, None);
        }
        let heading = self.notice.unwrap_or_else(|| self.page.location.name());
        let message = |label| column([spacer(), text(label, 26.0).center_text(), spacer()]).grow();
        let (content, action) = match &self.page.listing {
            Listing::Queued | Listing::Reading => (message("Loading…"), None),
            Listing::Failed(kind) => (
                column([
                    spacer(),
                    text("Could not open folder", 26.0).center_text(),
                    text(kind.to_string(), 20.0).center_text().color(MUTED),
                    spacer(),
                ])
                .gap(8.0)
                .grow()
                .on_click(Message::Retry)
                .focused(true),
                Some("Retry"),
            ),
            Listing::Ready(entries) if entries.is_empty() => (
                message(self.empty_message())
                    .on_click(Message::Retry)
                    .focused(true),
                Some("Refresh"),
            ),
            Listing::Ready(entries) => {
                let rows = menu_list(&mut self.page.cursor, entries.len(), 48.0, |i, selected| {
                    let status = match &entries[i] {
                        Entry::Game(game) => {
                            let mut status = String::new();
                            if matches!(
                                self.page.location,
                                Location::Recent | Location::Favorites | Location::Playlist(_)
                            ) {
                                status = collections::system_label(&self.root, game);
                            }
                            if !matches!(self.page.location, Location::Favorites)
                                && let Some(favorites) = &self.favorites
                                && favorites.contains(&self.root, game)
                            {
                                if !status.is_empty() {
                                    status.push_str("  ");
                                }
                                status.push('★');
                            }
                            status
                        }
                        _ => "Folder".into(),
                    };
                    item(entries[i].name(), selected, status).on_click(Message::Browse(i))
                });
                let content = if let Some((w, h, pixels)) = self.artwork.image() {
                    let scale = (width * 0.33 / w as f32).min(230.0 / h as f32);
                    let cover = image(w, h, pixels)
                        .width(w as f32 * scale)
                        .height(h as f32 * scale);
                    row([rows, cover]).gap(16.0).grow()
                } else {
                    rows
                };
                (content, Some("Open"))
            }
        };
        let header = if let Some(battery) = battery {
            row([title(heading).grow(), battery.badge()])
        } else {
            title(heading)
        };
        (column([header, content]).grow(), action)
    }
}
