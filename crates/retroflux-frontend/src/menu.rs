mod appearance;
mod browser_view;
mod demo;
mod emulator;
mod level;
mod organize;
mod panels;
mod signals;
mod systems;
pub(crate) use signals::{Action, Damage, Surface};
mod theme;
pub use appearance::{DeviceDetail, DeviceInfo};
pub use retroflux_theme::Settings as ThemeSettings;
use retroflux_ui::{Frame, Ui, Viewport};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::Library;
pub use crate::power::Battery;
use browser_view::BrowserView;
use retroflux_browser::{Browser, Listing, Update};
use retroflux_ui::clean::{
    Header, Hint, Icon, Row as CleanRow, Screen, Style, Trailing, Transition,
};
use retroflux_ui::{ListState, Navigation};

#[cfg(test)]
use crate::environment::catalog::EXTENSIONS;
use crate::environment::catalog::{Mode, Policy};

const SYSTEMS: [(&str, &str); 11] = [
    ("gb", "Nintendo Game Boy"),
    ("gba", "Nintendo Game Boy Advance"),
    ("gc", "Nintendo GameCube"),
    ("n64", "Nintendo 64"),
    ("nes", "Nintendo Entertainment System"),
    ("snes", "Super Nintendo Entertainment System"),
    ("pico8", "PICO-8 Fantasy Console"),
    ("dreamcast", "Sega Dreamcast"),
    ("genesis", "Sega Genesis"),
    ("saturn", "Sega Saturn"),
    ("psx", "Sony PlayStation"),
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

/// Benchmark observer for real game artwork bound to a Clean preview or
/// themed primary tile. Never report placeholders or static theme images.
#[cfg(feature = "artwork-bench")]
pub static ARTWORK_BOUND: std::sync::OnceLock<fn(usize)> = std::sync::OnceLock::new();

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
    /// Inert even if the row arrives between pointer down and release.
    PendingRow,
    Browse(usize),
    SystemPage(bool),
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
    Licenses,
    License(usize),
    NoticeBody,
    OpenSource,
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

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum MetadataScope {
    #[default]
    Local,
    Nearby,
    Library,
}

// Actions keep the Clean list underneath; the standalone size picker can
// borrow themed chrome. Neither authorizes background work.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    None,
    Actions,
    Settings,
    Sizes,
    Error,
}

struct Actions {
    cursor: ListState,
    target: Option<PathBuf>,
    rows: Vec<(&'static str, Icon, Message)>,
    panel: ActionPanel,
}

enum ActionPanel {
    Root,
    Emulator(Box<emulator::Panel>),
    Organize(organize::Organizer),
}

impl ActionPanel {
    fn parent_row(&self, browser: &Browser) -> Option<Message> {
        match self {
            Self::Root if browser.details().is_some() => Some(Message::Details),
            Self::Root => None,
            Self::Emulator(_) => Some(Message::Emulator),
            Self::Organize(_) => Some(Message::Organize),
        }
    }
}

struct Dialog {
    title: &'static str,
    message: String,
    consent: Option<Box<retroflux_library::Game>>,
    cursor: ListState,
}

impl Dialog {
    fn notice(title: &'static str, message: String) -> Self {
        Self {
            title,
            message,
            consent: None,
            cursor: ListState::default(),
        }
    }
}

fn action_target(browser: &Browser) -> Option<&Path> {
    browser.selected_game().map(|game| game.path.as_path())
}

type HostWake = std::sync::Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
pub struct Menu {
    pub(super) wake: Option<HostWake>,
    visible_rows: Vec<usize>,
    presentation: signals::Presentation,
    #[cfg(test)]
    pub(super) last_metadata: Option<(MetadataScope, bool, Vec<usize>)>,
    pub(super) cadence: crate::cadence::Cadence,
    browser: Option<Browser>,
    browser_view: BrowserView,
    grid: Option<retroflux_ui::clean::SystemGrid>,
    theme: Option<theme::Runtime>,
    themes: appearance::Themes,
    storage: Option<appearance::Storage>,
    picker: Option<appearance::Picker>,
    preferences: appearance::Preferences,
    pub(super) live_brightness: bool,
    pub(super) live_volume: bool,
    pub(super) device_notice: Option<(Message, std::time::Instant)>,
    play: bool,
    dialog: Option<Dialog>,
    demo_details: Option<retroflux_library::Game>,
    systems: ListState,
    games: [ListState; SYSTEMS.len()],
    system: Option<usize>,
    favorites: HashSet<(usize, usize)>,
    actions: Option<Actions>,
    resolver: Option<crate::emulators::Resolver>,
    sizes: Option<(ListState, u16)>,
    demo_zoom: Option<u16>,
    /// Name of a library that the player can change in the app.
    pub(crate) folder: Option<String>,
    pub(crate) open_links: bool,
    pub(crate) power: super::power::Monitor,
    pub(crate) clock: Option<Instant>,
}

/// An accepted action may or may not launch a game. Ignored inputs return None.
struct Applied {
    launch: Option<retroflux_library::Game>,
}

fn metadata_visible(browser: &Browser, rows: &[usize], paths: &[PathBuf]) -> bool {
    // Setup, settings and retained outgoing scenes have no current browser rows.
    if rows.is_empty() {
        return false;
    }
    if browser
        .details()
        .is_some_and(|game| paths.contains(&game.path))
    {
        return true;
    }
    let entries = browser.listing();
    rows.iter().copied().chain([browser.index()]).any(|i| {
        matches!(entries.get(i), Some(retroflux_browser::Entry::Game(game)) if paths.contains(&game.path))
    })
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

    /// Browse a caller-owned working session with a prebuilt All Games index.
    /// Build with policy.extensions() off the UI thread. Keep the owner alive
    /// through shutdown and flush after stopping producers, before handoff.
    pub fn indexed(
        catalog: retroflux_library::Catalog,
        storage: PathBuf,
        policy: &Policy<'_>,
    ) -> std::io::Result<Self> {
        let library = Library {
            root: catalog.root().to_owned(),
            options: retroflux_library::ListingOptions {
                data_dir: Some(catalog.data_dir().to_owned()),
            },
        };
        Ok(Self {
            storage: Some(appearance::Storage::new(&library, &storage)),
            browser: Some(Browser::indexed(catalog, storage, policy.extensions())?),
            play: policy.mode == Mode::RequestLaunch,
            ..Self::default()
        })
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
            browser: Some(Browser::managed(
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
        self.resolver = self.play.then_some(resolver);
        if let Some(actions) = &mut self.actions {
            if matches!(actions.panel, ActionPanel::Emulator(_)) {
                actions.panel = ActionPanel::Root;
            }
            self.transition_view(Action::Input);
        }
    }

    /// Replace this menu's library, keeping what doesn't belong to a library.
    /// Drain the old session off-thread before the new browser starts work.
    pub(crate) fn reopen(&mut self, folder: String, open: impl FnOnce() -> Self) {
        let old = std::mem::replace(self, open());
        self.cadence = old.cadence;
        self.preferences = old.preferences;
        self.power = old.power;
        self.open_links = old.open_links;
        self.folder = Some(folder);
        if let (Some(browser), Some(previous)) = (&mut self.browser, old.browser) {
            browser.follow(previous);
        }
        self.wake = old.wake;
        self.presentation.lifecycle = old.presentation.lifecycle;
        self.presentation.theme_changed();
        self.transition_view(Action::Input);
    }

    /// Stop the library after the event loop has ended. No host-specific
    /// writer is needed, including for a local-only or browse-only session.
    pub fn shutdown(&mut self) -> std::io::Result<()> {
        self.browser.take().map_or(Ok(()), Browser::shutdown)
    }

    /// Read the host battery off the UI thread for library and pause headers.
    pub fn set_battery_reader(
        &mut self,
        read: impl Fn() -> Option<Battery> + Send + Sync + 'static,
    ) {
        self.power.set_reader(read);
    }

    /// Opt into a trusted, immutable ES-DE directory. On manifest failure
    /// leave the previous theme (or the stock menu) intact.
    pub fn set_theme(&mut self, path: &Path, settings: ThemeSettings) -> crate::AppResult<()> {
        self.install_theme(Some(path), settings)?;
        self.transition_view(Action::Input);
        Ok(())
    }

    // Inline changes rebuild Settings before the enclosing input publishes.
    // Subscribers must never see the library uncovered between those steps.
    fn install_theme(
        &mut self,
        path: Option<&Path>,
        settings: ThemeSettings,
    ) -> crate::AppResult<()> {
        self.theme = match path {
            Some(path) => Some(theme::Runtime::new(
                &path.canonicalize()?,
                settings,
                self.storage.as_ref(),
            )?),
            None => None,
        };
        self.picker = None;
        self.presentation.theme_changed();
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
        let path = self
            .themes
            .choice(index)
            .ok_or("Theme no longer available")?
            .map(Path::to_owned);
        self.install_theme(path.as_deref(), ThemeSettings::default())?;
        self.themes.remember(index);
        Ok(())
    }

    pub fn can_go_back(&self) -> bool {
        self.dialog.is_some()
            || self.system.is_some()
            || self.demo_details.is_some()
            || self.actions.is_some()
            || self.picker.is_some()
            || self.sizes.is_some()
            || self.browser.as_ref().is_some_and(Browser::can_go_back)
    }

    fn overlay(&self) -> Overlay {
        if self.dialog.is_some() {
            Overlay::Error
        } else if self.picker.is_some() {
            Overlay::Settings
        } else if self.sizes.is_some() {
            Overlay::Sizes
        } else if self.actions.is_some() {
            // Emulator and organizer panels are children of Actions.
            Overlay::Actions
        } else {
            Overlay::None
        }
    }

    pub fn playable(&self) -> bool {
        self.play && self.overlay() == Overlay::None && self.game_selected()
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

    pub(super) fn active(&self) -> bool {
        !self.presentation.lifecycle.suspended
    }

    pub(super) fn set_active(&mut self, active: bool) -> bool {
        self.transition_view(Action::Activity(active)) != Damage::None
    }

    /// Notifications request an owner update, never a redraw. Keep honoring
    /// `deadline` even with a transport: queued work may still need a turn.
    pub fn set_waker(&mut self, wake: HostWake) {
        for level in self
            .preferences
            .brightness
            .iter_mut()
            .chain(&mut self.preferences.speaker_volume)
        {
            level.set_waker(wake.clone());
        }
        self.transition_view(Action::Waker(wake));
    }

    /// Whether the deadline includes a polling fallback.
    pub fn needs_tick(&self) -> bool {
        (self.wake.is_none() && self.theme.as_ref().is_some_and(theme::Runtime::pending))
            || self.browser.as_ref().is_some_and(Browser::needs_tick)
    }

    // Theme media teardown is asynchronous and has no completion
    // acknowledgement. Don't infer silence from hiding the browser.
    #[cfg(feature = "playback")]
    pub(super) fn sleep_busy(&mut self, playing: bool) -> bool {
        if self.theme.is_some()
            || self.device_notice.is_some()
            || self.levels().any(|level| level.pending)
        {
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
        self.poll_updates() != Damage::None
    }

    /// Earliest owner turn, including poll-only embedders.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline_at(Instant::now())
            .into_iter()
            .chain(self.clock)
            .min()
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

    pub(super) fn deadline_at(&self, now: Instant) -> Option<Instant> {
        self.power
            .deadline()
            .into_iter()
            .chain(self.level_deadline())
            .chain(self.needs_tick().then(|| now + Duration::from_millis(30)))
            .chain(self.theme.as_ref().and_then(theme::Runtime::deadline))
            .chain(self.browser.as_ref().and_then(Browser::metadata_deadline))
            .chain(self.browser.as_ref().and_then(Browser::history_deadline))
            .chain(
                self.browser
                    .as_ref()
                    .filter(|b| self.wake.is_none() && b.artwork_pending())
                    .map(|_| now + Duration::from_millis(5)),
            )
            .min()
    }

    fn levels(&self) -> impl Iterator<Item = &level::Level> {
        self.preferences
            .brightness
            .iter()
            .chain(&self.preferences.speaker_volume)
    }

    pub(super) fn level_deadline(&self) -> Option<std::time::Instant> {
        self.levels()
            .filter_map(level::Level::deadline)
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
            .or_else(|| self.browser.as_ref().map_or(self.demo_zoom, Browser::zoom))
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
        if moved {
            self.transition_view(Action::Input);
        }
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
        let moved = self.swipe_cursor(forward);
        if moved {
            self.transition_view(Action::Input);
        }
        moved
    }

    pub(crate) fn source_link(&self) -> Option<&'static str> {
        if !self.open_links || self.overlay() != Overlay::Settings {
            return None;
        }
        self.picker.as_ref()?.licenses.as_ref()?.source()
    }

    fn swipe_cursor(&mut self, forward: bool) -> bool {
        if self.dialog.is_some() || self.showing_details() {
            return false;
        }
        if let Some(actions) = &mut self.actions {
            return match &mut actions.panel {
                ActionPanel::Emulator(panel) => panel.swipe(forward),
                _ => false,
            };
        }
        if let Some((sizes, _)) = &mut self.sizes {
            return swipe_list(sizes, SIZE_COUNT, forward);
        }
        if let Some(picker) = &mut self.picker {
            if let Some(licenses) = &mut picker.licenses {
                return licenses.swipe(forward);
            }
            let (cursor, count) =
                picker.active_list(&self.themes, self.theme.as_ref().map(|t| &t.options));
            return swipe_list(cursor, count, forward);
        }
        if let Some(moved) = self.move_grid(systems::page(forward), true) {
            return moved;
        }
        if self.theme.is_some() {
            return false;
        }
        if let Some(browser) = &mut self.browser {
            let Some(count) = browser.listing().count() else {
                return false;
            };
            let cursor = self.browser_view.cursor(browser);
            return swipe_list(cursor, count, forward)
                && browser.select(cursor.selected().unwrap());
        }
        match self.system {
            Some(system) => swipe_list(&mut self.games[system], demo::GAME_COUNT, forward),
            None => swipe_list(&mut self.systems, SYSTEMS.len(), forward),
        }
    }

    fn move_cursor(&mut self, movement: Movement, repeat: bool) -> bool {
        if let Some(dialog) = &mut self.dialog {
            return dialog.consent.is_some() && movement.apply(&mut dialog.cursor, repeat);
        }
        if self.showing_details() {
            return false;
        }
        if let Some(actions) = &mut self.actions {
            return match &mut actions.panel {
                ActionPanel::Emulator(panel) => panel.navigate(movement, repeat),
                ActionPanel::Organize(panel) => panel.navigate(movement, repeat),
                ActionPanel::Root => movement.apply(&mut actions.cursor, repeat),
            };
        }
        if self.picker.is_some() {
            return self.navigate_settings(movement, repeat);
        }
        if let Some(moved) = self.move_grid(movement, repeat) {
            return moved;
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
        self.dialog = Some(Dialog::notice("Library layout changed", message));
    }

    pub(crate) fn shader_error(&mut self, message: String) {
        self.dialog = Some(Dialog::notice("Could not load shader", message));
        self.transition_view(Action::Input);
    }

    pub fn failed(&mut self, message: String) {
        retroflux_core::log!("Launch failed: {message}");
        self.dialog = Some(Dialog::notice("Could not play game", message));
        self.transition_view(Action::Input);
    }

    /// Two games share a name, and so their saves. Ask before mixing them.
    pub(crate) fn offer_saves(&mut self, game: retroflux_library::Game) {
        let message = format!("Another game's saves are also named after {}", game.name);
        self.dialog = Some(Dialog {
            title: "Use these saves?",
            message,
            consent: Some(Box::new(game)),
            cursor: ListState::default(),
        });
    }

    /// Resolve `Confirm` and `Fresh` to the focused row action in the host before calling this.
    pub fn apply(&mut self, message: Message) -> Option<retroflux_library::Game> {
        let Applied { launch } = self.dispatch(message)?;
        if launch.is_some() {
            self.presentation.lifecycle.surface = Surface::Game;
        }
        self.transition_view(Action::Input);
        if launch.is_none()
            && let Some(theme) = &mut self.theme
        {
            theme.sound(match message {
                Message::Favorite(..) | Message::ToggleFavorite => "favorite",
                Message::Back => "back",
                _ => "select",
            });
        }
        launch
    }

    fn dispatch(&mut self, message: Message) -> Option<Applied> {
        let changed = Applied { launch: None };
        let closing_actions = self.actions.is_some();
        if self.dialog.is_some() {
            if !matches!(message, Message::Back | Message::UseSaves) {
                return None;
            }
            let dialog = self.dialog.take()?;
            let launch = dialog
                .consent
                .filter(|_| message == Message::UseSaves)
                .map(|game| *game);
            return Some(Applied { launch });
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
                        return Some(Applied {
                            launch: browser.open(browser.index(), true),
                        });
                    }
                }
                return Some(changed);
            }
            return None;
        }
        if let Some(actions) = &mut self.actions {
            if message == Message::Actions {
                self.actions = None;
                return Some(changed);
            }
            match &mut actions.panel {
                ActionPanel::Emulator(panel) => {
                    if message == Message::Back {
                        if !panel.back() {
                            actions.panel = ActionPanel::Root;
                        }
                    } else {
                        match panel.apply(message, self.resolver.as_ref()?) {
                            Ok(false) => return None,
                            Ok(true) => (),
                            Err(error) => {
                                self.dialog = Some(Dialog::notice("Emulator settings", error))
                            }
                        }
                    }
                    return Some(changed);
                }
                ActionPanel::Organize(panel) => {
                    let browser = self.browser.as_mut()?;
                    use organize::Choice;
                    let choice = match message {
                        Message::AppDefault if panel.searching() => panel.choose(1),
                        Message::AppDefault => Choice::Apply(retroflux_browser::Arrange::Default),
                        Message::Arrange(index) => panel.choose(index),
                        Message::Back => {
                            if !panel.back(browser.arrangement()) {
                                actions.panel = ActionPanel::Root;
                            }
                            return Some(changed);
                        }
                        _ => return None,
                    };
                    match choice {
                        Choice::Ignored => return None,
                        Choice::Edited => (),
                        Choice::Apply(mode) => {
                            browser.arrange(mode);
                            self.actions = None;
                        }
                    }
                    return Some(changed);
                }
                ActionPanel::Root => (),
            }
            match message {
                Message::Organize | Message::Emulator => {
                    let browser = self.browser.as_ref()?;
                    if !actions.rows.iter().any(|row| row.2 == message) {
                        return None;
                    }
                    actions.panel = if message == Message::Emulator {
                        ActionPanel::Emulator(Box::new(emulator::Panel::open(
                            browser,
                            self.resolver.as_ref()?,
                        )?))
                    } else {
                        ActionPanel::Organize(organize::Organizer::new(
                            browser_view::action_title(browser).1,
                            browser.arrangement(),
                        ))
                    };
                    return Some(changed);
                }
                Message::Back => {
                    self.actions = None;
                    return Some(changed);
                }
                Message::Details => {
                    // Details sits above Actions; entering a linked folder leaves both.
                    if self.browser.as_ref().is_some_and(Browser::linked_selected) {
                        self.actions = None;
                    }
                }
                Message::StartFresh if self.browser.is_none() => return None,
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
                Message::Licenses if picker.at_root() => {
                    picker.focus(message)?;
                    picker.licenses = Some(Default::default());
                    return Some(changed);
                }
                Message::License(index) => {
                    picker.licenses.as_mut()?.open(index)?;
                    return Some(changed);
                }
                Message::AppTab(index) if picker.at_root() => {
                    return picker.select_tab(index).then_some(changed);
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
                    return self.adjust_setting(None).then_some(changed);
                }
                Message::Step(index, right) if picker.at_root() => {
                    return self.step_setting(index, right).then_some(changed);
                }
                Message::AppValue(index) => {
                    picker.apply_app(&mut self.preferences, index)?;
                    return Some(changed);
                }
                Message::AppOption(setting) if picker.at_root() => {
                    picker.focus(message)?;
                    picker.show(appearance::Panel::App(setting));
                    return Some(changed);
                }
                Message::SelectTheme(index) if picker.choosing_theme() => {
                    if !self.themes.available() && index == 0 {
                        picker.back();
                    } else if let Err(err) = self.switch_theme(index) {
                        self.dialog = Some(Dialog::notice("Could not load theme", err.to_string()));
                    }
                    return Some(changed);
                }
                Message::Themes if picker.at_root() => {
                    picker.focus(message)?;
                    picker.show(appearance::Panel::Themes);
                    return Some(changed);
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
                    return Some(changed);
                }
                Message::ThemeValue(index) => {
                    match self.theme.as_mut()?.choose(picker.option()?, index) {
                        Ok(()) => {
                            picker.back();
                        }
                        Err(error) => {
                            retroflux_core::log!("Could not apply theme setting: {error}");
                            return None;
                        }
                    }
                    return Some(changed);
                }
                _ => return None,
            }
        }
        match message {
            Message::Settings => self.open_settings(),
            Message::Licenses
            | Message::License(_)
            | Message::NoticeBody
            | Message::OpenSource
            | Message::AppTab(_)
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
            | Message::Arrange(_) => return None,
            Message::Actions => {
                if self.game_selected() || self.stock_demo_game() {
                    if let Some(browser) = &mut self.browser {
                        browser.cancel_group_jump();
                    }
                    self.actions = Some(Actions {
                        cursor: ListState::default(),
                        rows: Vec::new(),
                        panel: ActionPanel::Root,
                        target: self
                            .browser
                            .as_ref()
                            .and_then(action_target)
                            .map(Path::to_owned),
                    });
                } else {
                    return None;
                }
            }
            Message::Demo(index) if self.stock_demo_game() && index < demo::GAME_COUNT => {
                self.open_demo(index)
            }
            Message::Details if self.stock_demo_game() => {
                self.open_demo(self.demo_index(self.system?))
            }
            Message::PlayDetails | Message::Demo(_) => return None,
            Message::Details | Message::StartFresh => {
                if !self.game_selected() {
                    return None;
                }
                let browser = self.browser.as_mut()?;
                return Some(Applied {
                    launch: browser
                        .open(browser.index(), self.play && message == Message::StartFresh),
                });
            }
            Message::SystemPage(forward) => {
                if !self.move_grid(systems::page(forward), false)? {
                    return None;
                }
            }
            Message::PendingRow => return None,
            Message::Browse(index) => {
                let browser = self.browser.as_mut()?;
                browser.listing().get(index)?;
                return Some(Applied {
                    launch: browser.open(index, self.play),
                });
            }
            Message::Retry => self.browser.as_mut()?.reload(),
            Message::Open(system) if system < SYSTEMS.len() => self.select_demo(system),
            Message::Favorite(system, index)
                if system < SYSTEMS.len() && index < demo::GAME_COUNT =>
            {
                self.favorite_demo(system, index)
            }
            Message::Open(_) | Message::Favorite(..) => return None,
            Message::ToggleFavorite if self.stock_demo_game() => {
                self.favorite_demo(self.system?, self.demo_index(self.system?))
            }
            Message::ToggleFavorite => {
                let browser = self.browser.as_mut()?;
                browser.favorite_selected()?;
                browser.toggle_favorite();
            }
            Message::Sizes => {
                let percent = self.percent();
                self.sizes = Some((ListState::new(usize::from((percent - 75) / 5)), percent));
            }
            Message::Zoom(percent) => {
                let percent = percent.clamp(75, 125) / 5 * 5;
                let before = self.percent();
                let closing = self.sizes.take().is_some() || closing_actions;
                if let Some(browser) = &mut self.browser {
                    // Even an unchanged choice can retry a failed preference write.
                    let notice = browser.notice();
                    browser.set_zoom(percent);
                    if !closing && before == percent && notice == browser.notice() {
                        return None;
                    }
                } else if closing || before != percent {
                    self.demo_zoom = Some(percent);
                } else {
                    return None;
                }
            }
            Message::Back => {
                if self.sizes.take().is_some() {
                    return Some(changed);
                }
                if let Some(picker) = &mut self.picker {
                    if !picker.back() {
                        self.picker = None;
                    }
                    return Some(changed);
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
            Message::UseSaves => return None,
            Message::Confirm | Message::Fresh => {
                unreachable!("the host resolves confirm to a row action")
            }
        }
        Some(changed)
    }

    fn showing_details(&self) -> bool {
        self.demo_details.is_some() || self.browser.as_ref().is_some_and(|b| b.details().is_some())
    }

    pub(super) fn start_button(&self) -> Message {
        if matches!(self.actions.as_ref().map(|a| &a.panel), Some(ActionPanel::Organize(panel)) if panel.searching())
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
        self.present_library();
        self.layout_current(ui, viewport)
    }

    // A launch transition can borrow a frame without reactivating the library.
    pub(super) fn layout_current(&mut self, ui: &mut Ui, viewport: Viewport) -> Frame<Message> {
        self.clock = None; // Custom themes schedule their own ticks.
        let mut frame = self.layout_frame(ui, viewport);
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

        self.transition_view(Action::LaidOut);
        frame
    }

    fn layout_frame(&mut self, ui: &mut Ui, viewport: Viewport) -> Frame<Message> {
        self.visible_rows.clear();
        self.grid = None;
        if self.overlay() != Overlay::Settings
            && let Some(mut theme) = self.theme.take()
        {
            let themed = theme.layout(self, ui, viewport);
            self.theme = Some(theme);
            if let Some(frame) = themed {
                return frame;
            }
            // A rejected primary may have reported rows before falling back.
            self.visible_rows.clear();
        }
        let image = self.browser.as_ref().and_then(Browser::selected_artwork);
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
        let clock = crate::ui::clock(&mut self.clock);
        // The temporary device overlay occupies the clock and battery area.
        let header = if self.device_notice.is_some() || self.power.warning.is_some() {
            Header::default()
        } else {
            crate::ui::status(self.power.battery, &clock)
        };
        if self.starting() {
            screen.message("Loading library…");
        } else if let Some(dialog) = &mut self.dialog {
            screen.header(Header {
                title: dialog.title,
                context: "Retroflux",
                icon: Icon::Info,
                ..header
            });
            screen.footer(&dialog.message, [Hint::new("B", "Back", Message::Back)]);
            let count = 1 + usize::from(dialog.consent.is_some());
            screen.list(&mut dialog.cursor, count, |row| match row {
                0 => CleanRow::new("Back", Message::Back).icon(Icon::Back),
                _ => CleanRow::new("Use These Saves", Message::UseSaves).icon(Icon::Play),
            });
        } else if let Some(licenses) = self
            .picker
            .as_mut()
            .and_then(|picker| picker.licenses.as_mut())
        {
            licenses.draw(&mut screen, header, self.open_links);
        } else if let Some(picker) = &mut self.picker {
            screen.header(Header {
                title: "App settings",
                context: "Retroflux",
                icon: Icon::Layers,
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
            self.grid = self.browser_view.draw(
                &mut screen,
                browser,
                self.play,
                header,
                image,
                &mut self.visible_rows,
            );
            if let Some(game) = browser.details() {
                panels::details(&mut screen, game, self.play);
            } else if let Some(actions) = &mut self.actions {
                match &mut actions.panel {
                    ActionPanel::Emulator(panel) => panel.draw(&mut screen),
                    ActionPanel::Organize(panel) => panel.draw(&mut screen, browser.arrangement()),
                    ActionPanel::Root => {
                        let (title, system) = browser_view::action_title(browser);
                        panels::actions(
                            &mut screen,
                            &mut actions.cursor,
                            title,
                            system,
                            &actions.rows,
                        );
                    }
                }
            }
        } else {
            self.draw_demo(&mut screen, header);
        }
        screen.finish()
    }
}

#[cfg(test)]
mod tests;
