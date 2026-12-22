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
            roms: root.join("ROMs"),
            data: root.join(data),
            saves: root.join("Saves/Retroflux"),
        }
    }

    pub fn local(device: D, root: &Path) -> AppResult<Self> {
        let storage = Self::card(device, root);
        std::fs::create_dir_all(storage.roms.join("pulse"))?;
        let pulse = storage.roms.join("pulse/Pulse.pulse");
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
            roms: directory("SDCARD_PATH")?.join("ROMs"),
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
        Ok(Application::new(self.device.platform(), self.menu(extra)?))
    }

    fn menu<'a>(&self, extra: impl IntoIterator<Item = &'a str>) -> AppResult<Menu> {
        if !self.roms.is_dir() {
            return Err("No ROMs directory on SD card".into());
        }
        std::fs::create_dir_all(&self.data)?;
        std::fs::create_dir_all(&self.saves)?;
        let mut extensions = EXTENSIONS.to_vec();
        extensions.extend(extra);
        let mut menu = Menu::with_storage(self.library(), self.data.clone(), true, &extensions);
        menu.load_optional_theme(&self.data.join("Theme"));
        Ok(menu)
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
        self.dirty |= self.app.set_menu_active(self.focused);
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

/// Poll only in isolated smoke/benchmark libraries, after updating and drawing.
/// Confirm at the root is inert until discovery finishes. Once inside the
/// system, wait for its scan without sending another input or launching a game.
pub fn fixture_ready(app: &mut Application<Game>) -> bool {
    if app.can_go_back() {
        return app.playable();
    }
    app.input(Event::Button(Button::A, false));
    false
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
            preview |= matches!(status.slot.preview, Preview::Image(..));
            if status.loaded && preview {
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
    fn handheld_library_accepts_profile_and_explicit_external_formats() -> AppResult<()> {
        use retroflux_frontend::menu::Message;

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

        let root = tempfile::tempdir()?;
        let storage = Storage::card(TestDevice, root.path());
        let system = storage.roms.join("fixtures");
        std::fs::create_dir_all(&system)?;
        let candidates = [
            "gb", "gbc", "pulse", "gba", "nes", "sfc", "smc", "gdi", "zip",
        ];
        for ext in candidates {
            std::fs::write(system.join(format!("{ext}.{ext}")), [])?;
        }
        let mut menu = storage.menu(["gdi"])?;
        let end = Instant::now() + Duration::from_secs(5);
        let wait = |menu: &mut Menu| {
            while menu.loading() {
                assert!(Instant::now() < end);
                menu.update();
                std::thread::yield_now();
            }
        };
        wait(&mut menu);
        assert!(menu.apply(Message::Browse(0)).is_none());
        wait(&mut menu);
        let names: Vec<_> = (0..)
            .map_while(|i| menu.apply(Message::Browse(i)).map(|game| game.name))
            .collect();
        for ext in candidates {
            assert_eq!(
                names.iter().any(|name| name == ext),
                ext == "gdi" || EXTENSIONS.contains(&ext),
                "{ext}"
            );
        }
        for ext in ["gb", "gbc", "pulse"] {
            assert!(EXTENSIONS.contains(&ext), "{ext}");
        }
        #[cfg(any(feature = "nes", feature = "nintendo"))]
        assert!(EXTENSIONS.contains(&"nes"));
        #[cfg(feature = "nintendo")]
        for ext in ["gba", "sfc", "smc"] {
            assert!(EXTENSIONS.contains(&ext), "{ext}");
        }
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
