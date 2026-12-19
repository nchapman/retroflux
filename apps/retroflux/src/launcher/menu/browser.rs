use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use retroflux_library::{Entry, Folder, Game, read_root};
use retroflux_ui::{ListState, column, text};

use super::{MUTED, Message, Movement, View, item, menu_list, title};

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
enum Location {
    Root(PathBuf),
    Folder(Folder),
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
    let letter = entry
        .name()
        .chars()
        .next()
        .filter(|c| c.is_alphabetic())
        .and_then(|c| c.to_lowercase().next());
    (matches!(entry, Entry::Folder(_)), letter)
}

type ReadResult = io::Result<(Vec<Entry>, Option<History>)>;

pub(super) struct Browser {
    parents: Vec<Page>,
    page: Page,
    details: Option<Game>,
    pending: Option<Receiver<ReadResult>>,
    base: PathBuf,
    history: Option<History>,
    restoring: bool,
}

impl Browser {
    pub fn new(root: PathBuf) -> Self {
        Self {
            parents: vec![],
            page: Page::new(Location::Root(root)),
            details: None,
            pending: None,
            base: PathBuf::from("."),
            history: None,
            restoring: false,
        }
    }

    pub fn loading(&self) -> bool {
        matches!(self.page.listing, Listing::Queued | Listing::Reading)
    }

    pub fn update(&mut self) -> bool {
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
                    Ok((entries, history)) => {
                        if let Some(history) = history {
                            self.history = Some(history);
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
            let base = self.history.is_none().then(|| self.base.clone());
            let worker = thread::Builder::new().spawn(move || {
                let result = match request {
                    Location::Root(root) => read_root(&root, EXTENSIONS).map(|entries| {
                        let history = base.and_then(|base| History::load(&root, &base).ok());
                        (entries, history)
                    }),
                    Location::Folder(folder) => {
                        folder.read(EXTENSIONS).map(|entries| (entries, None))
                    }
                };
                let _ = tx.send(result);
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
            if descend && let Some(Entry::Folder(folder)) = self.page.selected() {
                self.restoring = true;
                self.enter(folder.clone());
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

    fn enter(&mut self, folder: Folder) {
        let next = Page::new(Location::Folder(folder));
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
        match movement {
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
        let entry = entries.get(index)?.clone();
        self.page.select(index);
        let mut launch = None;
        match entry {
            Entry::Game(game) if play => launch = Some(game),
            Entry::Game(game) => self.details = Some(game),
            Entry::Folder(folder) => self.enter(folder),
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
        let heading = match &self.page.location {
            Location::Root(_) => "Library",
            Location::Folder(folder) => &folder.name,
        };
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
                    let status = if matches!(entries[i], Entry::Folder(_)) {
                        "Folder"
                    } else {
                        ""
                    };
                    item(entries[i].name(), selected, status).on_click(Message::Browse(i))
                });
                (rows, Some("Open"))
            }
        };
        (column([title(heading), content]).grow(), action)
    }
}
