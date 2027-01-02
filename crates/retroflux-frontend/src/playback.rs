//! Libretro playback for event-driven hosts. No window or OS
//! handles cross this boundary; the host provides storage and a wake callback.
mod plan;
pub use plan::LaunchPlan;
mod worker;
pub(crate) use worker::Checkpoint;
#[cfg(all(target_os = "linux", feature = "gpu"))]
pub use worker::native::NativeDisplay;
pub use worker::{content_id, restore_ram};

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Instant;

use crate::pad::{self, Input, MenuPad};
use crate::{Backend, Control, GameScreen, Launch, Status};
use retroflux_input::{PLAYERS, Pad};
use retroflux_libretro::LibretroCore;
use retroflux_runtime::{GameFiles, SaveFolders};
use retroflux_video::FrameReceiver;
use worker::{Command, Playback};

// Games may coexist, but no navigation stream may be opening or live while
// a game owns audio. Only the playback worker waits for menu teardown.
#[cfg(feature = "theme-sounds")]
pub(crate) static AUDIO_DEVICE: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[cfg(feature = "theme-sounds")]
pub(crate) fn game_audio(
    device: &std::sync::RwLock<()>,
) -> Option<std::sync::RwLockReadGuard<'_, ()>> {
    use std::time::Duration;

    let deadline = Instant::now() + Duration::from_millis(100);
    loop {
        if let Ok(guard) = device.try_read() {
            return Some(guard);
        }
        if Instant::now() >= deadline {
            return None; // Continue muted; the next resume can retry.
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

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

#[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
pub type GpuContext = (wgpu::Device, wgpu::Queue, wgpu::TextureFormat);

/// Host resources for one library launch. Managed installs keep core-owned
/// firmware beside their saves; libraries have a BIOS folder for it.
pub struct Resources {
    folders: SaveFolders,
    system: PathBuf,
    /// The core that identifies saved options, unless the app installed it.
    library: Option<PathBuf>,
    /// Names the emulator's states. Defaults to the core's own name.
    emulator: Option<String>,
    prefer_rgb565: bool,
    resume_paused: bool,
    #[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
    gpu: Option<Box<dyn FnOnce() -> Result<GpuContext, String> + Send>>,
    #[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
    require_gpu: bool,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    native: Option<worker::native::Changes>,
}

impl From<&Path> for Resources {
    fn from(root: &Path) -> Self {
        Self::new(SaveFolders::within(root), root.join("Libretro/system"))
    }
}

impl From<&PathBuf> for Resources {
    fn from(root: &PathBuf) -> Self {
        root.as_path().into()
    }
}

impl From<&crate::emulators::SelectedCore> for Resources {
    fn from(core: &crate::emulators::SelectedCore) -> Self {
        let storage = &core.storage;
        Self {
            library: storage.by_path.then(|| core.path().to_owned()),
            emulator: Some(core.name.clone()),
            ..Self::new(storage.folders.clone(), storage.system.clone())
        }
    }
}

impl Resources {
    /// Retain software RGB565 submissions in their original format instead of
    /// eagerly expanding to RGBA. Other inputs and hardware transfers are unchanged.
    pub fn prefer_rgb565(mut self) -> Self {
        self.prefer_rgb565 = true;
        self
    }

    fn new(folders: SaveFolders, system: PathBuf) -> Self {
        Self {
            folders,
            system,
            library: None,
            emulator: None,
            prefer_rgb565: false,
            resume_paused: false,
            #[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
            gpu: None,
            #[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
            require_gpu: false,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            native: None,
        }
    }

    /// Saves are named after the game's place in the library, like its media.
    fn files(&self, game: &retroflux_library::Game, core: &str) -> std::io::Result<GameFiles> {
        let relative = game
            .path
            .strip_prefix(&game.system.root)
            .ok()
            .or(game.path.file_name().map(Path::new))
            .unwrap_or(&game.path);
        let stem = retroflux_library::content_stem(&game.path).unwrap_or_default();
        let fallback;
        let emulator = match &self.emulator {
            Some(id) => id,
            None => {
                fallback = core.replace(['/', '\\', ':'], "_");
                &fallback
            }
        };
        let name = relative.with_file_name(stem);
        self.folders.game(Some(&game.system.id), &name, emulator)
    }
}

#[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
impl Resources {
    pub fn with_gpu(self, context: GpuContext) -> Self {
        self.with_gpu_fallback(move || Ok(context))
    }

    /// Request the display GPU only for hardware sessions without a native surface.
    /// Incompatible hardware can still use CPU readback.
    /// The host must cancel any outstanding request before joining the game.
    pub fn with_gpu_fallback(
        mut self,
        request: impl FnOnce() -> Result<GpuContext, String> + Send + 'static,
    ) -> Self {
        self.gpu = Some(Box::new(request));
        self.require_gpu = false;
        self
    }

    /// Require GPU transfer instead of falling back to CPU readback.
    pub fn require_gpu(self, context: GpuContext) -> Self {
        let mut resources = self.with_gpu(context);
        resources.require_gpu = true;
        resources
    }

    /// Pair a session requesting a dedicated native surface with its UI.
    #[cfg(target_os = "linux")]
    pub fn with_native(mut self, display: &NativeDisplay) -> Self {
        self.native = Some(display.changes.clone());
        self
    }
}

pub struct Game {
    pub(crate) keys: Pad,
    screen: GameScreen<PlaybackControl>,
}

impl Game {
    /// Low-level entry for independently provisioned test fixtures. Interactive
    /// hosts use `Resolver::plan` to bind the core and storage to the request.
    /// Playback errors are returned by `Backend::finish`.
    /// Open audio on the worker. Menu pauses retain healthy streams; loss
    /// of focus and shutdown release them. Returning `None` continues muted
    /// until the next resume.
    pub fn start_libretro_with_audio(
        launch: Launch,
        resources: impl Into<Resources>,
        open: impl FnOnce() -> Result<LibretroCore, String> + Send + 'static,
        wake: impl Fn() + Send + 'static,
        audio: impl Fn(retroflux_core::AvInfo, u8) -> Option<retroflux_audio::Sound> + Send + 'static,
    ) -> Result<Self, String> {
        let (platform, title) = (launch.platform, launch.game.name.clone());
        let (player, frames) =
            Playback::start_libretro(launch, resources.into(), open, wake, audio)
                .map_err(|e| e.to_string())?;
        Ok(Self::new(platform, title, player, frames))
    }

    pub(crate) fn resume_receipt(&self) -> impl FnOnce() -> bool + use<> {
        self.screen.control.player.resume_receipt()
    }

    fn new(
        platform: crate::Platform,
        title: String,
        player: Playback,
        frames: FrameReceiver,
    ) -> Self {
        let (pad, inputs) = pad::channel();
        let control = PlaybackControl {
            player,
            pad,
            inputs,
            state: Default::default(),
        };
        Self {
            keys: Pad::default(),
            screen: GameScreen::new(platform, title, frames, None, control),
        }
    }

    /// Schedule the latest native overlay or resize, including during pause.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn redraw_native(&self) {
        self.screen.control.player.redraw_native();
    }

    /// Video can be presented behind the library before controls are live.
    pub fn transitioning(&self) -> bool {
        self.screen.portal.busy()
    }

    pub(crate) fn resume_pending(&self) -> bool {
        self.screen.resume_pending()
    }

    pub fn menu_open(&self) -> bool {
        self.screen.menu_open()
    }

    pub fn menu_key(&mut self, key: crate::pause::Key) {
        self.screen.key(key, false);
    }

    /// Host hotkeys use the same transport and pause state as menu actions.
    pub fn shortcut(&mut self, command: crate::Command) {
        if (self.menu_open() || self.screen.portal.busy())
            && !matches!(
                command,
                crate::Command::Quit | crate::Command::HoldFast(false)
            )
        {
            return;
        }
        if command.is_reset() && !self.screen.confirm_reset(Instant::now()) {
            return;
        }
        self.screen.control.command(command);
    }

    pub fn set_active(&mut self, active: bool) {
        if !active {
            self.keys = Pad::default();
            self.screen.portal.interrupt(&mut self.screen.control);
            self.screen.cancel_pointer();
            self.screen.cancel_reset();
        }
        let control = &mut self.screen.control;
        control.state.active = active;
        control.sync();
    }

    /// Warm doze opens Pause while active. After Suspend the same menu
    /// transition sends no transport command. Keep any existing pause page.
    pub(crate) fn checkpoint(&mut self, kind: Checkpoint) -> Receiver<Result<(), String>> {
        self.keys = Pad::default();
        if !self.menu_open() {
            self.menu_key(crate::pause::Key::Toggle);
        }
        let control = &mut self.screen.control;
        control.pad.reset();
        while control.inputs.try_recv().is_ok() {}
        control.player.checkpoint(kind)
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
        if self.screen.portal.busy() {
            self.screen.control.pad.suppress(&pads[0]);
            return false;
        }
        let paused = self.screen.menu_open();
        if paused {
            self.keys = Pad::default();
        } else {
            for (down, key) in pads[0].buttons.iter_mut().zip(self.keys.buttons) {
                *down |= key;
            }
        }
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
}

impl Backend for Game {
    fn repeat_deadline(&self) -> Option<Instant> {
        self.screen.control.pad.deadline()
    }
    fn set_active(&mut self, active: bool) {
        Game::set_active(self, active);
    }
    type Control = PlaybackControl;
    fn screen(&mut self) -> Option<&mut GameScreen<PlaybackControl>> {
        Some(&mut self.screen)
    }
    fn needs_consent(&self) -> bool {
        self.screen.control.player.needs_consent()
    }
    fn finish(self) -> Result<(), String> {
        self.screen.control.player.join()
    }
}

pub struct PlaybackControl {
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
        // Quit goes directly to Stop. A synthetic Suspend here would publish
        // the exit battery image as a pause checkpoint before teardown.
        if self.stopping {
            self.phase = Phase::Inactive;
            return None;
        }
        let next = if !self.active {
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

impl PlaybackControl {
    fn sync(&mut self) {
        if let Some(change) = self.state.transition() {
            self.player.send(change);
        }
    }
}

impl Control for PlaybackControl {
    fn command(&mut self, command: crate::Command) {
        if command == crate::Command::Quit {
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
        if let Some(settings) = &status.settings
            && self.pad.shortcuts != settings.front.shortcuts
        {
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
