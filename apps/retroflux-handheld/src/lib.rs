//! Launch, storage and application lifecycle shared by the SDL2 and SDL 1.2 hosts.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use retroflux_frontend::{
    AppResult, Application, Draw, Event, Launch, Library, Presentation, menu::Menu,
};
use retroflux_input::{Button, Pad};
use retroflux_native::{EXTENSIONS, Game, log_launch};

pub trait Profile: Copy {
    fn data_directory(self) -> &'static str;
    fn platform(self) -> retroflux_frontend::Platform;
}

pub struct Storage<D> {
    pub device: D,
    pub roms: PathBuf,
    pub data: PathBuf,
    pub saves: PathBuf,
}

impl<D: Profile> Storage<D> {
    pub fn card(device: D, root: &Path) -> Self {
        let data = device.data_directory();
        Self {
            device,
            roms: root.join("Roms"),
            data: root.join(data),
            saves: root.join("Saves/Retroflux"),
        }
    }

    pub fn local(device: D, root: &Path) -> AppResult<Self> {
        let storage = Self::card(device, root);
        std::fs::create_dir_all(&storage.roms)?;
        let pulse = storage.roms.join("Pulse.pulse");
        if !pulse.try_exists()? {
            std::fs::write(pulse, [0])?;
        }
        Ok(storage)
    }

    pub fn lessui(device: D) -> AppResult<Self> {
        fn directory(key: &str) -> AppResult<PathBuf> {
            let path =
                PathBuf::from(std::env::var_os(key).ok_or_else(|| format!("Missing {key}"))?);
            if !path.is_absolute() {
                return Err(format!("Invalid LessUI directory: {key}").into());
            }
            Ok(path)
        }
        Ok(Self {
            device,
            roms: directory("SDCARD_PATH")?.join("Roms"),
            data: directory("USERDATA_PATH")?.join("Retroflux"),
            saves: directory("SAVES_PATH")?.join("Retroflux"),
        })
    }

    pub fn library(&self) -> Library {
        let mut library = Library {
            root: self.roms.clone(),
            options: Default::default(),
        };
        // Handhelds cannot switch discs during playback, so keep each one launchable.
        library.options.show_discs = true;
        library
    }

    pub fn application<'a>(
        &self,
        extra: impl IntoIterator<Item = &'a str>,
    ) -> AppResult<Application<Game>> {
        if !self.roms.is_dir() {
            return Err("No Roms directory on SD card".into());
        }
        std::fs::create_dir_all(&self.data)?;
        std::fs::create_dir_all(&self.saves)?;
        let mut extensions = EXTENSIONS.to_vec();
        extensions.extend(extra);
        let menu = Menu::with_storage(self.library(), self.data.clone(), true, &extensions);
        let platform = self.device.platform();
        Ok(Application::new(platform, menu))
    }
}

fn draw(
    ready: &mut Option<PathBuf>,
    render: impl FnOnce(&mut dyn FnMut()) -> AppResult<Draw>,
) -> AppResult<()> {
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
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Pad(Pad),
    Menu,
    LibrarySize,
    Quit,
}

pub struct Session<F> {
    pub app: Application<Game>,
    start: F,
    size: (u32, u32),
    ready: Option<PathBuf>,
    pad: Pad,
    pub focused: bool,
    pub dirty: bool,
}

impl<F: Fn(Launch) -> Result<Game, String>> Session<F> {
    pub fn new(app: Application<Game>, size: (u32, u32), ready: Option<PathBuf>, start: F) -> Self {
        Self {
            app,
            start,
            size,
            ready,
            pad: Pad::default(),
            focused: true,
            dirty: true,
        }
    }

    /// Returns false when the user asks to leave the library.
    pub fn handle(&mut self, action: Action) -> bool {
        match action {
            Action::Pad(pad) => {
                self.pad = pad;
                self.sample();
            }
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
            if let Some(launch) = self.app.input(input) {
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

    pub fn reset(&mut self) {
        self.pad = Pad::default();
        self.app.reset_input();
        self.sample();
    }

    pub fn update(&mut self, screen: &mut impl Presentation) -> AppResult<u32> {
        if let Some(game) = self.app.game() {
            game.set_active(self.focused);
            if game.finished() {
                self.app.finished(Some(screen));
                self.dirty = true;
            }
        }
        let now = Instant::now();
        if self.focused
            && self
                .app
                .game()
                .is_none_or(|game| game.repeat_deadline().is_some_and(|due| due <= now))
        {
            self.sample();
        }
        self.dirty |= self.app.update();
        if self.dirty || self.app.deadline().is_some_and(|due| due <= now) {
            draw(&mut self.ready, |before| {
                self.app.draw(screen, self.size, before)
            })?;
            self.dirty = false;
        }
        let repeat = self.app.game().and_then(|game| game.repeat_deadline());
        // Bound even an idle wait so a failed SDL push or worker panic cannot
        // strand the host. Round up to avoid spinning near a repeat deadline.
        let delay = self
            .app
            .deadline()
            .into_iter()
            .chain(repeat)
            .min()
            .map(|due| due.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::MAX);
        Ok(delay.as_micros().div_ceil(1000).clamp(1, 1000) as u32)
    }
}

/// Both hosts run the same save/load assertions after opening Pulse's pause menu.
pub fn verify_state(game: &mut Game, end: Instant, mut wait: impl FnMut()) -> AppResult<()> {
    use retroflux_frontend::{Backend, Command, Control, preview::Preview};
    let screen = game.screen().ok_or("Missing game screen")?;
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
        if let Some(status) = screen.control.status() {
            if let Preview::Image(width, height, pixels) = status.slot.preview {
                // The paused menu and display effects must not reach the save.
                let matches_bar = |column: usize| {
                    let mut row = [[0u8, 0, 0, 255]; 16];
                    row[column] = [0, 255, 0, 255];
                    let row = row.as_flattened();
                    pixels.chunks_exact(row.len()).all(|y| y == row)
                };
                if (width, height) != (16, 8) || !(0..16).any(matches_bar) {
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
    use retroflux_core::Geometry;
    use retroflux_ui::{Frame, Ui};
    use retroflux_video::{FrameReceiver, Scale, SoftwareVideo};

    #[derive(Clone, Copy)]
    struct TestDevice;
    impl Profile for TestDevice {
        fn data_directory(self) -> &'static str {
            "data"
        }
        fn platform(self) -> retroflux_frontend::Platform {
            retroflux_frontend::Platform::TrimuiBrick
        }
    }

    fn discover(app: &mut Application<Game>, ext: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while !app.playable() {
            assert!(Instant::now() < end, "missing .{ext}");
            app.update();
            std::thread::yield_now();
        }
    }

    #[test]
    fn handheld_library_accepts_profile_and_explicit_external_formats() -> AppResult<()> {
        for ext in [
            "gb",
            "gbc",
            "pulse",
            "gdi",
            #[cfg(any(feature = "nes", feature = "nintendo"))]
            "nes",
            #[cfg(feature = "nintendo")]
            "gba",
            #[cfg(feature = "nintendo")]
            "sfc",
            #[cfg(feature = "nintendo")]
            "smc",
        ] {
            let root = tempfile::tempdir()?;
            let storage = Storage::card(TestDevice, root.path());
            std::fs::create_dir(&storage.roms)?;
            std::fs::write(storage.roms.join(format!("Only.{ext}")), [])?;
            let mut app = storage.application(["gdi"])?;
            discover(&mut app, ext);
        }
        Ok(())
    }

    #[derive(Default)]
    struct Surface {
        library: usize,
        video: usize,
        paused: usize,
    }

    impl Presentation for Surface {
        fn clear_frame(&mut self) {}
        fn set_scale(&mut self, _: Scale) {}
        fn set_scanlines(&mut self, _: bool) -> AppResult<()> {
            Ok(())
        }
        fn set_notification(&mut self, _: Option<&str>) {}
        fn draw_latest(
            &mut self,
            _: (u32, u32),
            frames: &mut FrameReceiver,
            present: impl FnOnce(),
        ) -> AppResult<bool> {
            let Some((video, _)) = frames.latest() else {
                return Ok(false);
            };
            let Some((w, h, pixels)) = video.take_upload()? else {
                return Ok(false);
            };
            assert_eq!((w, h, pixels.len()), (16, 8, 16 * 8 * 4));
            self.video += 1;
            present();
            Ok(true)
        }
        fn draw_ui<M>(
            &mut self,
            _: (u32, u32),
            _: &mut Ui,
            _: &Frame<M>,
            background: Option<(&mut SoftwareVideo, Geometry)>,
            present: impl FnOnce(),
        ) -> AppResult<bool> {
            if let Some((_, geometry)) = background {
                assert_eq!((geometry.width, geometry.height), (16, 8));
                self.paused += 1;
            } else {
                self.library += 1;
            }
            present();
            Ok(false)
        }
    }

    #[test]
    fn session_launches_pulse_and_round_trips_the_paused_frame() -> AppResult<()> {
        let root = tempfile::tempdir()?;
        let storage = Storage::local(TestDevice, root.path())?;
        let mut app = storage.application([])?;
        discover(&mut app, "pulse");
        let (wake, wakes) = std::sync::mpsc::channel();
        let mut session = Session::new(app, (1024, 768), None, |launch| {
            let wake = wake.clone();
            Game::start_with_audio(
                launch,
                &storage.saves,
                move || wake.send(()).unwrap(),
                |_, _| None,
            )
        });
        let mut surface = Surface::default();
        assert!((1..=1000).contains(&session.update(&mut surface)?));
        assert_eq!(surface.library, 1);
        assert!(!session.dirty);
        assert!(session.handle(Action::LibrarySize));
        assert!(!session.app.playable());
        assert!(session.handle(Action::Menu));
        assert!(session.app.playable());

        let mut pad = Pad::default();
        pad.buttons[Button::A as usize] = true;
        assert!(session.handle(Action::Pad(pad)));
        session.focused = false;
        session.reset();
        session.update(&mut surface)?;
        assert!(!session.app.game().unwrap().running());
        session.focused = true;
        session.update(&mut surface)?;
        let game = session.app.game().unwrap();
        assert!(game.running());
        let end = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            verify_state(game, end, || unreachable!())
                .unwrap_err()
                .to_string(),
            "Pause failed"
        );

        // Like the host, redraw on the worker wake after frame publication.
        let next_wake = || {
            // The caller reports which phase timed out at the shared deadline.
            let _ = wakes.recv_timeout(end.saturating_duration_since(Instant::now()));
        };
        while surface.video == 0 {
            assert!(Instant::now() < end, "no Pulse frame presented");
            next_wake();
            session.dirty = true;
            session.update(&mut surface)?;
        }
        assert!(session.handle(Action::Menu));
        session.update(&mut surface)?;
        assert_eq!(surface.paused, 1);
        let game = session.app.game().unwrap();
        assert!(!game.running());
        verify_state(game, end, next_wake)?;
        session.app.close()?;
        assert!(!session.handle(Action::Menu));
        assert!(!session.handle(Action::Quit));
        Ok(())
    }

    #[test]
    fn ready_follows_the_first_successful_presentation_only() -> AppResult<()> {
        let dir = tempfile::tempdir()?;
        let marker = dir.path().join("ready");
        let mut ready = Some(marker.clone());
        draw(&mut ready, |_| Ok(Draw::default()))?;
        assert!(!marker.exists());
        draw(&mut ready, |before| {
            before();
            Ok(Draw {
                retry: true,
                ..Draw::default()
            })
        })?;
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
