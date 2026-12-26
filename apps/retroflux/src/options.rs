//! Load persisted choices before retro_set_environment, then check explicit
//! CLI requests against the definitions advertised for the loaded content.

use std::collections::BTreeMap;

use clap::{Arg, ArgAction, Command};
use retroflux_core::Host;
use retroflux_libretro::LibretroSession;
use retroflux_runtime::OptionFile;

use super::config::{LaunchConfig, Mode};
use super::{AppResult, finish, open};

type Choices = BTreeMap<String, String>;

pub(super) fn arguments(run: Command) -> Command {
    run.arg(
        Arg::new("hw-render")
            .long("hw-render")
            .value_parser(["auto", "glcore", "vulkan"])
            .help("Limit hardware cores to OpenGL Core or Vulkan (macOS/Linux; default: auto)"),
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
}

pub(super) fn start(
    host: &mut Host<'_>,
    args: &LaunchConfig,
) -> AppResult<(LibretroSession, Preferences)> {
    let mut controllers = args.controllers.clone();
    let mut core = open(&args.core)?;
    super::config::configure_graphics(&mut core, args.hardware_api);
    core.set_pacing(retroflux_libretro::Pacing::Unblocked);
    if args.compatibility_report {
        core.on_compatibility_report(|report| eprint!("{report}"));
    }
    let file = OptionFile::open(&args.directories.save, &args.core)?;
    let mut choices = if args.reset_options {
        Choices::new()
    } else {
        file.values().clone()
    };
    choices.extend(args.options.clone());
    let mut session = if let Some(ident) = &args.subsystem {
        let slots: Vec<_> = args.components.iter().map(Option::as_deref).collect();
        core.start_with_subsystem(host, ident, &slots, args.directories.clone(), choices)?
    } else {
        core.start_with_options(
            host,
            args.content.as_deref(),
            args.directories.clone(),
            choices,
        )?
    };
    if let Err(error) = session.validate_options(&args.options) {
        return finish(Err(error.into()), session.close(host));
    }
    // Four input slots are capacity, not four connected players. Initialize
    // every supported standard pad port, with additional players opting in
    // via --controller. Leave special peripherals and deterministic recording
    // sessions at core defaults here. Replay applies pinned devices after verification.
    if args.mode == Mode::Headless && args.recording.is_none() {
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
    Ok((session, Preferences { file }))
}

impl Preferences {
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
        PendingOptions(self.file, session.option_preferences().clone())
    }
}

pub(super) struct PendingOptions(OptionFile, Choices);

impl PendingOptions {
    pub(super) fn commit(self) -> AppResult<()> {
        self.0.commit(&self.1)?;
        Ok(())
    }
}
