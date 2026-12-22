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
use crate::ui::{HINT_HEIGHT, PAPER, hint, hint_group, item, menu_list, title};
use browser_view::BrowserView;
use retroflux_browser::Browser;
use retroflux_ui::{Color, Element, ListState, Navigation, column, paragraph, row, spacer, text};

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

type View<'a> = Element<'a, Message>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Message {
    Browse(usize),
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
        if let Some(actions) = &mut self.actions {
            return movement.apply(actions, repeat);
        }
        if self.sizes.is_none()
            && let Some(picker) = &mut self.picker
        {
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
            (_, Some(browser), _) => return self.browser_view.navigate(browser, movement, repeat),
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
                        if let Some(mode) = organizer.choose(index, actions) {
                            self.browser.as_mut()?.arrange(mode);
                            self.actions = None;
                            self.organizer = None;
                        }
                    }
                    Message::Back | Message::Actions => {
                        self.organizer = None;
                        self.actions = None;
                    }
                    _ => (),
                }
                return None;
            }
            match message {
                Message::Organize => {
                    *actions = ListState::default();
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
                Message::SelectTheme(index) if picker.choosing_theme() => {
                    if let Err(err) = self.switch_theme(index) {
                        self.error = Some(err.to_string());
                    }
                    return None;
                }
                _ if picker.choosing_theme() => return None,
                Message::Themes if picker.option().is_none() && self.themes.available() => {
                    picker
                        .open_themes(self.themes.current(self.theme.as_ref().map(|t| &t.options)));
                    return None;
                }
                Message::Sizes if picker.option().is_none() => (),
                Message::ThemeOption(index) if picker.option().is_none() => {
                    picker.open(
                        index,
                        &self.theme.as_ref()?.options,
                        self.themes.available(),
                    );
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
            Message::Settings if self.theme.is_some() || self.themes.available() => {
                if self.sizes.is_none() {
                    self.picker = Some(appearance::Picker::default());
                }
            }
            Message::Themes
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
            Message::Browse(index) => return self.browser.as_mut()?.open(index, self.play),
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
            Message::Settings | Message::Sizes => {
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
        ui.layout(viewport, self.view(viewport.logical_size().0))
    }

    pub fn view(&mut self, width: f32) -> View<'_> {
        self.stock_view(width, true)
    }

    fn stock_view(&mut self, width: f32, hints: bool) -> View<'_> {
        if self.starting() {
            return column([
                spacer(),
                text("Loading library…", 26.0).center_text(),
                spacer(),
            ])
            .color(PAPER)
            .bold()
            .background(Color::BLACK);
        }
        let game = self.picker.is_none()
            && self.sizes.is_none()
            && self.actions.is_none()
            && self.game_selected();
        let compact = width < 510.0;
        let button = |key, label: &str| hint(key, label, compact);
        if let Some(message) = &self.error {
            return column([
                title(if self.picker.is_some() {
                    "Could not load theme"
                } else {
                    "Could not play game"
                }),
                spacer(),
                paragraph(message.as_str(), 22.0, 4)
                    .center_text()
                    .padding_x(16.0),
                spacer(),
                row([
                    spacer(),
                    hint_group([button("B", "Back").on_click(Message::Back).focused(true)]),
                ])
                .height(HINT_HEIGHT),
            ])
            .padding(20.0)
            .color(PAPER)
            .bold()
            .background(Color::BLACK);
        }
        let percent = self.percent();
        let show_back = self.can_go_back();
        let mut body = Vec::new();
        let action;
        if let Some(organizer) = &self.organizer {
            let actions = self.actions.as_mut().expect("organizer is a game action");
            let browser = self.browser.as_ref().expect("organizer requires a library");
            organizer.view(actions, browser.arrangement(), &mut body);
            action = Some("Select");
        } else if let Some(actions) = &mut self.actions {
            let label = if self.browser.as_ref().is_some_and(Browser::linked_selected) {
                "Open folder"
            } else {
                "Details"
            };
            let mut rows = vec![(label, Message::Details)];
            if let Some(starred) = self.browser.as_ref().and_then(Browser::favorite_selected) {
                rows.push((
                    if starred { "Unfavorite" } else { "Favorite" },
                    Message::ToggleFavorite,
                ));
            }
            if self.play {
                rows.push(("Start Fresh", Message::StartFresh));
            }
            rows.push(("Sort & filter", Message::Organize));
            rows.push(if self.theme.is_some() || self.themes.available() {
                ("Settings", Message::Settings)
            } else {
                ("UI Size", Message::Sizes)
            });
            body.push(title("Game Actions"));
            body.push(menu_list(actions, rows.len(), 48.0, move |i, selected| {
                let (label, action) = rows[i];
                item(label, selected, "").on_click(action)
            }));
            action = Some("Select");
        } else if let Some((sizes, _)) = &mut self.sizes {
            body.push(title("UI Size"));
            body.push(menu_list(sizes, 11, 42.0, move |i, selected| {
                let value = 75 + i as u16 * 5;
                let status = if value == percent {
                    "Current"
                } else if value == 100 {
                    "Default"
                } else {
                    ""
                };
                item(format!("{value}%"), selected, status).on_click(Message::Zoom(value))
            }));
            action = Some("Apply");
        } else if let Some(picker) = &mut self.picker {
            action = Some(picker.view(
                &self.themes,
                self.theme.as_ref().map(|t| &t.options),
                percent,
                &mut body,
            ));
        } else if let Some(browser) = &mut self.browser {
            let play = self.play && game;
            let (view, label) = self.browser_view.view(browser, width, self.power.battery);
            body.push(view);
            action = if play { Some("Play") } else { label };
        } else if let Some(system) = self.system {
            let favorites = &self.favorites;
            body.push(title(SYSTEMS[system].1));
            body.push(menu_list(
                &mut self.games,
                10_000,
                48.0,
                move |index, selected| {
                    let name = demo_name(index);
                    let status = if favorites.contains(&(system, index)) {
                        "Saved"
                    } else {
                        ""
                    };
                    item(name, selected, status).on_click(Message::Favorite(system, index))
                },
            ));
            action = Some("Favorite");
        } else {
            body.push(menu_list(
                &mut self.systems,
                SYSTEMS.len(),
                48.0,
                |index, selected| {
                    item(SYSTEMS[index].1, selected, "").on_click(Message::Open(index))
                },
            ));
            action = Some("Open");
        }
        let secondary = game.then(|| button("Y", "Actions").on_click(Message::Actions));
        let mut primary = Vec::new();
        if show_back {
            primary.push(button("B", "Back").on_click(Message::Back));
        }
        if let Some(action) = action {
            primary.push(button("A", action).on_click(Message::Confirm));
        }
        body.push(if hints {
            row([hint_group(secondary), spacer(), hint_group(primary)])
                .gap(4.0)
                .height(HINT_HEIGHT)
        } else {
            row([]).height(HINT_HEIGHT)
        });
        column(body)
            .padding(20.0)
            .color(PAPER)
            .bold()
            .background(Color::BLACK)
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
    ui.layout(viewport, menu.view(viewport.logical_size().0));
    let page = menu.games.visible().len();
    assert!(menu.navigate(NextGroup, false));
    assert_eq!(menu.games.selected(), Some(page));
    assert!(menu.navigate(PreviousGroup, false));
    assert!(!menu.navigate(List(Navigation::Up), true));
    assert!(menu.navigate(List(Navigation::Up), false));
    let visible = menu.games.visible();
    menu.apply(Message::Sizes);
    ui.layout(viewport, menu.view(viewport.logical_size().0));
    assert!(menu.navigate(List(Navigation::First), false));
    menu.apply(Message::Back);
    ui.layout(viewport, menu.view(viewport.logical_size().0));
    assert_eq!(menu.games.selected(), Some(9999));
    assert_eq!(menu.games.visible(), visible);
}

#[cfg(test)]
mod tests;
