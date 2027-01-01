//! Setting up the one Retroflux folder that holds games, saves and BIOS files:
//! first launch, a folder that has gone missing, and changing it later. The
//! frontend decides when to ask the host for a folder or permission. The host
//! only reports what the system answered.
use std::convert::Infallible;
use std::path::{Path, PathBuf};

use retroflux_ui::clean::{Header, Hint, Icon, Row, Screen, Style};
use retroflux_ui::{Color, Frame, ListState, Navigation, Ui, Viewport};
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef};

use crate::emulators::InstalledCores;
use crate::environment::location::{Location, Opened, Picked, has_roms, inspect};
use crate::menu::{Message, Movement};
use crate::{AppResult, Request};

/// What a host knows about its installation. Everything else about choosing,
/// opening and changing a library is the same on every system.
pub struct Installation {
    /// App-owned storage for settings and history.
    pub data: PathBuf,
    pub cores: InstalledCores,
    /// Where to look for a folder left by an earlier installation. It is at the
    /// top of the player's own storage. A new one is never made without asking.
    pub home: PathBuf,
    /// Whether the app can already use ordinary paths in shared storage.
    pub storage_access: bool,
    /// The system ended the app while its folder picker was open. The answer
    /// follows as an ordinary event.
    pub choosing: bool,
    /// The host can open a folder in the system's file manager.
    pub shows_folders: bool,
    /// Name a folder the way this system's own screens do.
    pub describe: fn(&Path) -> String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Explain where a new folder can go.
    New,
    /// Pick a folder, either to fill in or that is already set up.
    Choose {
        new: bool,
    },
    /// Use the folder left by an earlier installation.
    Found,
    Retry,
    /// Continue to the system's permission screen.
    Allow,
    /// Set up the folder on the confirmation page.
    Create,
    /// Show the folder in the system's file manager.
    Show,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Waiting {
    Folder { new: bool },
    Access(Action),
}

#[derive(Default)]
enum Page {
    #[default]
    Start,
    New,
    /// Ask for permission, then return to the page and continue.
    Access(Action, Box<Page>),
    /// Confirm where the folder goes when the player may not expect it.
    Confirm(PathBuf),
    /// A new folder is set up. Wait for games before opening the library.
    Ready,
}

pub(crate) enum Outcome {
    /// No change to the displayed page or its targets.
    Ignored,
    None,
    Request(Request),
    Open(Box<Opened>),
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
    // Revisiting even the same page starts a fresh interaction.
    visit: u64,
    found: bool,
    changes: SharedSubjectMutRef<'static, Setup, Infallible>,
    rows: Vec<(&'static str, Icon, Message)>,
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
                retroflux_core::log!("Could not read the library location: {error}");
                (
                    None,
                    Some("Your settings couldn't be read. Choose your Retroflux folder again."),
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
            visit: 0,
            found: false,
            changes: Self::changes(),
            rows: Vec::new(),
            note: None,
            cursor: ListState::default(),
        };
        setup.set_waiting(None);
        setup.note = note.map(str::to_owned);
        // Without access Android can still list folders but hides the games.
        if setup.location.is_some() && !setup.installation.storage_access {
            setup.go(Page::Access(Action::Retry, Box::default()));
            return (setup, None);
        }
        let opened = setup.location.as_ref().and_then(|location| {
            location
                .open(&setup.installation.cores)
                .map_err(|error| retroflux_core::log!("Could not open the library: {error}"))
                .ok()
        });
        if opened.is_some() {
            setup.opened();
        }
        if setup.installation.choosing {
            setup.show();
            // Which button opened it is lost, so confirm before creating anything.
            setup.set_waiting(Some(Waiting::Folder { new: false }));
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
            .map(|location| name(&location.folder))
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
    }

    // Subscribers borrow the committed state synchronously. None captures the
    // setup or dispatches actions: a permission grant can immediately start a
    // picker, but only after the previous transition has finished publishing.
    fn changes() -> SharedSubjectMutRef<'static, Self, Infallible> {
        let changes: SharedSubjectMutRef<'static, Self, Infallible> = Shared::subject_mut_ref();
        changes
            .clone()
            .distinct_until_key_changed(|s| (s.visit, s.waiting))
            .subscribe(|s| s.cursor = ListState::default());
        // A denial still explains why access is needed on a retry. A new
        // folder choice, on the other hand, supersedes any previous error.
        changes
            .clone()
            .distinct_until_key_changed(|s| {
                (s.visit, matches!(s.waiting, Some(Waiting::Folder { .. })))
            })
            .subscribe(|s| s.note = None);
        changes
            .clone()
            .distinct_until_key_changed(|s| {
                (
                    std::mem::discriminant(&s.page),
                    s.waiting.is_some(),
                    s.location.is_some(),
                    s.open,
                    s.found,
                )
            })
            .subscribe(|s| s.rows = s.build_rows());
        changes
    }

    fn publish(&mut self) {
        self.changes.clone().next(self);
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.visit = self.visit.wrapping_add(1);
        self.set_waiting(None);
    }

    fn set_waiting(&mut self, waiting: Option<Waiting>) {
        self.waiting = waiting;
        self.observe_home();
        self.publish();
    }

    // Observe on entry, return from a picker, resume or a storage notice.
    // A resize or a cursor movement must never probe the filesystem.
    fn observe_home(&mut self) -> bool {
        if !self.visible
            || self.waiting.is_some()
            || !matches!(self.page, Page::Start)
            || self.location.is_some()
        {
            return false;
        }
        // An inaccessible folder isn't evidence that it disappeared.
        let Ok(found) = has_roms(&self.installation.home) else {
            return false;
        };
        std::mem::replace(&mut self.found, found) != found
    }

    pub fn refresh_home(&mut self) -> bool {
        if !self.observe_home() {
            return false;
        }
        self.publish();
        true
    }

    pub fn can_go_back(&self) -> bool {
        self.open || self.waiting.is_some() || !matches!(self.page, Page::Start)
    }

    pub fn back(&mut self) -> Outcome {
        if !self.can_go_back() {
            return Outcome::Ignored;
        }
        if self.waiting.is_some() {
            self.set_waiting(None);
        } else if matches!(self.page, Page::Ready) {
            self.go(Page::Start);
            return self.apply(Action::Retry);
        } else if !matches!(self.page, Page::Start) {
            self.go(Page::Start);
        } else if self.open {
            self.visible = false;
            self.go(Page::Start);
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
            return Outcome::Ignored;
        }
        let action = match (&self.page, action) {
            (Page::Access(next, _), Action::Allow) => {
                self.set_waiting(Some(Waiting::Access(*next)));
                return Outcome::Request(Request::StorageAccess);
            }
            (_, action) => action,
        };
        if action == Action::New {
            self.go(Page::New);
            return Outcome::None;
        }
        if !self.installation.storage_access && action != Action::Allow {
            let page = std::mem::take(&mut self.page);
            self.go(Page::Access(action, Box::new(page)));
            return Outcome::None;
        }
        match action {
            Action::Choose { new } => {
                self.set_waiting(Some(Waiting::Folder { new }));
                Outcome::Request(Request::ChooseFolder)
            }
            // The welcome page can outlive the mount or permission that
            // made it visible. Recheck before adopt can create any folders.
            Action::Found => match has_roms(&self.installation.home) {
                Ok(true) => self.adopt(self.installation.home.clone()),
                Ok(false) => {
                    self.found = false;
                    self.publish();
                    self.reject("The Retroflux folder is no longer available.".into())
                }
                Err(error) => self.finish(Err(error)),
            },
            Action::Create => match &self.page {
                Page::Confirm(folder) => self.adopt(folder.clone()),
                _ => Outcome::None,
            },
            Action::Retry => match &self.location {
                Some(location) => {
                    let opened = location.open(&self.installation.cores);
                    self.finish(opened)
                }
                None => Outcome::None,
            },
            Action::Show => match &self.location {
                Some(location) => Outcome::Request(Request::ShowFolder(location.folder.clone())),
                None => Outcome::None,
            },
            Action::New | Action::Allow => Outcome::None,
        }
    }

    /// Prepare and open a folder before recording it. On any failure the
    /// current library and the saved location stay as they were.
    fn adopt(&mut self, folder: PathBuf) -> Outcome {
        let location = Location { folder };
        let result = (|| {
            let new = location.create()?;
            let opened = location.open(&self.installation.cores)?;
            location.save(&self.installation.data)?;
            Ok((new, opened))
        })();
        match result {
            Ok((new, opened)) => {
                self.location = Some(location);
                if !new {
                    return self.finish(Ok(opened));
                }
                // Opening again after this page finds games added meanwhile.
                self.open = false;
                self.go(Page::Ready);
                Outcome::None
            }
            Err(error) => self.finish(Err(error)),
        }
    }

    fn finish(&mut self, result: AppResult<Opened>) -> Outcome {
        match result {
            Ok(opened) => {
                self.opened();
                Outcome::Open(Box::new(opened))
            }
            Err(error) => {
                retroflux_core::log!("Could not open the library: {error}");
                self.note = Some(error.to_string());
                Outcome::None
            }
        }
    }

    /// The system can grant or revoke access at any time, not only on request.
    pub fn access(&mut self, granted: bool) -> Outcome {
        self.installation.storage_access = granted;
        let Some(Waiting::Access(next)) = self.waiting else {
            return if self.refresh_home() {
                Outcome::None
            } else {
                Outcome::Ignored
            };
        };
        if granted {
            let page = match std::mem::take(&mut self.page) {
                Page::Access(_, page) => *page,
                page => page,
            };
            self.go(page);
            return self.apply(next);
        }
        self.set_waiting(None);
        self.note = Some("Access is still off, so Retroflux can't use your folders yet.".into());
        Outcome::None
    }

    /// A late answer to a request that the player gave up on is ignored.
    pub fn folder(&mut self, picked: Result<Option<PathBuf>, String>) -> Outcome {
        let Some(Waiting::Folder { new }) = self.waiting else {
            return Outcome::Ignored;
        };
        self.set_waiting(None);
        let folder = match picked {
            Ok(Some(folder)) => folder,
            Ok(None) => return Outcome::None,
            Err(error) => return self.reject(error),
        };
        match inspect(&folder, self.installation.home.parent()) {
            Ok(Picked::Library(folder)) => return self.adopt(folder),
            Ok(Picked::Fill(folder)) if new => return self.adopt(folder),
            Ok(Picked::Fill(folder) | Picked::Inside(folder)) => self.go(Page::Confirm(folder)),
            Ok(Picked::Games) => {
                return self.reject(format!(
                    "“{}” is for games only. Make or choose a separate Retroflux folder, then copy your games into it.",
                    name(&folder)
                ));
            }
            Err(error) => return self.reject(error.to_string()),
        }
        Outcome::None
    }

    /// Explain why a folder can't be used. The one offered for confirmation
    /// before it would seem to be the one that the note is about.
    fn reject(&mut self, note: String) -> Outcome {
        if matches!(self.page, Page::Confirm(_)) {
            self.go(Page::New);
        }
        self.note = Some(note);
        Outcome::None
    }

    fn text(&self) -> (&'static str, String) {
        let describe = self.installation.describe;
        let home = describe(&self.installation.home);
        match (self.waiting, &self.page) {
            (Some(Waiting::Folder { new: true }), _) => (
                "Choose a folder",
                "Make a folder called Retroflux in the window that opened, then choose it.".into(),
            ),
            (Some(Waiting::Folder { new: false }), _) => (
                "Choose your Retroflux folder",
                "Choose your Retroflux folder in the window that opened.".into(),
            ),
            (Some(Waiting::Access(_)), _) => (
                "Allow file access",
                "Turn on file access for Retroflux, then come back here.".into(),
            ),
            (None, Page::Access(..)) => (
                "Allow file access",
                "Retroflux needs this to play games and keep saves in your Retroflux folder. Turn it on in the next screen, then come back.".into(),
            ),
            (None, Page::New) => (
                "New Retroflux folder",
                "Pick where to keep your games, such as an SD card or a drive with plenty of space. Make a folder called Retroflux there, then choose it.".into(),
            ),
            (None, Page::Confirm(folder)) => (
                "Set up Retroflux here?",
                format!("We'll set up {} for your games, saves and BIOS files.", describe(folder)),
            ),
            (None, Page::Ready) => {
                let folder = self.location.as_ref().map(|l| describe(&l.folder));
                (
                    "Add your games",
                    format!(
                        "Copy your games into {}/ROMs, in the folder for their system. BIOS files go in the BIOS folder beside it.",
                        folder.unwrap_or_default()
                    ),
                )
            }
            (None, Page::Start) => match &self.location {
                Some(location) if self.open => (
                    "Retroflux folder",
                    format!("Your games, saves and BIOS files are in {}.", describe(&location.folder)),
                ),
                Some(location) => (
                    "Can't open your folder",
                    format!(
                        "{} isn't available. If it's on a card or drive, connect it and try again.",
                        describe(&location.folder)
                    ),
                ),
                None if self.found => (
                    "Welcome back",
                    format!("We found your Retroflux folder at {home}."),
                ),
                None => (
                    "Welcome to Retroflux",
                    "Your games, saves and BIOS files live together in one Retroflux folder. You choose where it goes.".into(),
                ),
            },
        }
    }

    fn build_rows(&self) -> Vec<(&'static str, Icon, Message)> {
        use Action::*;
        let row = |label, icon, action| (label, icon, Message::Setup(action));
        if self.waiting.is_some() {
            return vec![("Cancel", Icon::Back, Message::Back)];
        }
        let show = self
            .installation
            .shows_folders
            .then(|| row("Show Folder", Icon::Folder, Show));
        match &self.page {
            Page::Access(..) => vec![
                row("Continue", Icon::Check, Allow),
                ("Not Now", Icon::Back, Message::Back),
            ],
            Page::New => vec![row("Choose a Location", Icon::Folder, Choose { new: true })],
            Page::Confirm(_) => vec![
                row("Set Up Here", Icon::Check, Create),
                row("Choose Another Folder", Icon::Folder, Choose { new: true }),
            ],
            Page::Ready => show
                .into_iter()
                .chain([row("Done", Icon::Check, Retry)])
                .collect(),
            Page::Start => {
                let mut rows = Vec::new();
                if self.location.is_some() {
                    rows.extend(if self.open {
                        show
                    } else {
                        Some(row("Try Again", Icon::Reset, Retry))
                    });
                    rows.push(row(
                        "Use Another Retroflux Folder",
                        Icon::Layers,
                        Choose { new: false },
                    ));
                    rows.push(row("Set Up a New Folder", Icon::Plus, New));
                } else if self.found {
                    rows.push(row("Use This Folder", Icon::Check, Found));
                    rows.push(row(
                        "Choose a Different One",
                        Icon::Folder,
                        Choose { new: false },
                    ));
                    rows.push(row("Set Up a New Folder", Icon::Plus, New));
                } else {
                    rows.push(row("Set Up a New Folder", Icon::Plus, New));
                    rows.push(row(
                        "I Already Have One",
                        Icon::Folder,
                        Choose { new: false },
                    ));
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
            title,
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
        let rows = &self.rows;
        screen.list(&mut self.cursor, rows.len(), |i| {
            let (label, icon, message) = rows[i];
            Row::new(label, message).icon(icon)
        });
        screen.finish()
    }
}

#[cfg(test)]
mod tests;
