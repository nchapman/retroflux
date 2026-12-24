//! Launch settings shared by the CLI (after profile merging) and the launcher.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use clap::ArgMatches;
use retroflux_libretro::{Directories, HardwareApi, parse_option_overrides};
use retroflux_video::Scale;

use crate::{AppResult, controls};

pub const SYSTEM_DIR: &str = ".retroflux/system";
pub const SAVE_DIR: &str = ".retroflux/saves";

#[derive(Debug, PartialEq, Eq)]
pub enum CorePath {
    Single(PathBuf),
    Library(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Windowed,
    Headless,
    ListOptions,
    ListControllers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumePolicy {
    Disabled,
    // Both launcher policies save a new checkpoint on clean exit.
    Fresh,
    Resume,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Recording {
    Record(PathBuf),
    Replay(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoTransfer {
    Auto,
    Cpu,
    Gpu,
    Native,
}

#[derive(Debug)]
pub struct LaunchConfig {
    pub core: CorePath,
    pub content: Option<PathBuf>,
    pub directories: Directories,
    pub mode: Mode,
    pub frames: Option<usize>,
    pub recording: Option<Recording>,
    pub resume: ResumePolicy,
    pub save_ram: bool,
    pub load_state: Option<u8>,
    pub save_state: Option<u8>,
    pub autosave_interval: Option<Duration>,
    pub options: BTreeMap<String, String>,
    pub reset_options: bool,
    pub compatibility_report: bool,
    pub controllers: BTreeMap<u32, u32>,
    pub bindings: controls::Overrides,
    pub gamepads: bool,
    pub game_menu: bool,
    pub fullscreen: bool,
    pub scale: Scale,
    pub shaders: Vec<PathBuf>,
    pub hardware_api: HardwareApi,
    pub transfer: VideoTransfer,
    pub audio: crate::sound::AudioConfig,
}

impl LaunchConfig {
    fn new(core: CorePath, content: Option<PathBuf>) -> Self {
        Self {
            core,
            content,
            directories: Directories {
                system: SYSTEM_DIR.into(),
                save: SAVE_DIR.into(),
            },
            mode: Mode::Windowed,
            frames: None,
            recording: None,
            resume: ResumePolicy::Disabled,
            save_ram: true,
            load_state: None,
            save_state: None,
            autosave_interval: None,
            options: BTreeMap::new(),
            reset_options: false,
            compatibility_report: false,
            controllers: BTreeMap::new(),
            bindings: Default::default(),
            gamepads: true,
            game_menu: false,
            fullscreen: false,
            scale: Scale::Fit,
            shaders: Vec::new(),
            hardware_api: HardwareApi::Auto,
            transfer: VideoTransfer::Auto,
            audio: Default::default(),
        }
    }

    pub fn launcher(core: PathBuf, content: PathBuf, resume: ResumePolicy) -> Result<Self, String> {
        let mut config = Self::new(CorePath::Library(core), Some(content));
        config.game_menu = true;
        config.resume = resume;
        config.validated()
    }

    pub fn from_cli(args: &ArgMatches) -> AppResult<Self> {
        let path = |name| args.get_one::<PathBuf>(name).cloned();
        let mut config = Self::new(CorePath::Single(path("core").unwrap()), path("content"));
        config.directories.system = path("system-dir").unwrap();
        config.directories.save = path("save-dir").unwrap();
        if args.get_flag("list-options") {
            config.mode = Mode::ListOptions;
        } else if args.get_flag("list-controllers") {
            config.mode = Mode::ListControllers;
        } else if args.get_flag("headless") {
            config.mode = Mode::Headless;
        }
        config.frames = args.get_one("frames").copied();
        config.recording = path("record-input")
            .map(Recording::Record)
            .or_else(|| path("replay-input").map(Recording::Replay));
        config.save_ram = !args.get_flag("no-save-ram");
        config.load_state = args.get_one("load-state").copied();
        config.save_state = args.get_one("save-state").copied();
        config.autosave_interval = args
            .get_one::<u32>("autosave-interval")
            .map(|&seconds| Duration::from_secs(seconds.into()));
        config.options = parse_option_overrides(
            args.get_many::<String>("set-option")
                .into_iter()
                .flatten()
                .map(String::as_str),
        )?;
        config.reset_options = args.get_flag("reset-options");
        config.compatibility_report = args.get_flag("compatibility-report");
        config.controllers = controls::controllers(args)?;
        config.bindings = controls::Overrides::from_cli(args);
        config.gamepads = !args.get_flag("no-gamepads");
        config.game_menu = args.get_flag("game-menu");
        config.fullscreen = args.get_flag("fullscreen");
        if args.get_flag("integer-scale") {
            config.scale = Scale::Integer;
        }
        config.shaders = args
            .get_many("shader")
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        config.hardware_api = match args.get_one::<String>("hw-render").map(String::as_str) {
            Some("glcore") => HardwareApi::GlCore,
            Some("vulkan") => HardwareApi::Vulkan,
            _ => HardwareApi::Auto,
        };
        config.transfer = match args.get_one::<String>("video-transfer").map(String::as_str) {
            Some("cpu") => VideoTransfer::Cpu,
            Some("gpu") => VideoTransfer::Gpu,
            Some("native") => VideoTransfer::Native,
            _ => VideoTransfer::Auto,
        };
        config.audio.mute = args.get_flag("mute");
        config.audio.device = args.get_one("audio-device").cloned();
        config.audio.latency_ms = *args.get_one("audio-latency").unwrap();
        config.audio.volume = *args.get_one("volume").unwrap();
        Ok(config.validated()?)
    }

    fn validated(mut self) -> Result<Self, String> {
        if self
            .content
            .as_ref()
            .is_some_and(|path| path.as_os_str().is_empty())
        {
            return Err("content path cannot be empty".into());
        }
        if self.transfer == VideoTransfer::Native {
            if !cfg!(target_os = "linux")
                || self.mode != Mode::Windowed
                || self.game_menu
                || !self.shaders.is_empty()
            {
                return Err("native presentation requires Linux Wayland windowed playback without --game-menu or --shader".into());
            }
            if self.frames == Some(0) {
                return Err("native presentation requires a nonzero frame budget".into());
            }
        }
        if self.frames == Some(0) && (self.save_state.is_some() || self.load_state.is_some()) {
            return Err("state slots require a nonzero frame budget".into());
        }
        if matches!(self.recording, Some(Recording::Replay(_))) {
            self.gamepads = false;
        }
        if self.recording.is_some() {
            self.save_ram = false;
        }
        Ok(self)
    }
}

#[cfg(test)]
pub fn test_config(flags: &[&str]) -> LaunchConfig {
    let matches = crate::cli().get_matches_from(
        ["retroflux", "run", "--core", "unused"]
            .into_iter()
            .chain(flags.iter().copied()),
    );
    LaunchConfig::from_cli(matches.subcommand_matches("run").unwrap()).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_transfer_rejects_composited_features_before_loading_a_core() {
        for flags in [vec!["--shader", "effect.wgsl"], vec!["--game-menu"]] {
            let args = crate::cli()
                .try_get_matches_from(
                    [
                        "retroflux",
                        "run",
                        "--core",
                        "unused",
                        "--video-transfer",
                        "native",
                    ]
                    .into_iter()
                    .chain(flags),
                )
                .unwrap();
            let error =
                LaunchConfig::from_cli(args.subcommand_matches("run").unwrap()).unwrap_err();
            assert!(error.to_string().contains("native presentation"));
        }
    }

    #[test]
    fn game_menu_shares_launcher_defaults_but_not_resume_or_reusable_core_trust() {
        let cli = test_config(&["--game-menu", "--", "--game.gb"]);
        let ui = LaunchConfig::launcher("unused".into(), "--game.gb".into(), ResumePolicy::Resume)
            .unwrap();
        assert_eq!(cli.core, CorePath::Single("unused".into()));
        assert_eq!(ui.core, CorePath::Library("unused".into()));
        assert_eq!(cli.resume, ResumePolicy::Disabled);
        assert_eq!(ui.resume, ResumePolicy::Resume);
        assert!(cli.game_menu && ui.game_menu);
        assert_eq!(cli.content, ui.content);
        assert_eq!(cli.directories.system, ui.directories.system);
        assert_eq!(cli.directories.save, ui.directories.save);
        assert_eq!(cli.audio, ui.audio);
        assert_eq!(cli.mode, ui.mode);
        assert_eq!(cli.scale, ui.scale);
        assert_eq!(cli.gamepads, ui.gamepads);
        assert_eq!(cli.save_ram, ui.save_ram);
    }

    #[test]
    fn recording_disables_battery_saves_and_only_replay_disables_live_gamepads() {
        let record = test_config(&["--record-input", "out.rfr"]);
        let replay = test_config(&["--replay-input", "in.rfr"]);
        assert_eq!(record.recording, Some(Recording::Record("out.rfr".into())));
        assert_eq!(replay.recording, Some(Recording::Replay("in.rfr".into())));
        assert!(!record.save_ram && !replay.save_ram);
        assert!(record.gamepads && !replay.gamepads);
    }

    #[test]
    fn invalid_requests_fail_before_opening_a_core() {
        assert!(
            LaunchConfig::launcher("unused".into(), PathBuf::new(), ResumePolicy::Fresh).is_err()
        );
        for (flags, message) in [
            (
                ["--frames", "0", "--load-state", "1"],
                "nonzero frame budget",
            ),
            (
                ["--controller", "1=0", "--controller", "1=1"],
                "duplicate --controller",
            ),
            (
                ["--set-option", "a=b", "--set-option", "a=c"],
                "duplicate core option",
            ),
        ] {
            let matches = crate::cli().get_matches_from(
                ["retroflux", "run", "--core", "unused"]
                    .into_iter()
                    .chain(flags),
            );
            let error =
                LaunchConfig::from_cli(matches.subcommand_matches("run").unwrap()).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
    }
}
