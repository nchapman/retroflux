use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use retroflux_library::{
    Folder, Game,
    collections::{self, Collection},
    read_root,
};
use retroflux_ui::{ListState, column, text};

use super::{MUTED, Message, Movement, View, item, menu_list, title};

mod favorites;
use favorites::{Favorites, PendingSave};
mod history;
use history::History;

#[cfg(test)]
mod tests;

// This is browsing policy, not a claim that a particular core supports a file.
const EXTENSIONS: &[&str] = &[
    "gb", "gbc", "gba", "nes", "fds", "sfc", "smc", "n64", "v64", "z64", "md", "gen", "sms", "gg",
    "pce", "ws", "wsc", "ngp", "ngc", "neo", "cue", "chd", "iso", "pbp", "m3u", "zip", "pulse",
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
            Self::Favorites => "Favorites",
            Self::Collections => "Collections",
            Self::Playlist(list) => &list.name,
        }
    }

    fn read(self, root: &Path, base: &Path, paths: Vec<PathBuf>) -> ReadResult {
        let entries = match self {
            Self::Root => {
                let files = read_root(root, EXTENSIONS)?;
                let history = History::load(root, base).ok();
                let favorites = Favorites::load(root, base).ok();
                let mut entries = Vec::new();
                if favorites.as_ref().is_some_and(|f| !f.paths.is_empty()) {
                    entries.push(Entry::Folder(Location::Favorites));
                }
                if collections::discover(root).is_ok_and(|lists| !lists.is_empty()) {
                    entries.push(Entry::Folder(Location::Collections));
                }
                entries.extend(files.into_iter().map(Entry::from));
                return Ok((entries, Some(Local { history, favorites })));
            }
            Self::Folder(folder) => folder
                .read(EXTENSIONS)?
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
    restoring: bool,
    favorites: Option<Favorites>,
    saving: Option<PendingSave>,
    notice: Option<&'static str>,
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
            restoring: false,
            favorites: None,
            saving: None,
            notice: None,
        }
    }

    pub fn loading(&self) -> bool {
        self.saving.is_some() || matches!(self.page.listing, Listing::Queued | Listing::Reading)
    }

    pub fn update(&mut self) -> bool {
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
                            self.notice = self
                                .favorites
                                .is_none()
                                .then_some("Could not load favorites");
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
            let paths = if matches!(request, Location::Favorites) {
                self.favorites
                    .iter()
                    .flat_map(|f| f.paths.iter().cloned())
                    .collect()
            } else {
                Vec::new()
            };
            let worker = thread::Builder::new().spawn(move || {
                let _ = tx.send(request.read(&root, &base, paths));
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
                Location::Collections | Location::Playlist(_)
            ) =>
            {
                // Collections have no alphabetical index.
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
        self.notice = None;
        if self.details.take().is_none()
            && let Some(page) = self.parents.pop()
        {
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

    fn saved(&mut self, favorites: Favorites) {
        let root = self.parents.first_mut().unwrap_or(&mut self.page);
        if let Listing::Ready(entries) = &mut root.listing {
            let present = matches!(entries.first(), Some(Entry::Folder(Location::Favorites)));
            if present == favorites.paths.is_empty() {
                let index = root.cursor.selected().unwrap_or(root.initial);
                root.initial = if present {
                    entries.remove(0);
                    index.saturating_sub(1)
                } else {
                    entries.insert(0, Entry::Folder(Location::Favorites));
                    index + 1
                };
                root.cursor = ListState::new(root.initial);
            }
        }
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
        self.remember();
    }

    pub fn game_selected(&self) -> bool {
        matches!(self.page.selected(), Some(Entry::Game(_)))
    }

    pub fn view(&mut self) -> (View<'_>, Option<&'static str>) {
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
        let (content, action) = match &self.page.listing {
            Listing::Queued | Listing::Reading => (text("Loading…", 26.0).padding_x(16.0), None),
            Listing::Failed(kind) => (
                text(format!("Cannot read folder: {kind}"), 24.0)
                    .padding_x(16.0)
                    .on_click(Message::Retry)
                    .focused(true),
                Some("Retry"),
            ),
            Listing::Ready(entries) if entries.is_empty() => (
                text("No games or folders", 26.0)
                    .padding_x(16.0)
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
                                Location::Favorites | Location::Playlist(_)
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
                (rows, Some("Open"))
            }
        };
        (column([title(heading), content]).grow(), action)
    }
}
