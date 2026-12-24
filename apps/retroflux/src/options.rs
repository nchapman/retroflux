//! Load persisted choices before retro_set_environment, then check explicit
//! CLI requests against the definitions advertised for the loaded content.

use std::collections::BTreeMap;

use clap::{Arg, ArgAction, Command};
use retroflux_core::Host;
use retroflux_frontend::settings::MenuPreferences;
use retroflux_libretro::{LibretroSession, Pacing};
use retroflux_runtime::OptionFile;

use super::config::{CorePath, LaunchConfig, Mode};
use super::{AppResult, finish, open};

type Choices = BTreeMap<String, String>;

pub(super) fn arguments(run: Command) -> Command {
    run.arg(
        Arg::new("hw-render")
            .long("hw-render")
            .value_parser(["auto", "glcore", "vulkan"])
            .help("Limit hardware cores to OpenGL Core (macOS/Linux) or Vulkan (Linux); default: auto"),
    )
    .arg(
        Arg::new("shader")
            .long("shader")
            .action(ArgAction::Append)
            .value_name("FILE")
            .value_parser(clap::value_parser!(std::path::PathBuf))
            .conflicts_with("headless")
            .help("Apply a trusted WGSL viewport effect before overlays (repeatable, in order)"),
    )
    .arg(
        Arg::new("video-transfer")
            .long("video-transfer")
            .value_parser(["auto", "cpu", "gpu", "native"])
            .conflicts_with("headless")
            .help("Hardware video: auto, CPU readback, GPU sharing, or direct native presentation (Linux Wayland, no overlays)"),
    )
    .arg(
        Arg::new("list-options")
            .long("list-options")
            .action(ArgAction::SetTrue)
            .help("Load content, list core options and exit before playback"),
    )
    .arg(
        Arg::new("set-option")
            .long("set-option")
            .action(ArgAction::Append)
            .value_name("KEY=VALUE")
            .help("Set a core option (repeatable); remembered outside input recording/replay"),
    )
    .arg(
        Arg::new("reset-options")
            .long("reset-options")
            .action(ArgAction::SetTrue)
            .help("Start with core defaults and forget previous choices on clean exit"),
    )
}

pub(super) struct Preferences {
    file: OptionFile,
    pub(super) menu: Option<MenuPreferences>,
    // The window takes `menu` before capture. Retain only CLI choices for exit.
    cli: Option<Choices>,
}

// Windowed recording and replay still use the playback clock, but supply
// deterministic frame-time callbacks and reject speed overrides.
fn timing(args: &LaunchConfig) -> (Pacing, bool) {
    match args.mode {
        Mode::Windowed => (Pacing::Normal, args.recording.is_none()),
        _ => (Pacing::Unblocked, false),
    }
}

pub(super) fn start(
    host: &mut Host<'_>,
    args: &LaunchConfig,
) -> AppResult<(LibretroSession, Preferences)> {
    start_configured(host, args, |_| {})
}

pub(super) fn start_configured(
    host: &mut Host<'_>,
    args: &LaunchConfig,
    configure: impl FnOnce(&mut retroflux_libretro::LibretroCore),
) -> AppResult<(LibretroSession, Preferences)> {
    let mut controllers = args.controllers.clone();
    let (path, mut core) = match &args.core {
        CorePath::Single(path) => (path, open(path)?),
        CorePath::Library(path) => {
            #[allow(unsafe_code)]
            // SAFETY: --emulators explicitly trusts ABI-conforming, reinitializable
            // cores from the selected directory, including across session threads.
            let core = unsafe { retroflux_libretro::LibretroCore::open_reusable(path) }?;
            (path, core)
        }
    };
    core.set_hardware_api(args.hardware_api);
    configure(&mut core);
    let (pacing, realtime) = timing(args);
    core.set_pacing(pacing);
    core.set_realtime(realtime);
    if args.compatibility_report {
        core.on_compatibility_report(|report| eprint!("{report}"));
    }
    let file = OptionFile::open(&args.directories.save, path)?;
    let content = args.content.as_deref();
    let (preferences, choices) = Preferences::load(file, args)?;
    let mut session = core.start_with_options(host, content, args.directories.clone(), choices)?;
    if let Err(error) = session.validate_options(&args.options) {
        return finish(Err(error.into()), session.close(host));
    }
    // Four input slots are capacity, not four connected players. Initialize
    // every supported standard pad port, with additional players opting in
    // via --controller. Leave special peripherals and deterministic recording
    // sessions at core defaults here. Replay applies pinned devices after verification.
    if matches!(args.mode, Mode::Windowed | Mode::Headless) && args.recording.is_none() {
        for (port, device) in session.single_player_pads(host.input.max_users()) {
            controllers.entry(port).or_insert(device);
        }
    }
    for (port, device) in controllers {
        if let Err(error) = session.set_controller(host, port, device) {
            let reason = format!(
                "--controller {}={device}: {error}; use --list-controllers",
                port + 1
            );
            return finish(Err(reason.into()), session.close(host));
        }
    }
    Ok((session, preferences))
}

impl Preferences {
    pub(super) fn load(file: OptionFile, args: &LaunchConfig) -> std::io::Result<(Self, Choices)> {
        let requested = &args.options;
        let reset = args.reset_options;
        let mut choices = if reset {
            Choices::new()
        } else {
            file.values().clone()
        };
        choices.extend(requested.clone());
        let mut prefs = Self {
            file,
            menu: None,
            cli: None,
        };
        if args.game_menu && args.recording.is_none() {
            let mut menu = MenuPreferences::open(
                prefs.file.open_menu()?,
                args.content.as_deref(),
                choices.clone(),
            )?;
            if reset {
                menu.core.clear();
            }
            menu.core.extend(requested.clone());
            prefs.cli = Some(choices);
            choices = menu.core.clone();
            prefs.menu = Some(menu);
        }
        Ok((prefs, choices))
    }

    pub(super) fn list(&self, session: &LibretroSession) {
        println!("Core preferences: {}", self.file.path().display());
        if session.options().is_empty() {
            println!("No core options registered.");
        }
        for option in session.options() {
            let category = option
                .category
                .as_ref()
                .map(|key| format!("[{key}] "))
                .unwrap_or_default();
            println!(
                "{category}{}={} — {} (default: {}; choices: {})",
                option.key,
                option.value,
                option.description,
                option.default,
                option.values.join(" | ")
            );
        }
    }

    pub(super) fn capture(self, session: &LibretroSession) -> PendingOptions {
        PendingOptions(
            self.file,
            self.cli
                .unwrap_or_else(|| session.option_preferences().clone()),
        )
    }
}

pub(super) struct PendingOptions(OptionFile, Choices);

impl PendingOptions {
    pub(super) fn commit(self) -> AppResult<()> {
        self.0.commit(&self.1)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(value: &str) -> Choices {
        Choices::from([("mode.音".into(), value.into())])
    }

    #[test]
    fn recording_and_replay_change_frame_time_not_windowed_pacing() {
        for flags in [&[][..], &["--record-input", "x"], &["--replay-input", "x"]] {
            let mut args = crate::config::test_config(flags);
            assert_eq!(timing(&args), (Pacing::Normal, flags.is_empty()));
            args.mode = Mode::Headless;
            assert_eq!(timing(&args), (Pacing::Unblocked, false));
        }
    }

    #[test]
    fn startup_keeps_cli_choices_separate_even_after_the_window_takes_the_menu() {
        let dir = tempfile::tempdir().unwrap();
        let file = || OptionFile::open(dir.path(), dir.path()).unwrap();
        file().commit(&choice("base")).unwrap();
        let load = |flags: &[&str], requested: Choices| {
            let mut args = crate::config::test_config(flags);
            args.options = requested;
            args.content = Some("game".into());
            Preferences::load(file(), &args).unwrap()
        };
        let flags = &["--game-menu"];
        let (mut prefs, _) = load(flags, Choices::new());
        let mut menu = prefs.menu.take().unwrap();
        menu.save(true, &choice("fit"), &choice("game")).unwrap();
        assert_eq!(prefs.cli.unwrap(), choice("base"));
        assert_eq!(load(flags, Choices::new()).1, choice("game"));
        let (mut prefs, effective) = load(flags, choice("requested"));
        assert_eq!(effective, choice("requested"));
        assert_eq!(prefs.menu.take().unwrap().defaults(), effective);
        assert_eq!(prefs.cli.unwrap(), effective);
        assert!(
            load(&["--game-menu", "--reset-options"], Choices::new())
                .1
                .is_empty()
        );
        for flags in [
            &[][..],
            &["--game-menu", "--record-input", "x"],
            &["--game-menu", "--replay-input", "x"],
        ] {
            let (prefs, effective) = load(flags, Choices::new());
            assert!(prefs.menu.is_none() && prefs.cli.is_none());
            assert_eq!(effective, choice("base"));
        }
    }
}
