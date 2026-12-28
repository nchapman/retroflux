//! Choosing where games live: first launch, a library that has gone missing,
//! and changing folders later. The frontend decides when to ask the host for
//! a folder or permission. The host only reports what the system answered.
use std::path::{Path, PathBuf};

use retroflux_ui::clean::{Header, Hint, Icon, Row, Screen, Style};
use retroflux_ui::{Color, Frame, ListState, Navigation, Ui, Viewport};

use crate::emulators::InstalledCores;
use crate::environment::location::{Contents, Location, Opened, copy_private_saves, inspect};
use crate::environment::{Root, directory_exists};
use crate::menu::{Message, Movement};
use crate::{AppResult, Request};

/// What a host knows about its installation. Everything else about choosing,
/// opening and changing a library is the same on every system.
pub struct Installation {
    /// App-owned storage for settings and history.
    pub data: PathBuf,
    pub cores: InstalledCores,
    /// Where a new library goes unless the player picks another folder.
    pub home: PathBuf,
    /// Whether the app can already use ordinary paths in shared storage.
    pub storage_access: bool,
    /// The system ended the app while its folder picker was open. The answer
    /// follows as an ordinary event.
    pub choosing: bool,
    /// An app-owned library from an earlier version, usable without permission.
    pub previous: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Choose,
    Home,
    Previous,
    Retry,
    /// Continue to the system's permission screen.
    Allow,
    /// Use the picked folder as a new library, or only for games.
    CreateHere,
    UseGames,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Waiting {
    Folder,
    Access(Action),
}

#[derive(Default)]
enum Page {
    #[default]
    Start,
    Access(Action),
    Picked {
        folder: PathBuf,
        games: bool,
    },
}

pub(crate) enum Outcome {
    None,
    Request(Request),
    Open(Opened),
    Close,
}

pub(crate) struct Setup {
    installation: Installation,
    location: Option<Location>,
    /// A library is behind this screen, so Back can return to it.
    open: bool,
    visible: bool,
    page: Page,
    waiting: Option<Waiting>,
    note: Option<String>,
    cursor: ListState,
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Setup {
    /// Open the saved library if it is available, otherwise explain what to do.
    pub fn new(installation: Installation) -> (Self, Option<Opened>) {
        let (location, note) = match Location::load(&installation.data) {
            Ok(location) => (location, None),
            Err(error) => {
                eprintln!("Could not read the library location: {error}");
                (
                    None,
                    Some("Your saved library folder couldn't be read. Choose it again."),
                )
            }
        };
        let mut setup = Self {
            installation,
            location,
            open: false,
            visible: true,
            page: Page::Start,
            waiting: None,
            note: note.map(str::to_owned),
            cursor: ListState::default(),
        };
        // Without access Android can still list folders but hides the games.
        let blocked = setup.location.is_some()
            && !setup.installation.storage_access
            && setup.needs_access(Action::Retry);
        if blocked {
            setup.go(Page::Access(Action::Retry));
            return (setup, None);
        }
        let opened = setup.location.as_ref().and_then(|location| {
            location
                .open(&setup.installation.cores)
                .map_err(|error| eprintln!("Could not open the library: {error}"))
                .ok()
        });
        if opened.is_some() {
            setup.opened();
        }
        if setup.installation.choosing {
            setup.show();
            setup.waiting = Some(Waiting::Folder);
        }
        (setup, opened)
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn data(&self) -> &Path {
        &self.installation.data
    }

    /// The current folder's name, for the settings list.
    pub fn label(&self) -> String {
        self.location
            .as_ref()
            .map(|location| name(location.shown()))
            .unwrap_or_default()
    }

    pub fn show(&mut self) {
        self.visible = true;
        self.go(Page::Start);
    }

    fn opened(&mut self) {
        self.open = true;
        self.visible = false;
        self.go(Page::Start);
        self.note = None;
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.waiting = None;
        self.note = None;
        self.cursor = ListState::default();
    }

    pub fn can_go_back(&self) -> bool {
        self.open || self.waiting.is_some() || !matches!(self.page, Page::Start)
    }

    pub fn back(&mut self) -> Outcome {
        if self.waiting.take().is_some() {
            self.cursor = ListState::default();
        } else if !matches!(self.page, Page::Start) {
            self.go(Page::Start);
        } else if self.open {
            self.visible = false;
            self.note = None;
            return Outcome::Close;
        }
        Outcome::None
    }

    pub fn navigate(&mut self, movement: Movement, repeat: bool) -> bool {
        match movement {
            Movement::List(direction @ (Navigation::Up | Navigation::Down)) if !repeat => {
                self.cursor.navigate_wrapping(direction)
            }
            Movement::List(direction) => self.cursor.navigate(direction),
            _ => false,
        }
    }

    pub fn apply(&mut self, action: Action) -> Outcome {
        if self.waiting.is_some() {
            return Outcome::None;
        }
        let action = match (&self.page, action) {
            (Page::Access(next), Action::Allow) => {
                self.waiting = Some(Waiting::Access(*next));
                self.cursor = ListState::default();
                return Outcome::Request(Request::StorageAccess);
            }
            (_, action) => action,
        };
        if !self.installation.storage_access && self.needs_access(action) {
            self.go(Page::Access(action));
            return Outcome::None;
        }
        let result = match action {
            Action::Choose => {
                self.waiting = Some(Waiting::Folder);
                self.note = None;
                self.cursor = ListState::default();
                return Outcome::Request(Request::ChooseFolder);
            }
            Action::Home => self.adopt(Location {
                files: self.installation.home.clone(),
                games: None,
            }),
            Action::Previous => match self.installation.previous.clone() {
                Some(files) => self.adopt(Location { files, games: None }),
                None => return Outcome::None,
            },
            Action::Retry => match self.location.clone() {
                Some(location) => location.open(&self.installation.cores),
                None => return Outcome::None,
            },
            Action::CreateHere | Action::UseGames => {
                let Page::Picked { folder, .. } = &self.page else {
                    return Outcome::None;
                };
                let folder = folder.clone();
                self.adopt(if action == Action::UseGames {
                    self.separate(folder)
                } else {
                    Location {
                        files: folder,
                        games: None,
                    }
                })
            }
            Action::Allow => return Outcome::None,
        };
        self.finish(result)
    }

    fn needs_access(&self, action: Action) -> bool {
        match action {
            Action::Previous | Action::Allow => false,
            Action::Retry => !self
                .location
                .as_ref()
                .zip(self.installation.previous.as_ref())
                .is_some_and(|(location, previous)| location.files == *previous),
            _ => true,
        }
    }

    /// Games stay where they are. BIOS files and saves need a folder of their
    /// own; creating them beside the games would write outside the choice.
    fn separate(&self, games: PathBuf) -> Location {
        let home = &self.installation.home;
        let own = home.canonicalize().is_ok_and(|home| {
            games.parent() == Some(&home) && name(&games).eq_ignore_ascii_case("ROMs")
        });
        Location {
            files: home.clone(),
            games: (!own).then_some(games),
        }
    }

    /// Prepare and open a new choice before recording it. On any failure the
    /// current library and the saved location stay as they were.
    fn adopt(&mut self, location: Location) -> AppResult<Opened> {
        location.create(&self.installation.cores)?;
        let opened = location.open(&self.installation.cores)?;
        if self.location.is_none() {
            copy_private_saves(&self.installation.data.join("Saves"), &location)
                .map_err(|error| format!("Couldn't copy your existing saves: {error}"))?;
        }
        location.save(&self.installation.data)?;
        self.location = Some(location);
        Ok(opened)
    }

    fn finish(&mut self, result: AppResult<Opened>) -> Outcome {
        match result {
            Ok(opened) => {
                self.opened();
                Outcome::Open(opened)
            }
            Err(error) => {
                eprintln!("Could not open the library: {error}");
                self.note = Some(error.to_string());
                Outcome::None
            }
        }
    }

    /// The system can grant or revoke access at any time, not only on request.
    pub fn access(&mut self, granted: bool) -> Outcome {
        self.installation.storage_access = granted;
        let Some(Waiting::Access(next)) = self.waiting else {
            return Outcome::None;
        };
        self.waiting = None;
        if granted {
            self.go(Page::Start);
            return self.apply(next);
        }
        self.note = Some("Access is still off, so Retroflux can't use your folders yet.".into());
        Outcome::None
    }

    /// A late answer to a request that the player gave up on is ignored.
    pub fn folder(&mut self, picked: Result<Option<PathBuf>, String>) -> Outcome {
        if self.waiting != Some(Waiting::Folder) {
            return Outcome::None;
        }
        self.waiting = None;
        let folder = match picked {
            Ok(Some(folder)) => folder,
            Ok(None) => return Outcome::None,
            Err(error) => {
                self.note = Some(error);
                return Outcome::None;
            }
        };
        self.go(Page::Start);
        let inspected = Root::open(&folder)
            .and_then(|root| Ok((root.path().to_owned(), inspect(root.path())?)));
        match inspected {
            Ok((folder, Contents::Library)) => {
                let result = self.adopt(Location {
                    files: folder,
                    games: None,
                });
                return self.finish(result);
            }
            Ok((folder, Contents::System)) => {
                self.note = Some(format!(
                    "“{}” holds games for one system. Choose the folder that contains it.",
                    name(&folder)
                ));
            }
            Ok((folder, contents)) => self.go(Page::Picked {
                folder,
                games: contents == Contents::Games,
            }),
            Err(error) => self.note = Some(error.to_string()),
        }
        Outcome::None
    }

    fn text(&self) -> (String, String) {
        let home = self.installation.home.display();
        match (self.waiting, &self.page) {
            (Some(Waiting::Folder), _) => (
                "Choose a folder".into(),
                "Pick your games folder in the window that opened.".into(),
            ),
            (Some(Waiting::Access(_)), _) => (
                "Allow file access".into(),
                "Turn on file access for Retroflux, then come back here.".into(),
            ),
            (None, Page::Access(_)) => (
                "Allow file access".into(),
                "Retroflux needs your permission to read your games and keep saves in a folder you can reach. Turn it on in the next screen, then come back.".into(),
            ),
            (None, Page::Picked { folder, games: true }) => (
                name(folder),
                format!("Found games sorted by system. BIOS files and saves will go in {home}."),
            ),
            (None, Page::Picked { folder, games: false }) => (
                name(folder),
                "No system folders here yet. Start a library with folders for ROMs, BIOS files and saves, or use this folder only for games.".into(),
            ),
            (None, Page::Start) => match &self.location {
                Some(location) if self.open => (
                    "Library folder".into(),
                    format!("Your games are in {}.", location.shown().display()),
                ),
                Some(location) => (
                    "Library not found".into(),
                    format!(
                        "Can't open {}. If it's on a card or drive, connect it and try again.",
                        location.shown().display()
                    ),
                ),
                None => (
                    "Welcome to Retroflux".into(),
                    "Choose the folder where you keep your games, or start with a new one.".into(),
                ),
            },
        }
    }

    fn rows(&self) -> Vec<(&'static str, Icon, Message)> {
        use Action::*;
        let row = |label, icon, action| (label, icon, Message::Setup(action));
        if self.waiting.is_some() {
            return vec![("Cancel", Icon::Back, Message::Back)];
        }
        match &self.page {
            Page::Access(_) => vec![
                row("Continue", Icon::Check, Allow),
                ("Not Now", Icon::Back, Message::Back),
            ],
            Page::Picked { games, .. } => {
                let mut rows = vec![
                    row("Use for Games", Icon::Folder, UseGames),
                    row("Create a Library Here", Icon::Plus, CreateHere),
                ];
                if !games {
                    rows.reverse();
                }
                rows.push(row("Choose Another Folder", Icon::Search, Choose));
                rows
            }
            Page::Start => {
                let mut rows = Vec::new();
                if self.location.is_some() && !self.open {
                    rows.push(row("Try Again", Icon::Reset, Retry));
                }
                rows.push(row("Choose Games Folder", Icon::Folder, Choose));
                let home = &self.installation.home;
                if self
                    .location
                    .as_ref()
                    .is_none_or(|l| l.files != *home || l.games.is_some())
                {
                    // Reinstalling finds the old folder; say so before using it.
                    let exists = directory_exists(&home.join("ROMs")).unwrap_or(false);
                    rows.push(if exists {
                        row("Use Retroflux Folder", Icon::Layers, Home)
                    } else {
                        row("Create Retroflux Folder", Icon::Plus, Home)
                    });
                }
                if let Some(previous) = &self.installation.previous
                    && self.location.as_ref().is_none_or(|l| l.files != *previous)
                    && directory_exists(&previous.join("ROMs")).unwrap_or(false)
                {
                    rows.push(row("Use App Storage", Icon::Save, Previous));
                }
                rows
            }
        }
    }

    pub fn layout(
        &mut self,
        ui: &mut Ui,
        viewport: Viewport,
        accent: Color,
        header: Header<'_>,
    ) -> Frame<Message> {
        let mut screen = Screen::with_accent(ui, viewport, Style::Settings, accent);
        let (title, text) = self.text();
        screen.header(Header {
            title: &title,
            context: "Retroflux",
            icon: Icon::Folder,
            ..header
        });
        let back = self
            .can_go_back()
            .then_some(Hint::new("B", "Back", Message::Back));
        screen.footer(
            "",
            back.into_iter()
                .chain([Hint::new("A", "Select", Message::Confirm)]),
        );
        screen.paragraph(self.note.as_deref().unwrap_or(&text));
        let rows = self.rows();
        screen.list(&mut self.cursor, rows.len(), |i| {
            let (label, icon, message) = rows[i];
            Row::new(label, message).icon(icon)
        });
        screen.finish()
    }
}
