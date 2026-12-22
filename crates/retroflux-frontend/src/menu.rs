mod appearance;
mod browser_view;
mod organize;
mod theme;
pub use retroflux_theme::Settings as ThemeSettings;
use retroflux_ui::{Frame, Ui, Viewport};

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::Library;
pub use crate::power::Battery;
use browser_view::BrowserView;
use retroflux_browser::Browser;
use retroflux_ui::clean::{
    Header, Hint, Icon, Row as CleanRow, Screen, Style, Trailing, Transition,
};
use retroflux_ui::{ListState, Navigation};

// Desktop browses all registered system extensions, plus these formats for
// custom folders. This is not a claim that a core supports a given file.
pub const EXTENSIONS: &[&str] = &[
    "*", "gb", "gbc", "gba", "nes", "fds", "sfc", "smc", "n64", "v64", "z64", "md", "gen", "sms",
    "gg", "pce", "ws", "wsc", "ngp", "ngc", "neo", "cue", "gdi", "chd", "iso", "pbp", "m3u", "zip",
    "pulse",
];

const SYSTEMS: [(&str, &str); 10] = [
    ("gb", "Game Boy"),
    ("gba", "Game Boy Advance"),
    ("gbc", "Game Boy Color"),
    ("genesis", "Genesis"),
    ("neogeo", "Neo Geo"),
    ("nes", "Nintendo"),
    ("psx", "PlayStation"),
    ("snes", "Super Nintendo"),
    ("tg16", "TurboGrafx-16"),
    ("wonderswan", "WonderSwan"),
];

fn demo_name(index: usize) -> String {
    match index {
        0 => "Moon Garden".into(),
        1 => "L'été à Kyoto · 京都の夏".into(),
        2 => "The Clockwork Observatory and the Very Long Journey Home".into(),
        3 => "قطار الليل".into(),
        _ => format!("Cartridge {:05}", index + 1),
    }
}

fn status(battery: Option<Battery>, clock: &str) -> Header<'_> {
    Header {
        status: clock,
        battery: battery.map(|b| b.percent.min(100)),
        charging: battery.is_some_and(|b| b.charging),
        ..Header::default()
    }
}

fn checked(current: bool) -> Trailing<'static> {
    if current {
        Trailing::Check
    } else {
        Trailing::None
    }
}

fn size_row(index: usize, percent: u16) -> CleanRow<'static, Message> {
    let value = 75 + index as u16 * 5;
    CleanRow::new(format!("{value}%"), Message::Zoom(value)).trailing(checked(value == percent))
}

fn controls(label: &str) -> [Hint<'_, Message>; 2] {
    [
        Hint::new("B", "Back", Message::Back),
        Hint::new("A", label, Message::Confirm),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AppSetting {
    GameTransition,
    AccentColor,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Message {
    Browse(usize),
    SystemTab(usize),
    Retry,
    Open(usize),
    Favorite(usize, usize),
    ToggleFavorite,
    Actions,
    Organize,
    Arrange(usize),
    Details,
    StartFresh,
    Settings,
    AppOption(AppSetting),
    AppValue(usize),
    Step(usize, bool),
    Themes,
    SelectTheme(usize),
    ThemeOption(usize),
    ThemeValue(usize),
    Sizes,
    Zoom(u16),
    Back,
    Confirm,
    Fresh,
}

#[derive(Clone, Copy)]
pub enum Movement {
    List(Navigation),
    Left,
    Right,
    PreviousGroup,
    NextGroup,
}

impl Movement {
    fn apply(self, state: &mut ListState, repeat: bool) -> bool {
        // The demo and size picker have no alphabetic index. Keep shoulder paging.
        let direction = match self {
            Self::List(direction) => direction,
            Self::Left | Self::PreviousGroup => Navigation::PageUp,
            Self::Right | Self::NextGroup => Navigation::PageDown,
        };
        if repeat {
            state.navigate(direction)
        } else {
            state.navigate_wrapping(direction)
        }
    }
}

#[derive(Default)]
pub struct Menu {
    browser: Option<Browser>,
    browser_view: BrowserView,
    theme: Option<theme::Runtime>,
    themes: appearance::Themes,
    storage: Option<appearance::Storage>,
    picker: Option<appearance::Picker>,
    preferences: appearance::Preferences,
    play: bool,
    error: Option<String>,
    systems: ListState,
    games: ListState,
    system: Option<usize>,
    favorites: HashSet<(usize, usize)>,
    actions: Option<ListState>,
    organizer: Option<organize::Organizer>,
    sizes: Option<(ListState, u16)>,
    zoom: Option<u16>,
    power: super::power::Monitor,
}

impl Menu {
    pub(crate) fn transition(&self) -> Transition {
        self.preferences.transition()
    }

    pub(crate) fn accent(&self) -> retroflux_ui::Color {
        self.preferences.accent()
    }

    pub fn new(library: Option<Library>, play: bool) -> Self {
        match library {
            Some(library) => Self::with_storage(library, ".".into(), play, EXTENSIONS),
            None => Self {
                play,
                ..Self::default()
            },
        }
    }

    /// Store navigation history and UI size in `storage/.retroflux`.
    /// Pass an existing directory outside the ROM library.
    pub fn with_storage(
        library: Library,
        storage: PathBuf,
        play: bool,
        extensions: &[&str],
    ) -> Self {
        Self {
            storage: Some(appearance::Storage::new(&library, &storage)),
            browser: Some(Browser::new(
                library.root,
                storage,
                extensions,
                library.options,
            )),
            play,
            ..Self::default()
        }
    }

    /// Read the host battery off the UI thread while browsing the library.
    pub fn set_battery_reader(&mut self, read: fn() -> Option<Battery>) {
        self.power.reader = Some(read);
    }

    /// Opt into a trusted, immutable ES-DE directory. On manifest failure
    /// leave the previous theme (or the stock menu) intact.
    pub fn set_theme(&mut self, path: &Path, settings: ThemeSettings) -> crate::AppResult<()> {
        self.theme = Some(theme::Runtime::new(
            &path.canonicalize()?,
            settings,
            self.storage.as_ref(),
        )?);
        self.picker = None;
        Ok(())
    }

    /// Discover trusted theme installations. Explicit launch options don't
    /// change the library's preference; only a selection in Appearance does.
    pub fn load_themes(
        &mut self,
        default: &Path,
        collection: &Path,
        explicit: Option<&Path>,
        settings: Option<ThemeSettings>,
    ) -> crate::AppResult<()> {
        self.themes = appearance::Themes::discover(default, collection, self.storage.as_ref());
        let automatic = self.themes.saved().unwrap_or_else(|| {
            default
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir())
                .then_some(default)
        });
        let path = explicit.or(automatic).map(Path::to_owned);
        if explicit.is_some() || settings.is_some() {
            let path = path.ok_or("Theme options require an active theme or --theme")?;
            return self.set_theme(&path, settings.unwrap_or_default());
        }
        if let Some(path) = path
            && let Err(error) = self.set_theme(&path, ThemeSettings::default())
        {
            eprintln!("Could not load theme: {error}");
        }
        Ok(())
    }

    /// Optional installations must not prevent the app from opening.
    pub fn load_optional_theme(&mut self, path: &Path) {
        if let Err(error) = self.load_themes(path, &path.with_file_name("Themes"), None, None) {
            eprintln!("Could not load themes: {error}");
        }
    }

    fn switch_theme(&mut self, index: usize) -> crate::AppResult<()> {
        match self
            .themes
            .choice(index)
            .ok_or("Theme no longer available")?
            .map(Path::to_owned)
        {
            Some(path) => self.set_theme(&path, ThemeSettings::default())?,
            None => {
                self.theme = None;
                self.picker = None;
            }
        }
        self.themes.remember(index);
        Ok(())
    }

    pub fn can_go_back(&self) -> bool {
        self.error.is_some()
            || self.system.is_some()
            || self.actions.is_some()
            || self.picker.is_some()
            || self.sizes.is_some()
            || self.browser.as_ref().is_some_and(Browser::can_go_back)
    }

    pub fn playable(&self) -> bool {
        self.play
            && self.picker.is_none()
            && self.sizes.is_none()
            && self.error.is_none()
            && self.actions.is_none()
            && self.game_selected()
    }

    fn game_selected(&self) -> bool {
        self.browser
            .as_ref()
            .is_some_and(|b| b.game_selected() && b.details().is_none())
    }

    pub(super) fn set_active(&mut self, active: bool) -> bool {
        let Some(theme) = &mut self.theme else {
            return false;
        };
        if theme.suspended != active {
            return false;
        }
        theme.suspended = !active;
        if !active {
            theme.stop();
        }
        true
    }

    pub fn loading(&self) -> bool {
        self.theme.as_ref().is_some_and(theme::Runtime::pending)
            || self
                .browser
                .as_ref()
                .is_some_and(|browser| browser.loading() || browser.polling_history())
    }

    pub fn update(&mut self) -> bool {
        self.poll_updates().0
    }

    // Visual-only updates (including every preview frame) must not cancel
    // a tap. Structural browser changes can reuse indices for different rows.
    pub(super) fn poll_updates(&mut self) -> (bool, bool) {
        let animation = self.theme.as_mut().is_some_and(theme::Runtime::update);
        let battery = self.browser.is_some() && self.power.update(std::time::Instant::now());
        let listing = self.browser.as_mut().is_some_and(Browser::update);
        (animation || battery || listing, listing)
    }

    pub fn deadline(&self) -> Option<std::time::Instant> {
        self.power
            .deadline()
            .into_iter()
            .chain(self.theme.as_ref().and_then(theme::Runtime::deadline))
            .min()
    }

    fn starting(&self) -> bool {
        self.picker.is_none()
            && self.sizes.is_none()
            && self.browser.as_ref().is_some_and(Browser::starting)
    }

    pub fn layout_percent(&self) -> u16 {
        if self.starting() { 100 } else { self.percent() }
    }

    pub fn percent(&self) -> u16 {
        // Keep an already open picker stable if discovery returns a saved size.
        self.sizes
            .as_ref()
            .map(|(_, percent)| *percent)
            .or(self.zoom)
            .or_else(|| self.browser.as_ref().and_then(Browser::zoom))
            .unwrap_or(100)
    }

    pub fn played(&mut self) {
        if let Some(browser) = &mut self.browser {
            browser.played();
        }
    }

    pub(crate) fn finished_playing(&mut self, duration: std::time::Duration) {
        if let Some(browser) = &mut self.browser {
            browser.finished_playing(duration);
        }
    }

    pub fn navigate(&mut self, movement: Movement, repeat: bool) -> bool {
        let moved = self.move_cursor(movement, repeat);
        if moved && let Some(theme) = &mut self.theme {
            let root = self.picker.is_none()
                && self.sizes.is_none()
                && self
                    .browser
                    .as_ref()
                    .map_or(self.system.is_none(), |b| b.depth() == 0);
            theme.sound(if root { "systembrowse" } else { "scroll" });
        }
        moved
    }

    fn move_cursor(&mut self, movement: Movement, repeat: bool) -> bool {
        if self.error.is_some() {
            return false;
        }
        if let Some(organizer) = &mut self.organizer {
            return movement.apply(&mut organizer.cursor, repeat);
        }
        if let Some(actions) = &mut self.actions {
            return movement.apply(actions, repeat);
        }
        if self.sizes.is_none()
            && let Some(picker) = &mut self.picker
        {
            if picker.at_root() && matches!(movement, Movement::Left | Movement::Right) {
                let right = matches!(movement, Movement::Right);
                if picker.size_selected(&self.themes) {
                    let size = self.percent();
                    let next = size
                        .saturating_add_signed(if right { 5 } else { -5 })
                        .clamp(75, 125);
                    if size == next {
                        return false;
                    }
                    self.dispatch(Message::Zoom(next));
                    return true;
                }
                let options = self.theme.as_ref().map(|theme| &theme.options);
                if picker.step_app(&self.themes, options, &mut self.preferences, right) {
                    return true;
                }
                if let Some(theme) = &mut self.theme
                    && let Some((index, value)) = picker.step(&theme.options, &self.themes, right)
                {
                    if let Err(error) = theme.choose(index, value) {
                        eprintln!("Could not apply theme setting: {error}");
                    }
                    return true;
                }
                return false;
            }
            return movement.apply(picker.cursor(), repeat);
        }
        if self.sizes.is_none()
            && let Some(theme) = &mut self.theme
        {
            let cursor = if let Some(browser) = &self.browser {
                self.browser_view.cursor(browser)
            } else if self.system.is_some() {
                &mut self.games
            } else {
                &mut self.systems
            };
            if let Some(moved) = theme.navigate(cursor, movement, repeat) {
                if moved && let Some(browser) = &mut self.browser {
                    return browser.select(cursor.selected().unwrap());
                }
                return moved;
            }
        }
        let state = match (&mut self.sizes, &mut self.browser, self.system) {
            (Some((sizes, _)), _, _) => sizes,
            (_, Some(browser), _) => {
                return self.browser_view.navigate_listing(
                    browser,
                    movement,
                    repeat,
                    self.theme.is_none(),
                );
            }
            (_, _, Some(_)) => &mut self.games,
            _ => &mut self.systems,
        };
        movement.apply(state, repeat)
    }

    pub fn failed(&mut self, message: String) {
        eprintln!("Launch failed: {message}");
        self.error = Some(message);
    }

    /// Resolve `Confirm` and `Fresh` to the focused row action in the host before calling this.
    pub fn apply(&mut self, message: Message) -> Option<retroflux_library::Game> {
        let launch = self.dispatch(message);
        if let Some(theme) = &mut self.theme {
            if launch.is_some() {
                theme.stop();
            } else {
                if self.picker.is_some() {
                    theme.hide();
                }
                theme.sound(match message {
                    Message::Favorite(..) | Message::ToggleFavorite => "favorite",
                    Message::Back => "back",
                    _ => "select",
                });
            }
        }
        launch
    }

    fn dispatch(&mut self, message: Message) -> Option<retroflux_library::Game> {
        if self.error.is_some() {
            if message == Message::Back {
                self.error = None;
            }
            return None;
        }
        if let Some(actions) = &mut self.actions {
            if let Some(organizer) = &mut self.organizer {
                match message {
                    Message::Arrange(index) => {
                        if let Some(mode) = organizer.choose(index) {
                            self.browser.as_mut()?.arrange(mode);
                            self.actions = None;
                            self.organizer = None;
                        }
                    }
                    Message::Back => {
                        if !organizer.back() {
                            self.organizer = None;
                        }
                    }
                    Message::Actions => {
                        self.organizer = None;
                        self.actions = None;
                    }
                    _ => (),
                }
                return None;
            }
            match message {
                Message::Organize => {
                    // A tap can enter the organizer without first moving the highlight.
                    let rows = browser_view::action_rows(self.browser.as_ref()?, self.play);
                    actions.select(rows.iter().position(|row| row.2 == Message::Organize)?);
                    self.organizer = Some(organize::Organizer::default());
                    return None;
                }
                Message::Actions | Message::Back => {
                    self.actions = None;
                    return None;
                }
                Message::Details
                | Message::ToggleFavorite
                | Message::StartFresh
                | Message::Settings
                | Message::Sizes
                | Message::Zoom(_) => self.actions = None,
                _ => return None,
            }
        }
        if let Some(picker) = &mut self.picker {
            match message {
                Message::Back | Message::Zoom(_) => (),
                _ if self.sizes.is_some() => return None,
                Message::Step(index, right) if picker.at_root() => {
                    picker.cursor().select(index);
                    self.move_cursor(
                        if right {
                            Movement::Right
                        } else {
                            Movement::Left
                        },
                        false,
                    );
                    return None;
                }
                Message::AppValue(index) => {
                    picker.apply_app(&mut self.preferences, index);
                    return None;
                }
                Message::AppOption(setting) if picker.at_root() => {
                    picker.open_app(
                        setting,
                        &self.themes,
                        self.theme.as_ref().map(|theme| &theme.options),
                        &self.preferences,
                    );
                    return None;
                }
                Message::SelectTheme(index) if picker.choosing_theme() => {
                    if let Err(err) = self.switch_theme(index) {
                        self.error = Some(err.to_string());
                    }
                    return None;
                }
                Message::Themes if picker.at_root() && self.themes.available() => {
                    picker
                        .open_themes(self.themes.current(self.theme.as_ref().map(|t| &t.options)));
                    return None;
                }
                Message::Sizes if picker.at_root() => picker.focus_size(&self.themes),
                Message::ThemeOption(index) if picker.at_root() => {
                    let theme = self.theme.as_mut()?;
                    if let Some(value) = picker.open(index, &theme.options, self.themes.available())
                        && let Err(error) = theme.choose(index, value)
                    {
                        eprintln!("Could not apply theme setting: {error}");
                    }
                    return None;
                }
                Message::ThemeValue(index) => {
                    match self.theme.as_mut()?.choose(picker.option()?, index) {
                        Ok(()) => {
                            picker.back();
                        }
                        Err(error) => eprintln!("Could not apply theme setting: {error}"),
                    }
                    return None;
                }
                _ => return None,
            }
        }
        match message {
            Message::Settings => {
                if self.sizes.is_none() {
                    self.picker = Some(appearance::Picker::default());
                }
            }
            Message::AppOption(_)
            | Message::AppValue(_)
            | Message::Step(..)
            | Message::Themes
            | Message::SelectTheme(_)
            | Message::ThemeOption(_)
            | Message::ThemeValue(_)
            | Message::Organize
            | Message::Arrange(_) => (),
            Message::Actions => {
                if self.sizes.is_none() && self.game_selected() {
                    self.actions = Some(ListState::default());
                }
            }
            Message::Details | Message::StartFresh => {
                if self.sizes.is_none() && self.game_selected() {
                    let browser = self.browser.as_mut()?;
                    return browser
                        .open(browser.index(), self.play && message == Message::StartFresh);
                }
            }
            Message::Browse(index) => {
                let browser = self.browser.as_mut()?;
                self.browser_view.remember_systems(browser);
                return browser.open(index, self.play);
            }
            Message::SystemTab(index) => {
                if self.sizes.is_none() && self.theme.is_none() {
                    self.browser_view
                        .switch_system(self.browser.as_mut()?, index);
                }
            }
            Message::Retry => self.browser.as_mut().unwrap().reload(),
            Message::Open(system) => {
                self.systems.select(system);
                self.system = Some(system);
                self.games = ListState::default();
            }
            Message::Favorite(system, index) => {
                self.games.select(index);
                if !self.favorites.insert((system, index)) {
                    self.favorites.remove(&(system, index));
                }
            }
            Message::ToggleFavorite => {
                if self.sizes.is_none() {
                    self.browser.as_mut()?.toggle_favorite();
                }
            }
            Message::Sizes => {
                let percent = self.percent();
                self.sizes = Some((ListState::new(usize::from((percent - 75) / 5)), percent));
            }
            Message::Zoom(percent) => {
                let percent = percent.clamp(75, 125) / 5 * 5;
                self.zoom = Some(percent);
                if let Some(browser) = &mut self.browser {
                    browser.set_zoom(percent);
                }
                self.sizes = None;
            }
            Message::Back => {
                if self.sizes.take().is_some() {
                    return None;
                }
                if let Some(picker) = &mut self.picker {
                    if !picker.back() {
                        self.picker = None;
                    }
                    return None;
                }
                if let Some(browser) = &mut self.browser {
                    browser.back();
                } else {
                    self.system = None;
                }
            }
            Message::Confirm | Message::Fresh => {
                unreachable!("the host resolves confirm to a row action")
            }
        }
        None
    }

    /// Lay out a browser frame, including the optional absolute theme layer.
    pub fn layout(&mut self, ui: &mut Ui, viewport: Viewport) -> Frame<Message> {
        if self.picker.is_none()
            && let Some(mut theme) = self.theme.take()
        {
            let themed = theme.layout(self, ui, viewport);
            self.theme = Some(theme);
            if let Some(frame) = themed {
                return frame;
            }
        }
        self.stock_layout(ui, viewport, true)
    }

    fn stock_layout(&mut self, ui: &mut Ui, viewport: Viewport, hints: bool) -> Frame<Message> {
        let style = if self.sizes.is_some() || self.picker.is_some() {
            Style::Settings
        } else {
            Style::Library
        };
        let mut screen = Screen::with_accent(ui, viewport, style, self.accent());
        let percent = self.percent();
        let clock = chrono::Local::now().format("%H:%M").to_string();
        let header = status(self.power.battery, &clock);
        if self.starting() {
            screen.message("Loading library…");
        } else if let Some(message) = &self.error {
            let title = if self.picker.is_some() {
                "Could not load theme"
            } else {
                "Could not play game"
            };
            screen.header(Header {
                title,
                context: "Retroflux",
                icon: Icon::Info,
                ..header
            });
            screen.footer(message, [Hint::new("B", "Back", Message::Back)]);
            screen.list(&mut ListState::default(), 1, |_| {
                CleanRow::new("Back", Message::Back).icon(Icon::Back)
            });
        } else if let Some(organizer) = &mut self.organizer {
            let browser = self.browser.as_ref().expect("organizer requires a library");
            organizer.draw(&mut screen, browser.arrangement(), header);
        } else if let Some(actions) = &mut self.actions {
            let browser = self
                .browser
                .as_ref()
                .expect("game actions require a library");
            browser_view::actions(&mut screen, actions, browser, self.play, header);
        } else if let Some(picker) = &mut self.picker {
            picker.draw(
                &mut screen,
                &self.themes,
                self.theme.as_ref().map(|t| &t.options),
                percent,
                &self.preferences,
                header,
            );
            if let Some((sizes, _)) = &mut self.sizes {
                screen.picker(
                    "UI Size",
                    sizes,
                    11,
                    |i| size_row(i, percent),
                    controls("Apply"),
                );
            }
        } else if let Some((sizes, _)) = &mut self.sizes {
            screen.header(Header {
                title: "UI Size",
                context: "App Settings",
                icon: Icon::Display,
                ..header
            });
            if hints {
                screen.footer("Adjust the size of menus and text.", controls("Apply"));
            } else {
                // Keep space for the ES-DE help system painted over this screen.
                screen.footer("", []);
            }
            screen.list(sizes, 11, |i| size_row(i, percent));
        } else if let Some(browser) = &mut self.browser {
            self.browser_view.draw(
                &mut screen,
                browser,
                viewport,
                self.play,
                header,
                self.theme.is_none(),
            );
        } else {
            screen.header(Header {
                title: "Library",
                context: "Retroflux",
                icon: Icon::Layers,
                ..header
            });
            let settings = Hint::new("+", "Settings", Message::Settings);
            if let Some(system) = self.system {
                screen.footer(
                    SYSTEMS[system].1,
                    [
                        settings,
                        Hint::new("B", "Back", Message::Back),
                        Hint::new("A", "Favorite", Message::Confirm),
                    ],
                );
                screen.list(&mut self.games, 10_000, |index| {
                    CleanRow::new(demo_name(index), Message::Favorite(system, index))
                        .icon(Icon::Cartridge)
                        .trailing(checked(self.favorites.contains(&(system, index))))
                });
            } else {
                screen.footer(
                    "Choose a system.",
                    [settings, Hint::new("A", "Open", Message::Confirm)],
                );
                screen.list(&mut self.systems, SYSTEMS.len(), |index| {
                    CleanRow::new(SYSTEMS[index].1, Message::Open(index))
                        .icon(Icon::Controller)
                        .trailing(Trailing::Chevron)
                });
            }
        }
        screen.finish()
    }
}

#[test]
fn demo_shoulders_page_and_size_navigation_leaves_the_game_cursor_alone() {
    use Movement::{List, NextGroup, PreviousGroup};
    use retroflux_ui::Viewport;

    let mut menu = Menu::default();
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    menu.apply(Message::Open(0));
    menu.layout(&mut ui, viewport);
    let page = menu.games.visible().len();
    assert!(menu.navigate(NextGroup, false));
    assert_eq!(menu.games.selected(), Some(page));
    assert!(menu.navigate(PreviousGroup, false));
    assert!(!menu.navigate(List(Navigation::Up), true));
    assert!(menu.navigate(List(Navigation::Up), false));
    let visible = menu.games.visible();
    menu.apply(Message::Sizes);
    menu.layout(&mut ui, viewport);
    assert!(menu.navigate(List(Navigation::First), false));
    menu.apply(Message::Back);
    menu.layout(&mut ui, viewport);
    assert_eq!(menu.games.selected(), Some(9999));
    assert_eq!(menu.games.visible(), visible);
}

#[cfg(test)]
mod tests;
