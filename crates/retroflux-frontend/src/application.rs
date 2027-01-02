//! One library → game → library lifecycle. The host supplies the selected
//! playback backend, physical size and OS events, never screen layouts.
mod activity;
#[cfg(feature = "playback")]
mod cold;
mod device;
pub use activity::{Activity, WakeSources};
pub use device::{DeviceKey, DeviceResponse};
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use crate::Presentation;
use crate::setup::{Installation, Outcome, Setup};
use retroflux_input::{Button, Pad};
use retroflux_ui::{Frame, Navigation, Press, Ui, Viewport};

use crate::menu::{
    Action as ViewAction, Damage, Menu, Message, MetadataScope, Movement, Surface as Layer,
};
use crate::pause::Key;
use crate::repeat::Held;
use crate::ui;
use crate::{AppResult, Control, Draw, GameScreen, Platform};

/// A backend may still be connecting its worker to the GPU at launch.
pub trait Backend {
    type Control: Control;
    fn screen(&mut self) -> Option<&mut GameScreen<Self::Control>>;
    fn set_active(&mut self, _active: bool) {}
    /// When a held pause-menu control needs another sample, if any.
    fn repeat_deadline(&self) -> Option<Instant> {
        None
    }
    /// Whether the game stopped rather than use another game's saves.
    fn needs_consent(&self) -> bool {
        false
    }
    fn finish(self) -> Result<(), String>;
}

pub struct Launch {
    pub game: retroflux_library::Game,
    pub fresh: bool,
    /// Use saves that belong to another game. Only the player can agree to it.
    pub adopt: bool,
    pub platform: Platform,
}

/// Work that only the host can do. It reports the answer as an [`Event`].
pub enum Request {
    Launch(Launch),
    /// Open a source link supplied by the built-in credits, never game metadata.
    OpenSource(&'static str),
    /// Show the system's folder picker and answer with [`Event::Folder`].
    ChooseFolder,
    /// Ask for ordinary file access to shared storage, then report the current
    /// state with [`Event::StorageAccess`].
    StorageAccess,
    /// Open this folder in the system's file manager. Sent only to hosts that
    /// say they can.
    ShowFolder(std::path::PathBuf),
}

pub enum Event {
    Button(Button, bool),
    First,
    Last,
    Zoom(i8),
    Back,
    Pointer {
        down: bool,
        x: f32,
        y: f32,
    },
    /// The picked folder, None if the player cancelled, or why it can't be used.
    Folder(Result<Option<PathBuf>, String>),
    /// Whether shared storage is usable now. Hosts can report this at any time.
    StorageAccess(bool),
}

// A host can also start a backend directly, without a library launch.
#[derive(Default)]
enum LibrarySession {
    #[default]
    Idle,
    AwaitingFrame {
        cold: bool,
    },
    Playing(Instant),
}

#[derive(Default)]
struct UiScale {
    density_dpi: Option<u32>,
    fixed_base: Option<f32>,
}

impl UiScale {
    // Like RetroArch's Ozone (69a4f0e, gfx_display_get_dpi_scale), combine
    // a display baseline with the player's zoom. Use logical density, not
    // panel inches. The square root splits the difference between fixed-size
    // controls and a fixed fraction of the window.
    fn zoom(&self, (width, height): (u32, u32), percent: u16) -> f32 {
        const REFERENCE_DP: f32 = 640.;
        let base = match (self.fixed_base, self.density_dpi) {
            (Some(base), _) => base,
            (None, Some(dpi)) => {
                let short_dp = width.min(height).max(1) as f32 * 160. / dpi as f32;
                (REFERENCE_DP / short_dp).sqrt().clamp(0.90, 1.16)
            }
            (None, None) => 1.,
        };
        base * (f32::from(percent) / 100.)
    }
}

pub struct Application<B> {
    platform: Platform,
    menu: Menu,
    /// Present when the player, not the host, chooses the library.
    setup: Option<Setup>,
    ui: Ui,
    size: (u32, u32),
    ui_scale: UiScale,
    frame: Option<Frame<Message>>,
    press: Option<(Press<Message>, f32, f32)>,
    keys: device::Keys,
    inactive: bool,
    #[cfg(feature = "playback")]
    doze: Option<activity::Doze>,
    #[cfg(feature = "playback")]
    pause_on_wake: bool,
    held: Option<Held<Button>>,
    wait_release: bool,
    game: Option<B>,
    playback_pending: Arc<AtomicBool>,
    session: LibrarySession,
    system: Option<String>,
    /// Kept to ask about its saves if the launch stops for that.
    launched: Option<retroflux_library::Game>,
}

impl<B: Backend> Application<B> {
    pub fn new(platform: Platform, mut menu: Menu) -> Self {
        menu.open_links = matches!(platform, Platform::Desktop | Platform::Android);
        Self {
            platform,
            menu,
            setup: None,
            ui: ui::new(),
            size: (0, 0),
            ui_scale: UiScale::default(),
            frame: None,
            press: None,
            keys: device::Keys::default(),
            inactive: false,
            #[cfg(feature = "playback")]
            doze: None,
            #[cfg(feature = "playback")]
            pause_on_wake: false,
            held: None,
            wait_release: false,
            game: None,
            playback_pending: Arc::default(),
            session: LibrarySession::Idle,
            system: None,
            launched: None,
        }
    }

    /// Start with the library that the player chose earlier, or ask for one.
    pub fn installed(platform: Platform, installation: Installation) -> Self {
        let (setup, opened) = Setup::new(installation);
        let mut app = Self::new(platform, Menu::default());
        app.setup = Some(setup);
        if let Some(opened) = opened {
            app.open_library(opened);
        }
        app.sync_surface();
        app
    }

    /// Register a nonblocking native event-loop notification. A wake asks
    /// the host to run update, not to draw or to change application state.
    /// The callback must not panic, including during teardown. Installing or
    /// replacing it redirects pending and future device-level notifications.
    pub fn set_waker(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.menu.set_waker(Arc::new(wake));
    }

    /// The same OS notification can carry library replies and playback. Only
    /// playback publishes a frame/status edge, even if the OS merges wakes.
    /// Captures the current transport. Without one, poll `take_playback_notice`.
    pub fn playback_waker(&self) -> impl Fn() + Clone + Send + Sync + 'static + use<B> {
        let pending = self.playback_pending.clone();
        let wake = self.menu.wake.clone();
        move || {
            if !pending.swap(true, Ordering::AcqRel)
                && let Some(wake) = &wake
            {
                wake();
            }
        }
    }

    /// Rearm before inspecting worker status, including on hidden surfaces.
    pub fn take_playback_notice(&self) -> bool {
        self.playback_pending.swap(false, Ordering::AcqRel) && self.playing()
    }

    fn open_library(&mut self, opened: crate::environment::location::Opened) {
        let setup = self.setup.as_ref().expect("a library was chosen in setup");
        self.menu
            .reopen(setup.label(), || opened.menu(setup.data()));
    }

    fn setup_visible(&self) -> bool {
        self.setup.as_ref().is_some_and(Setup::visible)
    }

    /// Emulator policy for the open library. None if it can only be browsed.
    pub fn resolver(&self) -> Option<&crate::emulators::Resolver> {
        self.menu.resolver()
    }

    pub fn game(&mut self) -> Option<&mut B> {
        self.game.as_mut()
    }
    pub fn playing(&self) -> bool {
        self.game.is_some()
    }
    pub fn playable(&self) -> bool {
        !self.playing() && !self.setup_visible() && self.menu.playable()
    }
    pub fn can_go_back(&self) -> bool {
        if self.playing() {
            return true;
        }
        match &self.setup {
            Some(setup) if setup.visible() => setup.can_go_back(),
            _ => self.menu.can_go_back(),
        }
    }

    pub fn start(&mut self, result: Result<B, String>) {
        match result {
            Ok(mut game) => {
                if matches!(self.session, LibrarySession::AwaitingFrame { cold: true })
                    && let Some(screen) = game.screen()
                {
                    // Open Pause before even the first focus update can send Resume.
                    screen.system = self.system.take();
                    screen.accent = self.menu.accent();
                    screen.key(Key::Toggle, false);
                }
                self.keys = device::Keys::default();
                self.menu.device_notice = None;
                self.game = Some(game);
                self.wait_release = true;
                self.held = None;
            }
            Err(error) => {
                self.playback_pending.store(false, Ordering::Release);
                self.session = LibrarySession::Idle;
                self.system = None;
                self.menu.failed(error);
            }
        }
        self.sync_surface();
    }

    /// Call after disconnecting pending host requests, even on an event-loop error.
    /// Keep the first error primary without silently losing a save failure.
    pub fn shutdown(&mut self, result: AppResult<()>) -> AppResult<()> {
        let result: AppResult<()> = match (result, self.finish_backend()) {
            (Err(host), Err(game)) => Err(format!("{host}; closing game: {game}").into()),
            (Ok(()), Err(game)) => Err(game.into()),
            (result, Ok(())) => result,
        };
        match (result, self.menu.shutdown()) {
            (Err(host), Err(error)) => Err(format!("{host}; closing library: {error}").into()),
            (Ok(()), Err(error)) => Err(format!("Closing library: {error}").into()),
            (result, Ok(())) => result,
        }
    }

    pub fn close(&mut self) -> Result<(), String> {
        let result = self.finish_backend();
        self.sync_surface();
        result
    }

    fn finish_backend(&mut self) -> Result<(), String> {
        // Count wall time through the return request, not backend teardown.
        // Like ES-DE 0b2897d FileData::setPlayMetadata, consume the start once.
        let end = Instant::now();
        let session = std::mem::take(&mut self.session);
        self.system = None;
        self.keys = device::Keys::default();
        if let Some(game) = self.game.take() {
            self.menu.device_notice = None;
            let result = game.finish();
            self.playback_pending.store(false, Ordering::Release);
            result?;
            if let LibrarySession::Playing(start) = session {
                self.menu.finished_playing(end.duration_since(start));
            }
        }
        Ok(())
    }

    pub fn finished(&mut self, presenter: Option<&mut impl Presentation>) {
        let game = self.launched.take();
        let cold = matches!(self.session, LibrarySession::AwaitingFrame { cold: true });
        let needs_consent = self.game.as_ref().is_some_and(Backend::needs_consent);
        if let Err(error) = self.finish_backend() {
            match game {
                // Never offer to adopt another game's saves on an unattended boot.
                _ if cold => retroflux_core::log!("Cold resume failed: {error}"),
                Some(game) if needs_consent => self.menu.offer_saves(game),
                _ => self.menu.failed(error),
            }
        }
        if let Some(presenter) = presenter {
            presenter.clear_frame();
        }
        self.sync_surface();
    }

    /// Update the UI animation clock for the current display. Pass None if the
    /// host has no display timing information. This never changes the game clock.
    pub fn set_display_refresh_millihertz(&mut self, rate: Option<u32>) {
        self.menu.cadence = crate::cadence::Cadence::from_millihertz(rate);
    }

    /// At launch, use a host-supplied RETROFLUX_UI_BASE (e.g. an Android
    /// intent extra) or read it from the environment. Never edit UI Size.
    pub fn configure_ui_base(&mut self, launch_value: Option<&str>) {
        let value = launch_value
            .map(std::ffi::OsString::from)
            .or_else(|| std::env::var_os("RETROFLUX_UI_BASE"));
        let base = value
            .as_deref()
            .and_then(std::ffi::OsStr::to_str)
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|p| (75.0..=125.0).contains(p))
            .map(|p| p / 100.);
        if value.is_some() && base.is_none() {
            eprintln!("Ignoring RETROFLUX_UI_BASE: expected a percentage from 75 to 125");
        }
        if self.ui_scale.fixed_base != base {
            self.ui_scale.fixed_base = base;
            self.cancel_pointer();
            self.menu.transition_view(ViewAction::Geometry);
        }
    }

    /// Logical display density (160 dpi = one pixel per dp). Hosts without
    /// this metric default to proportional layout. Redraw after a change.
    pub fn set_display_density_dpi(&mut self, dpi: Option<u32>) {
        let dpi = dpi.filter(|&d| d != 0);
        if self.ui_scale.density_dpi != dpi {
            self.ui_scale.density_dpi = dpi;
            self.cancel_pointer();
            self.menu.transition_view(ViewAction::Geometry);
        }
    }

    pub fn set_resolver(&mut self, resolver: crate::emulators::Resolver) {
        self.menu.set_resolver(resolver);
    }

    /// Report a nonfatal video setup error without implying a game failed.
    pub fn shader_error(&mut self, message: String) {
        self.menu.shader_error(message);
    }

    /// Install before opening settings. Updates replace facts without changing focus.
    pub fn set_device_info(&mut self, info: crate::menu::DeviceInfo) {
        self.menu.set_device_info(info);
        self.menu.repaint();
    }

    pub fn set_battery_reader(
        &mut self,
        read: impl Fn() -> Option<crate::menu::Battery> + Send + Sync + 'static,
    ) {
        self.menu.set_battery_reader(read);
    }

    /// Replace polling with host battery events. Install after set_waker;
    /// only distinct readings wake the owner. Send None on loss of the source.
    pub fn battery_sender(
        &mut self,
    ) -> impl FnMut(Option<crate::menu::Battery>) + Send + 'static + use<B> {
        self.menu.power.sender(self.menu.wake.clone())
    }

    /// Install once before the first frame. On a worker, `None` reads and
    /// `Some(level)` sets an absolute logical level. Return the confirmed
    /// (level, maximum) with 0 <= level <= maximum and maximum > 0, or None
    /// if unavailable. The provider must bound its own I/O.
    pub fn set_brightness_provider(
        &mut self,
        provider: impl Fn(Option<u8>) -> Option<(u8, u8)> + Send + Sync + 'static,
    ) {
        self.menu.set_brightness_provider(provider);
    }

    /// Like set_brightness_provider, but also allow shortcuts in play and Pause.
    /// Install instead of the library-only provider; the first installation wins.
    pub fn set_live_brightness_provider(
        &mut self,
        provider: impl Fn(Option<u8>) -> Option<(u8, u8)> + Send + Sync + 'static,
    ) {
        self.menu.set_live_brightness_provider(provider);
    }

    /// Install once before the first frame. On a worker, `None` reads and
    /// `Some(level)` sets the absolute logical speaker level, even when muted.
    /// Return `Some((confirmed_level, positive_max, output_muted))` with level
    /// at most the maximum, or `None` if unavailable. Mute is read-only.
    /// The provider must bound its own I/O.
    pub fn set_speaker_volume_provider(
        &mut self,
        provider: impl Fn(Option<u8>) -> Option<(u8, u8, bool)> + Send + Sync + 'static,
    ) {
        self.menu.set_speaker_volume_provider(provider);
    }

    /// Like set_speaker_volume_provider, but also allow adjustments with
    /// the game audio device open. Only install for a route-aware provider.
    pub fn set_live_speaker_volume_provider(
        &mut self,
        provider: impl Fn(Option<u8>) -> Option<(u8, u8, bool)> + Send + Sync + 'static,
    ) {
        self.menu.set_live_speaker_volume_provider(provider);
    }

    /// Drop menu media work and release its audio device while hidden.
    /// On return, rebuild even if no user input has arrived.
    pub fn set_menu_active(&mut self, active: bool) -> bool {
        let resumed = self.menu.set_active(active) && active;
        if resumed && let Some(setup) = &mut self.setup {
            setup.refresh_home();
        }
        resumed
    }

    pub fn reset_input(&mut self) {
        self.keys = device::Keys::default();
        self.held = None;
        self.cancel_pointer();
    }

    pub fn cancel_pointer(&mut self) {
        self.press = None;
        if let Some(screen) = self.game().and_then(Backend::screen) {
            screen.cancel_pointer();
        }
    }

    pub fn reset_graphics(&mut self) {
        self.menu.transition_view(ViewAction::Geometry);
        if let Some(screen) = self.game().and_then(Backend::screen) {
            screen.reset_graphics();
        }
    }

    /// Display a host warning without changing input, playback or sleep readiness.
    pub fn warn_low_battery(&mut self, percent: u8, shutdown_pending: bool) {
        let text = if shutdown_pending {
            format!("Battery {percent}%. Plug in now to avoid shutdown.")
        } else {
            format!("Low battery: {percent}%. Plug in.")
        };
        self.menu.power.warning = Some((text, Instant::now() + Duration::from_secs(4)));
        self.menu.repaint();
    }

    /// Authorize lookups for the selected game and adjacent rows only.
    /// Embedded previews and headless tools stay local by default. After
    /// enabling library-wide acquisition this only changes foreground
    /// priority; it does not revoke the existing library grant.
    pub fn enable_automatic_metadata(&mut self) {
        self.menu
            .transition_view(ViewAction::Authorize(MetadataScope::Nearby));
    }

    /// Authorize lookups for visible games and a background pass over the
    /// library. This can send system IDs and filename stems to Retroflux DB.
    pub fn enable_library_metadata(&mut self) {
        self.menu
            .transition_view(ViewAction::Authorize(MetadataScope::Library));
    }

    // Derive coverage at session/setup boundaries, never from the fact that
    // a host requested a frame (the launch portal also paints the library).
    fn sync_surface(&mut self) -> Damage {
        let surface = if self.playing() || !matches!(self.session, LibrarySession::Idle) {
            Layer::Game
        } else if self.setup_visible() {
            Layer::Setup
        } else {
            Layer::Library
        };
        self.menu.transition_view(ViewAction::Surface(surface))
    }

    fn discard_stale_targets(&mut self) {
        if self.menu.damage() == Damage::Targets {
            self.frame = None;
            self.press = None;
        }
    }

    fn layout(&mut self) {
        self.discard_stale_targets();
        if self.menu.damage() == Damage::None && self.frame.is_some() {
            return;
        }
        let zoom = self.ui_scale.zoom(self.size, self.menu.layout_percent());
        self.frame = Viewport::new(self.size.0, self.size.1, 480.0, zoom).map(|viewport| {
            match &mut self.setup {
                Some(setup) if setup.visible() => {
                    let clock = ui::clock(&mut self.menu.clock);
                    let header = ui::status(self.menu.power.battery, &clock);
                    let frame = setup.layout(&mut self.ui, viewport, self.menu.accent(), header);
                    self.menu.transition_view(ViewAction::LaidOut);
                    frame
                }
                _ => self.menu.layout_current(&mut self.ui, viewport),
            }
        });
    }

    /// Seed the compositor before lending the window to the session thread.
    /// Waiting for the first presentation would flash an uncovered game frame.
    #[cfg(all(target_os = "linux", feature = "gpu", feature = "playback"))]
    pub fn prepare_native_launch(
        &mut self,
        display: &mut crate::playback::NativeDisplay,
        size: (u32, u32),
    ) {
        if !matches!(self.session, LibrarySession::AwaitingFrame { cold: false })
            || self.menu.transition() == retroflux_ui::clean::Transition::Instant
        {
            return;
        }
        if self.size != size {
            self.size = size;
            self.menu.transition_view(ViewAction::Geometry);
        }
        self.layout();
        if let Some(frame) = &self.frame {
            display.cover(size, &mut self.ui, frame);
        }
    }

    pub fn draw(
        &mut self,
        presenter: &mut impl Presentation,
        size: (u32, u32),
        before_present: impl FnOnce(),
    ) -> AppResult<Draw> {
        if size != self.size {
            self.size = size;
            self.menu.transition_view(ViewAction::Geometry);
        }
        self.discard_stale_targets();
        if let Some(game) = self.game.as_mut() {
            let Some(screen) = game.screen() else {
                return Ok(Draw::default());
            };
            let now = Instant::now();
            if matches!(self.session, LibrarySession::AwaitingFrame { cold: false }) {
                screen
                    .portal
                    .configure(presenter.game_transition(self.menu.transition()));
                if let Some(name) = self.system.take() {
                    screen.system = Some(name);
                }
                screen.accent = self.menu.accent();
            }
            screen.set_zoom(self.ui_scale.zoom(size, self.menu.percent()));
            screen.cadence = self.menu.cadence;
            screen.set_device_notice(self.menu.device_label().map(|(text, _)| text));
            screen.prepare(presenter, now, Some(&mut self.menu.power));
            let draw = screen.draw_with_library(presenter, size, before_present, now, || {
                let frame = self.frame.get_or_insert_with(|| {
                    let zoom = self.ui_scale.zoom(size, self.menu.layout_percent());
                    let viewport = Viewport::new(size.0, size.1, 480., zoom)
                        .expect("nonempty portal viewport");
                    self.menu.layout_current(&mut self.ui, viewport)
                });
                (&mut self.ui, &*frame)
            })?;
            if !screen.portal.busy() && !screen.portal.waiting() {
                self.frame = None;
            }
            if matches!(self.session, LibrarySession::AwaitingFrame { .. })
                && (draw.presented.is_some() || presenter.direct_frame())
            {
                self.session = LibrarySession::Playing(Instant::now());
                self.menu.played();
            }
            return Ok(draw);
        }
        self.layout();
        let Some(frame) = &self.frame else {
            return Ok(Draw::default());
        };
        let retry = presenter.draw_ui(size, &mut self.ui, frame, None, before_present)?;
        Ok(Draw {
            retry,
            presented: None,
        })
    }

    /// Both sampled and event-driven controllers use the same priority,
    /// release barrier and repeat cadence in the library.
    pub fn poll(&mut self, now: Instant, pad: Pad) -> Option<Event> {
        if self.playing() {
            return None;
        }
        if self.wait_release {
            self.wait_release = pad.buttons.iter().any(|&pressed| pressed);
            return None;
        }
        use Button::*;
        let Some(button) = [Up, Down, Left, Right, L, R, L2, R2, A, X, Y, B, Start]
            .into_iter()
            .find(|&b| pad.buttons[b as usize])
        else {
            self.held = None;
            return None;
        };
        let repeat = crate::repeat::sample(&mut self.held, button, activity::repeats(button), now)?;
        Some(Event::Button(button, repeat))
    }

    fn navigate(&mut self, movement: Movement, repeat: bool) -> Option<Request> {
        self.layout();
        match &mut self.setup {
            Some(setup) if setup.visible() => {
                if setup.navigate(movement, repeat) {
                    self.menu.transition_view(ViewAction::Input);
                }
            }
            _ => {
                self.menu.navigate(movement, repeat);
            }
        }
        None
    }

    /// Finish a setup step, whichever input or host answer caused it.
    fn set_up(&mut self, step: impl FnOnce(&mut Setup) -> Outcome) -> Option<Request> {
        let request = match step(self.setup.as_mut()?) {
            Outcome::Ignored => return None,
            Outcome::None | Outcome::Close => None,
            Outcome::Request(request) => Some(request),
            Outcome::Open(opened) => {
                self.open_library(*opened);
                None
            }
        };
        if self.sync_surface() == Damage::None {
            // A new setup page can replace every target on the same surface.
            self.menu.transition_view(ViewAction::Input);
        }
        request
    }

    pub fn input(&mut self, event: Event) -> Option<Request> {
        let event = match event {
            Event::Folder(picked) => return self.set_up(|setup| setup.folder(picked)),
            Event::StorageAccess(granted) => {
                return self.set_up(|setup| setup.access(granted));
            }
            event => event,
        };
        let setup = self.setup_visible();
        if let Some(game) = self.game() {
            let screen = game.screen()?;
            match event {
                Event::Pointer { down, x, y } => screen.pointer(down, x, y),
                Event::Back => screen.key(
                    if screen.menu_open() {
                        Key::Back
                    } else {
                        Key::Toggle
                    },
                    false,
                ),
                _ => (),
            }
            return None;
        }
        use Button::*;
        let mut message = match event {
            Event::First => return self.navigate(Movement::List(Navigation::First), false),
            Event::Last => return self.navigate(Movement::List(Navigation::Last), false),
            Event::Back => Message::Back,
            Event::Zoom(0) => Message::Zoom(100),
            Event::Zoom(step) => {
                Message::Zoom(self.menu.percent().saturating_add_signed(step.into()))
            }
            Event::Pointer { down, x, y } => {
                self.discard_stale_targets();
                let frame = self.frame.as_ref()?;
                if down {
                    self.press = frame.press(x, y).map(|press| (press, x, y));
                    return None;
                }
                let (press, start_x, start_y) = self.press.take()?;
                let dx = (start_x - x).abs();
                let dy = (start_y - y).abs();
                // Separate drags from taps even within a tall row (RetroArch
                // 69a4f0e menu_driver.c:6237-6312), using Pause's pixel threshold.
                if dx.max(dy) >= 40. {
                    if !setup && dy > dx {
                        self.menu.swipe(start_y > y);
                    }
                    return None;
                }
                press.release(frame, x, y)?
            }
            Event::Folder(_) | Event::StorageAccess(_) => return None,
            Event::Button(button, repeat) => match button {
                Up => return self.navigate(Movement::List(Navigation::Up), repeat),
                Down => return self.navigate(Movement::List(Navigation::Down), repeat),
                Left => return self.navigate(Movement::Left, repeat),
                L2 => return self.navigate(Movement::List(Navigation::PageUp), repeat),
                Right => return self.navigate(Movement::Right, repeat),
                R2 => return self.navigate(Movement::List(Navigation::PageDown), repeat),
                L => return self.navigate(Movement::PreviousGroup, repeat),
                R => return self.navigate(Movement::NextGroup, repeat),
                _ if repeat => return None,
                A => Message::Confirm,
                B => Message::Back,
                X | Y | Start if setup => return None,
                X if self.menu.playable() => Message::Fresh,
                X => Message::AppDefault,
                Y => Message::Actions,
                Start => self.menu.start_button(),
                _ => return None,
            },
        };
        let fresh = message == Message::Fresh;
        if matches!(message, Message::Confirm | Message::Fresh) {
            self.layout();
            message = *self.frame.as_ref()?.confirm()?;
        }
        if setup {
            return match message {
                Message::Setup(action) => self.set_up(|setup| setup.apply(action)),
                Message::Back => self.set_up(Setup::back),
                _ => None,
            };
        }
        if message == Message::OpenSource {
            return self.menu.source_link().map(Request::OpenSource);
        }
        let game = self.menu.apply(message);
        if message == Message::LibraryFolder
            && let Some(setup) = &mut self.setup
        {
            setup.show();
            self.sync_surface();
        }
        let game = game?;
        self.begin_launch(&game, false);
        Some(Request::Launch(Launch {
            game,
            // Another game's states can't be resumed, only its battery saves.
            fresh: fresh || matches!(message, Message::StartFresh | Message::UseSaves),
            adopt: message == Message::UseSaves,
            platform: self.platform,
        }))
    }

    fn begin_launch(&mut self, game: &retroflux_library::Game, cold: bool) {
        self.system = Some(game.system.name.clone());
        self.session = LibrarySession::AwaitingFrame { cold };
        self.launched = Some(game.clone());
    }
}
