//! Launch, storage and application lifecycle shared by the SDL2 and SDL 1.2 hosts.
pub use retroflux_frontend::emulators::Mapping;
use retroflux_frontend::emulators::Resolver;
use retroflux_frontend::playback::LaunchPlan;

use std::path::PathBuf;
use std::time::{Duration, Instant};

pub use retroflux_frontend::environment::card::{Profile, Storage};
use retroflux_frontend::playback::{Game, log_launch};
use retroflux_frontend::{
    Activity, AppResult, Application, DeviceKey, DeviceResponse, Draw, Event, Launch, Presentation,
    Request, WakeSources,
};
use retroflux_input::{Button, Pad};

#[path = "../../linux_power.rs"]
mod linux_power;

pub fn lessui<D: Profile>(device: D) -> AppResult<Storage<D>> {
    fn directory(key: &str) -> AppResult<PathBuf> {
        let path = PathBuf::from(std::env::var_os(key).ok_or_else(|| format!("Missing {key}"))?);
        if !path.is_absolute() {
            return Err(format!("Invalid LessUI directory: {key}").into());
        }
        Ok(path)
    }

    Storage::split(
        device,
        &directory("SDCARD_PATH")?,
        &directory("USERDATA_PATH")?,
        &directory("SAVES_PATH")?,
    )
}

pub fn launch_plan<D>(
    storage: &Storage<D>,
    launch: Launch,
    extra: Option<&Mapping>,
) -> Result<LaunchPlan, String> {
    resolver(storage, extra)?.plan(launch)
}

pub fn resolver<D>(storage: &Storage<D>, extra: Option<&Mapping>) -> Result<Resolver, String> {
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(Resolver::beside_executable(
        &executable,
        &storage.roms,
        &storage.saves,
        extra,
    ))
}

fn draw(
    ready: &mut Option<PathBuf>,
    render: impl FnOnce(&mut dyn FnMut()) -> AppResult<Draw>,
) -> AppResult<bool> {
    // Library draws have no game frame timing. Observe the pre-swap callback,
    // but don't signal until the swap and the whole draw have returned.
    let mut presenting = false;
    let result = render(&mut || presenting = true)?;
    if presenting
        && !result.retry
        && let Some(path) = ready.take()
        && let Err(error) = std::fs::write(&path, b"ready\n")
    {
        eprintln!("Cannot write RETROFLUX_READY {}: {error}", path.display());
    }
    Ok(result.retry)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Pad(Pad),
    Device(DeviceKey, bool),
    Menu,
    LibrarySize,
    Quit,
}

/// Smoke and benchmark cards contain one system with one game. Confirm the
/// system once it appears, leaving the game itself for the host input test.
pub fn fixture_ready(app: &mut Application<Game>) -> bool {
    if app.playable() {
        return true;
    }
    if !app.can_go_back() {
        app.input(Event::Button(Button::A, false));
    }
    false
}

pub type Barrier = std::sync::mpsc::Receiver<Result<(), String>>;

pub struct Session<F> {
    pub app: Application<Game>,
    start: F,
    size: (u32, u32),
    ready: Option<PathBuf>,
    pad: Pad,
    focused: bool,
    inhibited: bool,
    sleep_pause: Option<Instant>,
    pub dirty: bool,
}

impl<F: Fn(Launch) -> Result<Game, String>> Session<F> {
    pub fn new(
        mut app: Application<Game>,
        size: (u32, u32),
        ready: Option<PathBuf>,
        start: F,
    ) -> Self {
        app.configure_ui_base(None);
        if cfg!(target_os = "linux") {
            app.set_battery_reader(linux_power::battery);
        }
        Self {
            app,
            start,
            size,
            ready,
            pad: Pad::default(),
            focused: true,
            inhibited: false,
            sleep_pause: None,
            dirty: true,
        }
    }

    /// Returns false when the user asks to leave the library.
    pub fn handle(&mut self, action: Action) -> bool {
        if self.inhibited {
            return true;
        }
        match action {
            Action::Pad(pad) => {
                self.pad = pad;
                self.sample();
            }
            Action::Device(key, down) => match self.app.device_key(key, down) {
                DeviceResponse::Menu => return self.handle(Action::Menu),
                DeviceResponse::Redraw => self.dirty = true,
                DeviceResponse::None => (),
            },
            Action::LibrarySize => {
                self.app.input(Event::Button(Button::Start, false));
                self.dirty = true;
            }
            Action::Menu if self.app.can_go_back() => {
                self.app.input(Event::Back);
                self.dirty = true;
            }
            Action::Menu | Action::Quit => return false,
        }
        true
    }

    fn sample(&mut self) {
        if let Some(game) = self.app.game() {
            self.dirty |= game.pad(self.pad);
        } else if let Some(input) = self.app.poll(Instant::now(), self.pad) {
            if matches!(input, Event::Button(Button::A | Button::X, false)) && self.app.playable() {
                log_launch("library confirm");
            }
            // The card fixes the library, so launching is the only request.
            if let Some(Request::Launch(launch)) = self.app.input(input) {
                log_launch("starting game");
                self.app.start((self.start)(launch));
                if let Some(game) = self.app.game() {
                    log_launch("game attached");
                    game.pad(self.pad);
                }
            }
            self.dirty = true;
        }
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    // SDL can deliver loss and regain in one batch. Forward each edge before
    // the next input event rather than sampling only the final focus state.
    pub fn set_focused(&mut self, focused: bool) {
        if self.focused == focused {
            return;
        }
        self.focused = focused;
        self.sync_activity();
        if !focused && !self.inhibited {
            self.reset();
        }
    }

    fn activity(&self) -> Activity {
        Activity {
            resumed: !self.inhibited,
            ..Activity::window(self.focused, true)
        }
    }

    fn sync_activity(&mut self) {
        let activity = self.activity();
        self.dirty |= self.app.set_activity(activity);
        // On regain the next SDL event may already be a press in this batch.
        if self.app.sample_pad(Instant::now(), activity, false) {
            self.sample();
        }
    }

    pub fn prepare_sleep(&mut self) -> Option<Barrier> {
        if !self.activity().interactive() {
            return None;
        }
        let reply = self.app.prepare_sleep()?;
        self.inhibit();
        Some(reply)
    }

    /// Pause and checkpoint without requiring the audio stream to close.
    pub fn begin_doze(&mut self) -> Option<Barrier> {
        if !self.activity().interactive() {
            return None;
        }
        let reply = self.app.begin_doze()?;
        self.inhibit();
        Some(reply)
    }

    pub fn begin_durable_doze(&mut self) -> Option<(String, Barrier)> {
        if !self.activity().interactive() {
            return None;
        }
        let reply = self.app.begin_durable_doze()?;
        self.inhibit();
        // Checkpoint already opened Pause and cleared queued pad input.
        // Leave that menu on the panel, not the last running game frame.
        if self.app.game().is_some_and(|game| game.menu_open()) {
            self.sleep_pause = Some(Instant::now());
        }
        Some(reply)
    }

    /// After warm success and the host's grace interval, release audio too.
    pub fn deepen_doze(&mut self) -> Option<Barrier> {
        // Do not suspend with a stale game frame still on the panel.
        if !self.inhibited || self.sleep_pause.is_some() {
            return None;
        }
        self.app.deepen_doze()
    }

    /// Confirmed user wake with a drawable display and neutral controls.
    pub fn wake_doze(&mut self) {
        if self.inhibited && self.app.wake_doze(Activity::window(self.focused, true)) {
            self.inhibited = false;
            self.sleep_pause = None;
            self.dirty = true;
        }
    }

    fn inhibit(&mut self) {
        self.inhibited = true;
        self.pad = Pad::default();
    }

    pub fn inhibited(&self) -> bool {
        self.inhibited
    }

    /// The event source has drained transition input and observed neutral.
    pub fn restore(&mut self) {
        self.inhibited = false;
        self.sleep_pause = None;
        self.app.restore(self.activity());
        self.dirty = true;
    }

    pub fn reset(&mut self) {
        self.pad = Pad::default();
        if !self.inhibited {
            self.dirty |= self.app.reset_event_input(Game::pad);
        }
    }

    pub fn update(&mut self, screen: &mut impl Presentation) -> AppResult<u32> {
        self.advance(screen);
        self.render(screen)
    }

    /// Process worker teardown before the host restores the library driver.
    pub fn advance(&mut self, screen: &mut impl Presentation) {
        if self.inhibited {
            return;
        }
        self.dirty |= self.app.take_playback_notice();
        self.dirty |= self.app.finish_if_ready(Some(screen), Game::finished);
        // A launch or teardown can change the activity recipient without a focus event.
        self.sync_activity();
        self.dirty |= self.app.update();
    }

    pub fn render(&mut self, screen: &mut impl Presentation) -> AppResult<u32> {
        self.render_with(|app, size, before| app.draw(screen, size, before))
    }

    pub fn render_with(
        &mut self,
        render: impl FnOnce(&mut Application<Game>, (u32, u32), &mut dyn FnMut()) -> AppResult<Draw>,
    ) -> AppResult<u32> {
        if self.inhibited {
            if let Some(start) = self.sleep_pause {
                let frame = render(&mut self.app, self.size, &mut || {})?;
                if !frame.retry {
                    self.sleep_pause = None;
                    eprintln!("Power: Pause ready before sleep in {:?}", start.elapsed());
                }
            }
            return Ok(self.timeout());
        }
        if self.dirty {
            self.dirty = draw(&mut self.ready, |before| {
                render(&mut self.app, self.size, before)
            })?;
        }
        Ok(self.timeout())
    }

    pub fn timeout(&mut self) -> u32 {
        let now = Instant::now();
        // Even an idle wait is bounded in case a worker or SDL wake fails.
        let delay = self
            .app
            .next_wake(
                now,
                self.activity(),
                WakeSources {
                    retry_draw: self.sleep_pause.is_some() || (self.dirty && !self.inhibited),
                    ..Default::default()
                },
            )
            .map(|due| due.saturating_duration_since(now))
            .unwrap_or(Duration::MAX);
        delay.as_micros().div_ceil(1000).clamp(1, 1000) as u32
    }
}

/// Both hosts run the same save/load assertions after opening Pulse's pause menu.
pub fn verify_state(
    app: &mut Application<Game>,
    end: Instant,
    mut wait: impl FnMut(),
) -> AppResult<()> {
    use retroflux_frontend::{Backend, Command, Control, preview::Preview};
    let screen = app
        .game()
        .and_then(Backend::screen)
        .ok_or("Missing game screen")?;
    if !screen.menu_open() {
        return Err("Pause failed".into());
    }
    screen.control.command(Command::Save);
    screen.control.command(Command::Load);
    let mut preview = false;
    loop {
        if Instant::now() >= end {
            return Err("Pulse state round trip timed out".into());
        }
        // Smoke bypasses Session::advance. Rearm before checking status
        // so even a completion racing this read can wake the next wait.
        app.take_playback_notice();
        let screen = app
            .game()
            .and_then(Backend::screen)
            .ok_or("Missing game screen")?;
        if let Some(status) = screen.control.status() {
            if let Preview::Image(width, height, pixels) = status.slot.preview {
                // The pause menu must not reach the save.
                let matches_bar = |column: usize| {
                    let mut row = [[0u8, 0, 0, 255]; 16];
                    row[column] = [0, 255, 0, 255];
                    let row = row.as_flattened();
                    pixels.chunks_exact(row.len()).all(|y| y == row)
                };
                if (width, height, pixels.len()) != (16, 8, 16 * 8 * 4) || !(0..16).any(matches_bar)
                {
                    return Err("Expected unfiltered Pulse save preview".into());
                }
                preview = true;
            }
            if status.loaded {
                if !preview {
                    return Err("Missing Pulse save preview".into());
                }
                break;
            }
            if status.message.contains("failed") {
                return Err(status.message.into());
            }
        } else {
            wait();
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_round_trip_before_advance_resumes_the_library() -> AppResult<()> {
        use retroflux_frontend::{Platform, menu::Menu};

        let theme = tempfile::tempdir()?;
        std::fs::write(
            theme.path().join("capabilities.xml"),
            "<themeCapabilities/>",
        )?;
        for (platform, size) in [
            (Platform::TrimuiBrick, (1024, 768)),
            (Platform::MiyooMini, (640, 480)),
        ] {
            let mut menu = Menu::new(None, true);
            menu.set_theme(theme.path(), Default::default())?;
            let app = Application::new(platform, menu);
            let mut host = Session::new(app, size, None, |_| unreachable!());

            let mut held = Pad::default();
            held.buttons[Button::Down as usize] = true;
            host.handle(Action::Pad(held));
            host.set_focused(false);
            assert_eq!(host.pad, Pad::default());
            host.dirty = false;
            host.set_focused(true);
            assert!(host.dirty, "resuming suspended theme media needs a repaint");
            assert!(!host.app.set_menu_active(true), "already resumed");
        }
        Ok(())
    }

    #[test]
    fn power_inhibits_input_repeats_and_drawing_across_focus_changes() {
        use retroflux_frontend::{Platform, menu::Menu};
        let app = Application::new(Platform::TrimuiBrick, Menu::new(None, true));
        let mut host = Session::new(app, (640, 480), None, |_| unreachable!());
        let mut held = Pad::default();
        held.buttons[Button::Down as usize] = true;
        host.handle(Action::Pad(held));
        host.prepare_sleep().unwrap().try_recv().unwrap().unwrap();
        host.set_focused(false);
        host.set_focused(true);
        assert!(host.handle(Action::Quit));
        host.handle(Action::Pad(held));
        assert_eq!(host.pad, Pad::default());
        assert_eq!(host.render_with(|_, _, _| unreachable!()).unwrap(), 1000);
        host.set_focused(false);
        host.restore();
        assert!(!host.focused());
        host.set_focused(true);
        assert!(host.dirty);
        assert!(!host.handle(Action::Quit));
    }

    #[test]
    fn doze_blocks_input_and_drawing_until_wake_or_cancellation() {
        use retroflux_frontend::{Platform, menu::Menu};
        let app = Application::new(Platform::Handheld, Menu::default());
        let mut host = Session::new(app, (640, 480), None, |_| unreachable!());
        assert!(host.deepen_doze().is_none());
        host.set_focused(false);
        assert!(host.begin_doze().is_none());
        host.set_focused(true);
        host.begin_doze().unwrap().try_recv().unwrap().unwrap();
        assert!(host.inhibited());
        assert!(host.begin_doze().is_none());
        assert!(host.prepare_sleep().is_none());
        host.set_focused(false);
        host.set_focused(true);
        assert!(host.handle(Action::Quit));
        assert_eq!(host.render_with(|_, _, _| unreachable!()).unwrap(), 1000);
        host.deepen_doze().unwrap().try_recv().unwrap().unwrap();
        assert!(host.deepen_doze().is_none());
        host.wake_doze();
        assert!(!host.inhibited());
        host.begin_doze().unwrap().try_recv().unwrap().unwrap();
        host.restore();
        assert!(host.deepen_doze().is_none());
        assert!(!host.handle(Action::Quit));
    }

    #[test]
    fn ready_follows_the_first_successful_presentation_only() -> AppResult<()> {
        let dir = tempfile::tempdir()?;
        let marker = dir.path().join("ready");
        let mut ready = Some(marker.clone());
        draw(&mut ready, |_| Ok(Draw::default()))?;
        assert!(!marker.exists());
        let retry = draw(&mut ready, |before| {
            before();
            Ok(Draw {
                retry: true,
                ..Draw::default()
            })
        })?;
        assert!(retry);
        assert!(!marker.exists());
        let failed = draw(&mut ready, |before| {
            before();
            Err("failed presentation".into())
        });
        assert!(failed.is_err());
        assert!(!marker.exists());
        let present = |before: &mut dyn FnMut()| {
            before();
            assert!(!marker.exists());
            Ok(Draw::default())
        };
        draw(&mut ready, present)?;
        assert_eq!(std::fs::read(&marker)?, b"ready\n");
        std::fs::remove_file(&marker)?;
        draw(&mut ready, present)?;
        assert!(!marker.exists());
        Ok(())
    }

    #[test]
    fn marker_errors_are_nonfatal_and_not_retried() -> AppResult<()> {
        let dir = tempfile::tempdir()?;
        let mut ready = Some(dir.path().to_owned());
        draw(&mut ready, |before| {
            before();
            Ok(Draw::default())
        })?;
        assert!(ready.is_none());
        Ok(())
    }
}
