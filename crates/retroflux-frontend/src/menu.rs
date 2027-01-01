mod appearance;
mod browser_view;
mod demo;
mod emulator;
mod level;
mod organize;
mod panels;
mod theme;
pub use appearance::{DeviceDetail, DeviceInfo};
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

#[cfg(test)]
use crate::environment::catalog::EXTENSIONS;
use crate::environment::catalog::{Mode, Policy};

const SYSTEMS: [(&str, &str); 10] = [
    ("gb", "Game Boy"),
    ("gba", "Game Boy Advance"),
    ("gbc", "Game Boy Color"),
    ("genesis", "Genesis"),
    ("neogeo", "Neo Geo"),
    ("nes", "Nintendo Entertainment System"),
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

fn checked(current: bool) -> Trailing<'static> {
    if current {
        Trailing::Check
    } else {
        Trailing::None
    }
}

const SIZE_COUNT: usize = 11;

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
    Retry,
    Open(usize),
    Favorite(usize, usize),
    ToggleFavorite,
    Actions,
    Emulator,
    EmulatorStatus,
    EmulatorScope(bool),
    EmulatorChoice(usize),
    Organize,
    Arrange(usize),
    Details,
    PlayDetails,
    Demo(usize),
    StartFresh,
    UseSaves,
    Settings,
    AppTab(usize),
    AppDefault,
    Brightness,
    SpeakerVolume,
    DeviceDetail(DeviceDetail),
    AppOption(AppSetting),
    AppValue(usize),
    Step(usize, bool),
    Themes,
    SelectTheme(usize),
    ThemeOption(usize),
    ThemeValue(usize),
    Sizes,
    /// Open the library folder screen, or act on it.
    LibraryFolder,
    Setup(crate::setup::Action),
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

// Match Pause: page from the visible edge, not the focused row.
fn swipe_list(cursor: &mut ListState, count: usize, forward: bool) -> bool {
    let visible = cursor.visible();
    if visible.is_empty() || visible.len() == count {
        return false;
    }
    let before = cursor.selected();
    if forward {
        cursor.select(visible.end - 1);
        cursor.navigate(Navigation::PageDown);
    } else {
        cursor.select(visible.start);
        cursor.navigate(Navigation::PageUp);
    }
    cursor.selected() != before
}

#[derive(Default)]
pub struct Menu {
    pub(super) cadence: crate::cadence::Cadence,
    browser: Option<Browser>,
    browser_view: BrowserView,
    theme: Option<theme::Runtime>,
    suspended: bool,
    themes: appearance::Themes,
    storage: Option<appearance::Storage>,
    picker: Option<appearance::Picker>,
    preferences: appearance::Preferences,
    pub(super) live_brightness: bool,
    pub(super) live_volume: bool,
    pub(super) device_notice: Option<(Message, std::time::Instant)>,
    play: bool,
    error: Option<(&'static str, String)>,
    /// A game that could use another's saves, and the answer in focus. The
    /// question is shown like an error, so `error` is also set.
    consent: Option<(retroflux_library::Game, ListState)>,
    demo_details: Option<retroflux_library::Game>,
    systems: ListState,
    games: [ListState; SYSTEMS.len()],
    system: Option<usize>,
    favorites: HashSet<(usize, usize)>,
    actions: Option<ListState>,
    resolver: Option<crate::emulators::Resolver>,
    emulator: Option<emulator::Panel>,
    organizer: Option<organize::Organizer>,
    sizes: Option<(ListState, u16)>,
    zoom: Option<u16>,
    /// Name of a library that the player can change in the app.
    pub(crate) folder: Option<String>,
    pub(crate) power: super::power::Monitor,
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
            Some(library) => {
                let mode = if play {
                    Mode::RequestLaunch
                } else {
                    Mode::BrowseOnly
                };
                let policy = Policy::new(mode, []);
                Self::catalog(library, ".".into(), &policy)
            }
            None => Self {
                play,
                ..Self::default()
            },
        }
    }

    /// Browsing never probes a core. Launch requests still require resolution
    /// and authorization by the host before the game can run.
    pub fn catalog(library: Library, storage: PathBuf, policy: &Policy<'_>) -> Self {
        Self::with_storage(
            library,
            storage,
            policy.mode == Mode::RequestLaunch,
            &policy.extensions,
        )
    }

    /// Store navigation history and UI size in `storage/.retroflux`.
    /// Pass an existing directory outside the ROM library.
    pub(crate) fn with_storage(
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

    pub fn resolver(&self) -> Option<&crate::emulators::Resolver> {
        self.resolver.as_ref()
    }

    /// Offer emulator preferences only for a launch-enabled catalog.
    pub fn set_resolver(&mut self, resolver: crate::emulators::Resolver) {
        self.emulator = None;
        self.resolver = self.play.then_some(resolver);
    }

    /// Replace this menu's library, keeping what doesn't belong to a library.
    /// Stop its workers before building the next one: both may write the same
    /// history when a folder is chosen again.
    pub(crate) fn reopen(&mut self, folder: String, open: impl FnOnce() -> Self) {
        let old = std::mem::take(self);
        let (cadence, preferences, power) = (old.cadence, old.preferences, old.power);
        drop(old.browser);
        *self = Self {
            cadence,
            preferences,
            power,
            folder: Some(folder),
            ..open()
        };
    }

    /// Read the host battery off the UI thread for library and pause headers.
    pub fn set_battery_reader(
        &mut self,
        read: impl Fn() -> Option<Battery> + Send + Sync + 'static,
    ) {
        self.power.reader = Some(std::sync::Arc::new(read));
    }

    /// Opt into a trusted, immutable ES-DE directory. On manifest failure
    /// leave the previous theme (or the stock menu) intact.
    pub fn set_theme(&mut self, path: &Path, settings: ThemeSettings) -> crate::AppResult<()> {
        let mut theme =
            theme::Runtime::new(&path.canonicalize()?, settings, self.storage.as_ref())?;
        theme.suspended = self.suspended;
        self.theme = Some(theme);
        self.hide_artwork();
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
            retroflux_core::log!("Could not load theme: {error}");
        }
        Ok(())
    }

    /// Optional installations must not prevent the app from opening.
    pub fn load_optional_theme(&mut self, path: &Path) {
        if let Err(error) = self.load_themes(path, &path.with_file_name("Themes"), None, None) {
            retroflux_core::log!("Could not load themes: {error}");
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
            || self.demo_details.is_some()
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

    /// Wait for navigation history. On a new card the selected system may
    /// still need opening; never walk other pages looking for a matching game.
    #[cfg(feature = "playback")]
    pub(crate) fn resume_selection(
        &mut self,
        matches: impl FnOnce(&retroflux_library::Game) -> bool,
    ) -> std::task::Poll<Option<retroflux_library::Game>> {
        use retroflux_browser::{Entry, Listing, Location};
        use std::task::Poll;
        let playable = self.playable();
        let Some(browser) = &mut self.browser else {
            return Poll::Ready(None);
        };
        let index = browser.index();
        match browser.listing() {
            Listing::Queued | Listing::Reading => Poll::Pending,
            Listing::Ready(entries)
                if browser.depth() == 0
                    && matches!(entries.get(index), Some(Entry::Folder(Location::Folder(_)))) =>
            {
                browser.open(index, false);
                Poll::Pending
            }
            Listing::Ready(entries)
                if let Some(Entry::Game(game)) = entries.get(index)
                    && matches(game)
                    && playable =>
            {
                Poll::Ready(self.apply(Message::Browse(index)))
            }
            _ => Poll::Ready(None),
        }
    }

    fn game_selected(&self) -> bool {
        self.browser
            .as_ref()
            .is_some_and(|b| b.game_selected() && b.details().is_none())
    }

    fn artwork_visible(&self) -> bool {
        !self.suspended
            && self.theme.is_none()
            && self.error.is_none()
            && self.picker.is_none()
            && self.sizes.is_none()
            && !self.starting()
    }

    fn hide_artwork(&mut self) {
        if let Some(browser) = &mut self.browser {
            browser.artwork(false);
        }
    }

    pub(super) fn set_active(&mut self, active: bool) -> bool {
        if self.suspended != active {
            return false;
        }
        self.suspended = !active;
        if !active {
            self.hide_artwork();
        }
        if let Some(theme) = &mut self.theme {
            theme.suspended = self.suspended;
            if !active {
                theme.stop();
            }
        }
        true
    }

    // Theme media teardown is asynchronous and has no completion
    // acknowledgement. Don't infer silence from hiding the browser.
    #[cfg(feature = "playback")]
    pub(super) fn sleep_busy(&mut self, playing: bool) -> bool {
        if self.theme.is_some() || self.level_deadline().is_some() {
            return true;
        }
        // The hidden library doesn't poll the launch's history write. Consume
        // finished results, but never wait for storage on the event thread.
        if let Some(browser) = &mut self.browser {
            if playing && browser.polling_history() {
                browser.poll();
            }
            return browser.loading() || browser.polling_history() || browser.notice().is_some();
        }
        false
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
        let now = std::time::Instant::now();
        let animation = self.theme.as_mut().is_some_and(theme::Runtime::update);
        let battery =
            (self.browser.is_some() || self.preferences.info.is_some()) && self.power.update(now);
        let levels = self.poll_levels(now);
        let update = self.browser.as_mut().and_then(Browser::poll);
        (
            animation || battery || levels || update.is_some(),
            update == Some(retroflux_browser::Update::Listing),
        )
    }

    pub(super) fn live_levels(&self) -> bool {
        self.live_brightness || self.live_volume
    }

    pub(super) fn poll_levels(&mut self, now: std::time::Instant) -> bool {
        let brightness = self
            .preferences
            .brightness
            .as_mut()
            .is_some_and(|b| b.update(now));
        let volume = self
            .preferences
            .speaker_volume
            .as_mut()
            .is_some_and(|v| v.update(now));
        let expired = self.expire_notice(now);
        brightness || volume || expired
    }

    pub fn deadline(&self) -> Option<std::time::Instant> {
        self.power
            .deadline()
            .into_iter()
            .chain(self.level_deadline())
            .chain(self.theme.as_ref().and_then(theme::Runtime::deadline))
            .min()
    }

    pub(super) fn level_deadline(&self) -> Option<std::time::Instant> {
        self.preferences
            .brightness
            .as_ref()
            .and_then(level::Level::deadline)
            .into_iter()
            .chain(
                self.preferences
                    .speaker_volume
                    .as_ref()
                    .and_then(level::Level::deadline),
            )
            .chain(self.device_notice.map(|(_, until)| until))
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

    // A swipe never changes tabs, applies a picker value or reaches behind an overlay.
    pub(super) fn swipe(&mut self, forward: bool) -> bool {
        if self.error.is_some() || self.showing_details() {
            return false;
        }
        if let Some(panel) = &mut self.emulator {
            return panel.swipe(forward);
        }
        if self.actions.is_some() {
            return false;
        }
        if let Some((sizes, _)) = &mut self.sizes {
            return swipe_list(sizes, SIZE_COUNT, forward);
        }
        if let Some(picker) = &mut self.picker {
            let (cursor, count) =
                picker.active_list(&self.themes, self.theme.as_ref().map(|t| &t.options));
            return swipe_list(cursor, count, forward);
        }
        if self.theme.is_some() {
            return false;
        }
        if let Some(browser) = &mut self.browser {
            let retroflux_browser::Listing::Ready(entries) = browser.listing() else {
                return false;
            };
            let cursor = self.browser_view.cursor(browser);
            return swipe_list(cursor, entries.len(), forward)
                && browser.select(cursor.selected().unwrap());
        }
        match self.system {
            Some(system) => swipe_list(&mut self.games[system], demo::GAME_COUNT, forward),
            None => swipe_list(&mut self.systems, SYSTEMS.len(), forward),
        }
    }

    fn move_cursor(&mut self, movement: Movement, repeat: bool) -> bool {
        if let Some((_, cursor)) = &mut self.consent {
            return movement.apply(cursor, repeat);
        }
        if self.error.is_some() || self.showing_details() {
            return false;
        }
        if let Some(panel) = &mut self.emulator {
            return panel.navigate(movement, repeat);
        }
        if let Some(organizer) = &mut self.organizer {
            return organizer.navigate(movement, repeat);
        }
        if let Some(actions) = &mut self.actions {
            return movement.apply(actions, repeat);
        }
        if self.picker.is_some() {
            return self.navigate_settings(movement, repeat);
        }
        if self.sizes.is_none()
            && let Some(theme) = &mut self.theme
        {
            let cursor = if let Some(browser) = &self.browser {
                self.browser_view.cursor(browser)
            } else if let Some(system) = self.system {
                &mut self.games[system]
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
                return self.browser_view.navigate(browser, movement, repeat);
            }
            (_, _, Some(system)) => &mut self.games[system],
            _ => &mut self.systems,
        };
        movement.apply(state, repeat)
    }

    pub(crate) fn library_notice(&mut self, message: String) {
        self.error = Some(("Library layout changed", message));
    }

    pub(crate) fn shader_error(&mut self, message: String) {
        self.error = Some(("Could not load shader", message));
    }

    pub fn failed(&mut self, message: String) {
        retroflux_core::log!("Launch failed: {message}");
        self.error = Some(("Could not play game", message));
    }

    /// Two games share a name, and so their saves. Ask before mixing them.
    pub(crate) fn offer_saves(&mut self, game: retroflux_library::Game) {
        let message = format!("Another game's saves are also named after {}", game.name);
        self.error = Some(("Use these saves?", message));
        self.consent = Some((game, ListState::default()));
    }

    /// Resolve `Confirm` and `Fresh` to the focused row action in the host before calling this.
    pub fn apply(&mut self, message: Message) -> Option<retroflux_library::Game> {
        let launch = self.dispatch(message);
        if launch.is_some() || !self.artwork_visible() {
            self.hide_artwork();
        }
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
            if !matches!(message, Message::Back | Message::UseSaves) {
                return None;
            }
            self.error = None;
            let (game, _) = self.consent.take()?;
            return (message == Message::UseSaves).then_some(game);
        }
        if self.sizes.is_some() && !matches!(message, Message::Back | Message::Zoom(_)) {
            return None;
        }
        if self.showing_details() {
            if matches!(
                message,
                Message::Back | Message::Actions | Message::PlayDetails
            ) {
                let launch = self.play && message == Message::PlayDetails;
                if message != Message::Back {
                    self.actions = None;
                }
                if self.demo_details.take().is_none() {
                    let browser = self.browser.as_mut()?;
                    browser.back();
                    if launch {
                        return browser.open(browser.index(), true);
                    }
                }
            }
            return None;
        }
        if let Some(actions) = &mut self.actions {
            if let Some(panel) = &mut self.emulator {
                match message {
                    Message::Actions => {
                        self.emulator = None;
                        self.actions = None;
                    }
                    Message::Back => {
                        if !panel.back() {
                            self.emulator = None;
                        }
                    }
                    _ => {
                        if let Err(error) = panel.apply(message, self.resolver.as_ref()?) {
                            self.error = Some(("Emulator settings", error));
                        }
                    }
                }
                return None;
            }
            if let Some(organizer) = &mut self.organizer {
                match message {
                    Message::AppDefault if organizer.searching() => {
                        organizer.choose(1);
                    }
                    Message::AppDefault => {
                        self.browser
                            .as_mut()?
                            .arrange(retroflux_browser::Arrange::Default);
                        self.actions = None;
                        self.organizer = None;
                    }
                    Message::Arrange(index) => {
                        if let Some(mode) = organizer.choose(index) {
                            self.browser.as_mut()?.arrange(mode);
                            self.actions = None;
                            self.organizer = None;
                        }
                    }
                    Message::Back => {
                        if !organizer.back(self.browser.as_ref()?.arrangement()) {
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
                Message::Organize | Message::Emulator => {
                    // A tap can enter a panel without first moving the highlight.
                    let browser = self.browser.as_ref()?;
                    let rows =
                        browser_view::action_rows(browser, self.play, self.resolver.is_some());
                    actions.select(rows.iter().position(|row| row.2 == message)?);
                    if message == Message::Emulator {
                        self.emulator =
                            Some(emulator::Panel::open(browser, self.resolver.as_ref()?)?);
                        return None;
                    }
                    let mut organizer = organize::Organizer::default();
                    organizer.system = browser_view::action_title(browser).1.into();
                    self.organizer = Some(organizer);
                    return None;
                }
                Message::Actions | Message::Back => {
                    self.actions = None;
                    return None;
                }
                Message::Details => {
                    // Details sits above Actions; entering a linked folder leaves both.
                    if self.browser.as_ref().is_some_and(Browser::linked_selected) {
                        self.actions = None;
                    } else {
                        actions.select(0);
                    }
                }
                Message::ToggleFavorite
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
                Message::AppTab(index) if picker.at_root() => {
                    picker.select_tab(index);
                    return None;
                }
                Message::DeviceDetail(_) if picker.at_root() => {
                    picker.focus(message)?;
                    return None;
                }
                Message::Brightness | Message::SpeakerVolume if picker.at_root() => {
                    picker.focus(message)?;
                    self.preferences.level_mut(message)?.retry();
                    return None;
                }
                Message::AppDefault if picker.at_root() => {
                    self.adjust_setting(None);
                    return None;
                }
                Message::Step(index, right) if picker.at_root() => {
                    self.step_setting(index, right);
                    return None;
                }
                Message::AppValue(index) => {
                    picker.apply_app(&mut self.preferences, index);
                    return None;
                }
                Message::AppOption(setting) if picker.at_root() => {
                    picker.focus(message)?;
                    picker.open_app(setting, &self.preferences);
                    return None;
                }
                Message::SelectTheme(index) if picker.choosing_theme() => {
                    if !self.themes.available() && index == 0 {
                        picker.back();
                    } else if let Err(err) = self.switch_theme(index) {
                        self.error = Some(("Could not load theme", err.to_string()));
                    }
                    return None;
                }
                Message::Themes if picker.at_root() => {
                    picker.focus(message)?;
                    picker.open_themes(&self.themes, self.theme.as_ref().map(|t| &t.options));
                    return None;
                }
                Message::Sizes | Message::LibraryFolder if picker.at_root() => {
                    picker.focus(message)?;
                }
                Message::ThemeOption(index) if picker.at_root() => {
                    picker.focus(message)?;
                    let theme = self.theme.as_mut()?;
                    if let Some(value) = picker.open(index, &theme.options)
                        && let Err(error) = theme.choose(index, value)
                    {
                        retroflux_core::log!("Could not apply theme setting: {error}");
                    }
                    return None;
                }
                Message::ThemeValue(index) => {
                    match self.theme.as_mut()?.choose(picker.option()?, index) {
                        Ok(()) => {
                            picker.back();
                        }
                        Err(error) => {
                            retroflux_core::log!("Could not apply theme setting: {error}")
                        }
                    }
                    return None;
                }
                _ => return None,
            }
        }
        match message {
            Message::Settings => self.open_settings(),
            Message::AppTab(_)
            | Message::AppDefault
            | Message::Brightness
            | Message::SpeakerVolume
            | Message::DeviceDetail(_)
            | Message::AppOption(_)
            | Message::AppValue(_)
            | Message::Step(..)
            | Message::Themes
            | Message::SelectTheme(_)
            | Message::ThemeOption(_)
            | Message::ThemeValue(_)
            | Message::Emulator
            | Message::EmulatorStatus
            | Message::EmulatorScope(_)
            | Message::EmulatorChoice(_)
            | Message::LibraryFolder
            | Message::Setup(_)
            | Message::Organize
            | Message::Arrange(_) => (),
            Message::Actions => {
                if self.game_selected() || self.stock_demo_game() {
                    self.actions = Some(ListState::default());
                }
            }
            Message::Demo(index) if self.stock_demo_game() => self.open_demo(index),
            Message::Details if self.stock_demo_game() => {
                self.open_demo(self.demo_index(self.system?))
            }
            Message::PlayDetails | Message::Demo(_) => (),
            Message::Details | Message::StartFresh => {
                if self.game_selected() {
                    let browser = self.browser.as_mut()?;
                    return browser
                        .open(browser.index(), self.play && message == Message::StartFresh);
                }
            }
            Message::Browse(index) => {
                let browser = self.browser.as_mut()?;
                return browser.open(index, self.play);
            }
            Message::Retry => self.browser.as_mut().unwrap().reload(),
            Message::Open(system) => self.select_demo(system),
            Message::Favorite(system, index) => self.favorite_demo(system, index),
            Message::ToggleFavorite if self.stock_demo_game() => {
                self.favorite_demo(self.system?, self.demo_index(self.system?))
            }
            Message::ToggleFavorite => self.browser.as_mut()?.toggle_favorite(),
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
                if !self.can_go_back() {
                    return None;
                }
                if let Some(browser) = &mut self.browser {
                    browser.back();
                } else {
                    self.system = None;
                }
            }
            // Only an answer to a question about saves, which is already closed.
            Message::UseSaves => (),
            Message::Confirm | Message::Fresh => {
                unreachable!("the host resolves confirm to a row action")
            }
        }
        None
    }

    fn showing_details(&self) -> bool {
        self.demo_details.is_some() || self.browser.as_ref().is_some_and(|b| b.details().is_some())
    }

    pub(super) fn start_button(&self) -> Message {
        if self
            .organizer
            .as_ref()
            .is_some_and(organize::Organizer::searching)
        {
            Message::Arrange(0)
        } else if self.showing_details() {
            Message::PlayDetails
        } else {
            Message::Settings
        }
    }

    fn stock_demo_game(&self) -> bool {
        self.browser.is_none()
            && self.system.is_some()
            && self.theme.is_none()
            && self.sizes.is_none()
    }

    pub(super) fn device_label(&self) -> Option<(String, Icon)> {
        let (action, _) = self.device_notice?;
        let level = self.preferences.level(action)?;
        let (title, icon) = if action == Message::Brightness {
            ("Brightness", Icon::Display)
        } else {
            ("Speaker volume", Icon::Volume)
        };
        Some((format!("{title}: {}", level.label()), icon))
    }

    /// Lay out a browser frame, including the optional absolute theme layer.
    pub fn layout(&mut self, ui: &mut Ui, viewport: Viewport) -> Frame<Message> {
        let mut frame = self.library_layout(ui, viewport);
        let warning = self
            .power
            .warning
            .as_ref()
            .map(|(text, _)| (text.clone(), Icon::Info));
        if let Some((text, icon)) = warning.or_else(|| self.device_label()) {
            let mut overlay = Screen::with_accent(ui, viewport, Style::Overlay, self.accent());
            overlay.toast(&text, icon);
            frame.overlay(overlay.finish());
        }
        frame
    }

    fn library_layout(&mut self, ui: &mut Ui, viewport: Viewport) -> Frame<Message> {
        if self.picker.is_none()
            && let Some(mut theme) = self.theme.take()
        {
            let themed = theme.layout(self, ui, viewport);
            self.theme = Some(theme);
            if let Some(frame) = themed {
                return frame;
            }
        }
        let visible = self.artwork_visible();
        let image = self.browser.as_mut().and_then(|b| b.artwork(visible));
        self.stock_layout(ui, viewport, true, image)
    }

    fn stock_layout(
        &mut self,
        ui: &mut Ui,
        viewport: Viewport,
        hints: bool,
        image: Option<retroflux_browser::Image>,
    ) -> Frame<Message> {
        let style = if self.sizes.is_some() || self.picker.is_some() {
            Style::Settings
        } else {
            Style::Library
        };
        let mut screen = Screen::with_accent(ui, viewport, style, self.accent());
        let percent = self.percent();
        let clock = chrono::Local::now().format("%H:%M").to_string();
        // The temporary device overlay occupies the clock and battery area.
        let header = if self.device_notice.is_some() || self.power.warning.is_some() {
            Header::default()
        } else {
            crate::ui::status(self.power.battery, &clock)
        };
        if self.starting() {
            screen.message("Loading library…");
        } else if let Some((title, message)) = &self.error {
            screen.header(Header {
                title,
                context: "Retroflux",
                icon: Icon::Info,
                ..header
            });
            screen.footer(message, [Hint::new("B", "Back", Message::Back)]);
            let mut single = ListState::default();
            let (cursor, count) = match &mut self.consent {
                Some((_, cursor)) => (cursor, 2),
                None => (&mut single, 1),
            };
            screen.list(cursor, count, |row| match row {
                0 => CleanRow::new("Back", Message::Back).icon(Icon::Back),
                _ => CleanRow::new("Use These Saves", Message::UseSaves).icon(Icon::Play),
            });
        } else if let Some(picker) = &mut self.picker {
            screen.header(Header {
                title: "App settings",
                ..header
            });
            picker.draw(
                &mut screen,
                &self.themes,
                self.theme.as_ref().map(|t| &t.options),
                percent,
                &self.preferences,
                self.power.battery,
            );
            if let Some((sizes, _)) = &mut self.sizes {
                screen.picker(
                    "UI Size",
                    sizes,
                    SIZE_COUNT,
                    |i| size_row(i, percent),
                    appearance::picker_controls(),
                );
            }
        } else if let Some((sizes, _)) = &mut self.sizes {
            // A theme can invoke the same picker directly, with its own help.
            screen.picker(
                "UI Size",
                sizes,
                SIZE_COUNT,
                |i| size_row(i, percent),
                appearance::picker_controls().into_iter().filter(|_| hints),
            );
        } else if let Some(browser) = &self.browser {
            self.browser_view
                .draw(&mut screen, browser, self.play, header, image);
            if let Some(panel) = &mut self.emulator {
                panel.draw(&mut screen);
            } else if let Some(organizer) = &mut self.organizer {
                organizer.draw(&mut screen, browser.arrangement());
            } else if let Some(game) = browser.details() {
                panels::details(&mut screen, game, self.play);
            } else if let Some(actions) = &mut self.actions {
                let (title, system) = browser_view::action_title(browser);
                panels::actions(
                    &mut screen,
                    actions,
                    title,
                    system,
                    &browser_view::action_rows(browser, self.play, self.resolver.is_some()),
                );
            }
        } else {
            self.draw_demo(&mut screen, header);
        }
        screen.finish()
    }
}

#[cfg(test)]
mod tests;
