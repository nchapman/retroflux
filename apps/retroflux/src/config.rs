use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::ArgMatches;
use retroflux_libretro::{Directories, HardwareApi, parse_option_overrides};

use retroflux_video::AdapterPolicy;

use crate::{AppResult, controls};

pub fn adapter_policy() -> AdapterPolicy {
    if std::env::var("RETROFLUX_ALLOW_SOFTWARE_GPU").as_deref() == Ok("1") {
        AdapterPolicy::Compatible
    } else {
        AdapterPolicy::PreferAccelerated
    }
}

pub fn configure_graphics(core: &mut retroflux_libretro::LibretroCore, api: HardwareApi) {
    core.set_hardware_api(api);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    core.set_reject_software_gpu(adapter_policy() == AdapterPolicy::PreferAccelerated);
}

pub const SYSTEM_DIR: &str = ".retroflux/system";
pub const SAVE_DIR: &str = ".retroflux/saves";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Headless,
    ListOptions,
    ListControllers,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Recording {
    Record(PathBuf),
    Replay(PathBuf),
}

#[derive(Debug)]
pub struct LaunchConfig {
    pub core: PathBuf,
    pub content: Option<PathBuf>,
    pub subsystem: Option<String>,
    pub components: Vec<Option<PathBuf>>,
    pub directories: Directories,
    pub mode: Mode,
    pub frames: Option<usize>,
    pub recording: Option<Recording>,
    pub save_ram: bool,
    pub load_state: Option<u8>,
    pub save_state: Option<u8>,
    pub options: BTreeMap<String, String>,
    pub reset_options: bool,
    pub compatibility_report: bool,
    pub controllers: BTreeMap<u32, u32>,
    pub hardware_api: HardwareApi,
}

impl LaunchConfig {
    pub fn from_cli(args: &ArgMatches) -> AppResult<Self> {
        let path = |name| args.get_one::<PathBuf>(name).cloned();
        let frames = args.get_one("frames").copied();
        let load_state = args.get_one("load-state").copied();
        let save_state = args.get_one("save-state").copied();
        if frames == Some(0) && (save_state.is_some() || load_state.is_some()) {
            return Err("state slots require a nonzero frame budget".into());
        }
        let recording = path("record-input")
            .map(Recording::Record)
            .or_else(|| path("replay-input").map(Recording::Replay));
        Ok(Self {
            core: path("core").unwrap(),
            content: path("content"),
            subsystem: args.get_one::<String>("subsystem").cloned(),
            components: args
                .get_many::<PathBuf>("component")
                .into_iter()
                .flatten()
                .map(|p| (p.as_os_str() != "-").then(|| p.clone()))
                .collect(),
            directories: Directories {
                system: path("system-dir").unwrap(),
                save: path("save-dir").unwrap(),
            },
            mode: if args.get_flag("list-options") {
                Mode::ListOptions
            } else if args.get_flag("list-controllers") {
                Mode::ListControllers
            } else {
                Mode::Headless
            },
            frames,
            save_ram: recording.is_none() && !args.get_flag("no-save-ram"),
            recording,
            load_state,
            save_state,
            options: parse_option_overrides(
                args.get_many::<String>("set-option")
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            )?,
            reset_options: args.get_flag("reset-options"),
            compatibility_report: args.get_flag("compatibility-report"),
            controllers: controls::controllers(args)?,
            hardware_api: match args.get_one::<String>("hw-render").map(String::as_str) {
                Some("glcore") => HardwareApi::GlCore,
                Some("vulkan") => HardwareApi::Vulkan,
                _ => HardwareApi::Auto,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(flags: &[&str]) -> AppResult<LaunchConfig> {
        let matches = crate::cli().try_get_matches_from(
            ["retroflux", "run", "--headless", "--core", "unused"]
                .into_iter()
                .chain(flags.iter().copied()),
        )?;
        LaunchConfig::from_cli(matches.subcommand_matches("run").unwrap())
    }

    #[test]
    fn recording_disables_battery_saves() {
        let record = parse(&["--frames", "1", "--record-input", "out.rfr"]).unwrap();
        let replay = parse(&["--replay-input", "in.rfr"]).unwrap();
        assert_eq!(record.recording, Some(Recording::Record("out.rfr".into())));
        assert_eq!(replay.recording, Some(Recording::Replay("in.rfr".into())));
        assert!(!record.save_ram && !replay.save_ram);
    }

    #[test]
    fn subsystem_slots_are_explicit_and_do_not_mix_with_plain_content() {
        for flags in [
            &["--frames", "1", "--subsystem", "link"][..],
            &["--frames", "1", "--component", "game"],
            &[
                "--frames",
                "1",
                "--subsystem",
                "link",
                "--component",
                "game",
                "other",
            ],
        ] {
            assert!(parse(flags).is_err());
        }
    }

    #[test]
    fn invalid_requests_fail_before_opening_a_core() {
        for (flags, message) in [
            (&["--frames", "1", ""][..], "[CONTENT]"),
            (
                &["--frames", "0", "--load-state", "1"],
                "nonzero frame budget",
            ),
            (
                &[
                    "--frames",
                    "1",
                    "--controller",
                    "1=0",
                    "--controller",
                    "1=1",
                ],
                "duplicate --controller",
            ),
            (
                &[
                    "--frames",
                    "1",
                    "--set-option",
                    "a=b",
                    "--set-option",
                    "a=c",
                ],
                "duplicate core option",
            ),
        ] {
            let error = parse(flags).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
    }
}
