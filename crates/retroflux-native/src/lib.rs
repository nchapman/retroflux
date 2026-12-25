//! Native playback sessions for the Retroflux application. No window or OS
//! handles cross this boundary; the host provides storage and a wake callback.
#![forbid(unsafe_code)]
mod playback;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use playback::{Cartridge, Command, Playback};
use retroflux_frontend::pad::{self, Input, MenuPad};
use retroflux_frontend::{Backend, Control, GameScreen, Launch, Status};
use retroflux_input::{PLAYERS, Pad};
use retroflux_video::FrameReceiver;

pub use playback::EXTENSIONS;

/// Share a monotonic timeline between the window and playback threads.
/// Use fixed stage names so timing logs never need game titles or paths.
pub fn log_launch(stage: &'static str) {
    use std::io::Write;
    use std::sync::LazyLock;

    static START: LazyLock<Option<Instant>> = LazyLock::new(|| {
        (std::env::var("RETROFLUX_LAUNCH_LOG").as_deref() == Ok("1")).then(Instant::now)
    });
    if let Some(start) = *START {
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let _ = writeln!(std::io::stderr(), "Launch {ms:.3} ms: {stage}");
    }
}

/// Resolve the core and validate any in-memory member before opening a window.
/// The launch path remains the settings identity, never the member name.
pub struct PreparedGame {
    platform: retroflux_frontend::Platform,
    title: String,
    cartridge: Cartridge,
}

impl PreparedGame {
    /// Validate declared member size before allocating a cartridge buffer.
    pub fn check_member(name: &str, size: u64) -> std::io::Result<()> {
        Cartridge::check_member(name, size)
    }

    pub fn member_extensions() -> Vec<String> {
        Cartridge::member_extensions()
    }

    pub fn new(
        launch: Launch,
        saves: &Path,
        member: Option<(String, Vec<u8>)>,
    ) -> Result<Self, String> {
        Ok(Self {
            platform: launch.platform,
            title: launch.game.name,
            cartridge: match member {
                Some((name, bytes)) => {
                    Cartridge::from_member(launch.game.path, saves, &name, bytes)?
                }
                None => Cartridge::new(launch.game.path, saves)?,
            },
        })
    }

    #[cfg(feature = "device")]
    pub fn start(self, wake: impl Fn() + Send + 'static, muted: bool) -> Result<Game, String> {
        self.start_with_audio(wake, move |mode, volume| {
            if muted {
                None
            } else {
                playback::open_sound(mode, volume)
            }
        })
    }

    fn start_with_audio(
        self,
        wake: impl Fn() + Send + 'static,
        open: impl Fn(retroflux_core::AvInfo, u8) -> Option<retroflux_audio::Sound> + Send + 'static,
    ) -> Result<Game, String> {
        let (player, frames) =
            Playback::spawn(self.cartridge, wake, open).map_err(|e| e.to_string())?;
        Ok(Game::new(self.platform, self.title, player, frames))
    }
}

pub struct Game {
    screen: GameScreen<NativeControl>,
}

impl Game {
    #[cfg(feature = "device")]
    pub fn start(
        launch: Launch,
        saves: &Path,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        Self::start_with_audio(launch, saves, wake, playback::open_sound)
    }

    /// Offer the window's shared GLES textures to native SDK renderers. The
    /// playback worker owns the provider; pixel-only games use the same channel.
    #[cfg(all(feature = "gles", target_os = "linux"))]
    pub fn start_gles(
        launch: Launch,
        saves: &Path,
        wake: impl Fn() + Send + 'static,
        output: retroflux_libretro::GlesOutput,
    ) -> Result<Self, String> {
        let game = PreparedGame::new(launch, saves, None)?;
        let (player, frames) =
            Playback::spawn_gles(game.cartridge, wake, output).map_err(|e| e.to_string())?;
        Ok(Self::new(game.platform, game.title, player, frames))
    }

    /// Open audio on the playback worker. Menu pauses retain healthy streams;
    /// loss of focus and shutdown release them. Returning `None` continues
    /// muted until the next resume.
    pub fn start_with_audio(
        launch: Launch,
        saves: &Path,
        wake: impl Fn() + Send + 'static,
        open: impl Fn(retroflux_core::AvInfo, u8) -> Option<retroflux_audio::Sound> + Send + 'static,
    ) -> Result<Self, String> {
        PreparedGame::new(launch, saves, None)?.start_with_audio(wake, open)
    }

    /// Open a host-authorized core on its playback thread. As with SDK games,
    /// load and playback errors are returned by `Backend::finish`.
    #[cfg(all(feature = "libretro", target_os = "linux"))]
    pub fn start_libretro(
        launch: Launch,
        saves: &Path,
        open: impl FnOnce() -> Result<retroflux_libretro::LibretroCore, String> + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let (player, frames) = Playback::start_libretro(launch.game.path, saves, open, wake)
            .map_err(|e| e.to_string())?;
        Ok(Self::new(launch.platform, launch.game.name, player, frames))
    }

    fn new(
        platform: retroflux_frontend::Platform,
        title: String,
        player: Playback,
        frames: FrameReceiver,
    ) -> Self {
        if platform == retroflux_frontend::Platform::MiyooMini {
            frames.prefer_rgb565();
        }
        let (pad, inputs) = pad::channel();
        let control = NativeControl {
            player,
            pad,
            inputs,
            state: Default::default(),
        };
        Self {
            screen: GameScreen::new(platform, title, frames, None, control),
        }
    }

    pub fn set_active(&mut self, active: bool) {
        let control = &mut self.screen.control;
        control.state.active = active;
        control.sync();
    }

    pub fn running(&self) -> bool {
        self.screen.control.state.phase == Phase::Playing
    }
    pub fn finished(&self) -> bool {
        self.screen.control.player.finished()
    }

    pub fn pad(&mut self, pad: Pad) -> bool {
        let mut pads = [Pad::default(); PLAYERS];
        pads[0] = pad;
        self.pads(pads)
    }

    /// Publish one coherent sample for every port. Only player one navigates the menu.
    pub fn pads(&mut self, mut pads: [Pad; PLAYERS]) -> bool {
        let paused = self.screen.menu_open();
        let control = &mut self.screen.control;
        if control.pad.sample(&mut pads[0], paused) {
            // Don't coalesce down/up pairs or let a chord enter the game.
            control
                .player
                .send(Command::Pads([Pad::default(); PLAYERS]));
            self.screen.process_input();
            return true;
        }
        if !paused {
            control.player.send(Command::Pads(pads));
        }
        false
    }

    pub fn repeat_deadline(&self) -> Option<Instant> {
        self.screen.control.pad.deadline()
    }
}

impl Backend for Game {
    type Control = NativeControl;
    fn screen(&mut self) -> Option<&mut GameScreen<NativeControl>> {
        Some(&mut self.screen)
    }
    fn finish(self) -> Result<(), String> {
        self.screen.control.player.join()
    }
}

pub struct NativeControl {
    player: Playback,
    pad: MenuPad,
    inputs: Receiver<Input>,
    state: Activity,
}

// Focus and user pause are independent. Restoring a surface must not dismiss
// the menu, and closing the menu while hidden must not reopen the device.
#[derive(Default)]
struct Activity {
    active: bool,
    paused: bool,
    stopping: bool,
    phase: Phase,
}

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Inactive,
    Menu,
    Playing,
}

impl Activity {
    fn transition(&mut self) -> Option<Command> {
        let next = if !self.active || self.stopping {
            Phase::Inactive
        } else if self.paused {
            Phase::Menu
        } else {
            Phase::Playing
        };
        let previous = std::mem::replace(&mut self.phase, next);
        match (previous, &self.phase) {
            (Phase::Playing, Phase::Menu) => Some(Command::Pause),
            (Phase::Playing | Phase::Menu, Phase::Inactive) => Some(Command::Suspend),
            (Phase::Menu | Phase::Inactive, Phase::Playing) => Some(Command::Resume),
            _ => None,
        }
    }
}

impl NativeControl {
    fn sync(&mut self) {
        if let Some(change) = self.state.transition() {
            self.player.send(change);
        }
    }
}

impl Control for NativeControl {
    fn command(&mut self, command: retroflux_frontend::Command) {
        if command == retroflux_frontend::Command::Quit {
            self.state.stopping = true;
            self.sync();
        }
        self.player.command(command);
    }

    fn set_paused(&mut self, paused: bool) {
        if !paused {
            self.pad.resume_from_events();
        }
        self.state.paused = paused;
        self.sync();
    }

    fn status(&mut self) -> Option<Status> {
        let status = self.player.try_status()?;
        if let Some(settings) = &status.settings {
            self.pad.shortcuts = settings.front.shortcuts;
        }
        Some(status)
    }

    fn input(&mut self) -> Option<Input> {
        self.inputs.try_recv().ok()
    }
}

#[test]
fn lifecycle_never_resumes_the_menu_or_a_stopping_game() {
    let mut state = Activity::default();
    assert!(state.transition().is_none());
    state.active = true;
    assert!(matches!(state.transition(), Some(Command::Resume)));
    state.paused = true;
    assert!(matches!(state.transition(), Some(Command::Pause)));
    state.active = false;
    assert!(matches!(state.transition(), Some(Command::Suspend)));
    state.active = true;
    assert!(state.transition().is_none());
    state.paused = false;
    assert!(matches!(state.transition(), Some(Command::Resume)));
    state.active = false;
    assert!(matches!(state.transition(), Some(Command::Suspend)));
    state.stopping = true;
    state.active = true;
    assert!(state.transition().is_none());
}
