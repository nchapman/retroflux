use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use retroflux_library::{Entry, Folder, Game, read_root};
use retroflux_ui::{ListState, Navigation, column, list, text};

use super::{MUTED, Message, View, item, title};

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
    listing: Listing,
}

impl Page {
    fn new(location: Location) -> Self {
        Self {
            location,
            cursor: ListState::default(),
            listing: Listing::Queued,
        }
    }
}

pub(super) struct Browser {
    parents: Vec<Page>,
    page: Page,
    details: Option<Game>,
    pending: Option<Receiver<io::Result<Vec<Entry>>>>,
}

impl Browser {
    pub fn new(root: PathBuf) -> Self {
        Self {
            parents: vec![],
            page: Page::new(Location::Root(root)),
            details: None,
            pending: None,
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
                self.page.listing = match result {
                    Ok(entries) => Listing::Ready(entries),
                    Err(e) => Listing::Failed(e.kind()),
                };
                return true;
            }
        }

        if matches!(self.page.listing, Listing::Queued) {
            let (tx, rx) = mpsc::channel();
            let request = self.page.location.clone();
            let worker = thread::Builder::new().spawn(move || {
                let result = match request {
                    Location::Root(root) => read_root(root, EXTENSIONS),
                    Location::Folder(folder) => folder.read(EXTENSIONS),
                };
                let _ = tx.send(result);
            });
            if let Err(error) = worker {
                self.page.listing = Listing::Failed(error.kind());
                return true;
            }
            self.pending = Some(rx);
            self.page.listing = Listing::Reading;
        }
        false
    }

    pub fn navigate(&mut self, movement: Navigation) -> bool {
        self.details.is_none() && self.page.cursor.navigate(movement)
    }

    pub fn open(&mut self, index: usize, play: bool) -> Option<Game> {
        let Listing::Ready(entries) = &self.page.listing else {
            return None;
        };
        self.page.cursor.select(index);
        match &entries[index] {
            Entry::Game(game) if play => return Some(game.clone()),
            Entry::Game(game) => self.details = Some(game.clone()),
            Entry::Folder(folder) => {
                let next = Page::new(Location::Folder(folder.clone()));
                self.parents.push(std::mem::replace(&mut self.page, next));
            }
        }
        None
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
            self.page = page;
        }
    }

    pub fn game_selected(&self) -> bool {
        matches!(&self.page.listing, Listing::Ready(entries)
            if matches!(entries.get(self.page.cursor.selected().unwrap_or(0)), Some(Entry::Game(_))))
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
                let rows = list(&mut self.page.cursor, entries.len(), 48.0, |i, selected| {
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
