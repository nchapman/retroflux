//! Load persisted choices before retro_set_environment, then check explicit
//! CLI requests against the definitions advertised for the loaded content.

use std::collections::BTreeMap;
use std::path::Path;

use clap::{Arg, ArgAction, ArgMatches, Command};
use retroflux_core::Host;
use retroflux_libretro::{Directories, LibretroSession};
use retroflux_runtime::OptionFile;

use super::{AppResult, controls, finish, open};

type Choices = BTreeMap<String, String>;

pub(super) fn arguments(run: Command) -> Command {
    run.arg(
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

pub(super) struct Preferences(OptionFile);

pub(super) fn overrides(args: &ArgMatches) -> AppResult<Choices> {
    let mut values = Choices::new();
    for arg in args.get_many::<String>("set-option").into_iter().flatten() {
        let (key, value) = arg
            .split_once('=')
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            .ok_or("--set-option requires a nonempty KEY=VALUE")?;
        if values.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(format!("duplicate --set-option key {key:?}").into());
        }
    }
    Ok(values)
}

pub(super) fn start(
    path: &Path,
    host: &mut Host<'_>,
    content: Option<&Path>,
    directories: Directories,
    args: &ArgMatches,
) -> AppResult<(LibretroSession, Preferences)> {
    let requested = overrides(args)?;
    let controllers = controls::controllers(args)?;
    let mut core = open(path)?;
    core.set_realtime(
        !args.get_flag("headless") && !args.contains_id("inspection") && !args.contains_id("movie"),
    );
    if args.get_flag("compatibility-report") {
        core.on_compatibility_report(|report| eprint!("{report}"));
    }
    let file = OptionFile::open(&directories.save, path)?;
    let mut choices = if args.get_flag("reset-options") {
        Choices::new()
    } else {
        file.values().clone()
    };
    choices.extend(requested.clone());
    let mut session = core.start_with_options(host, content, directories, choices)?;
    if let Err(error) = validate(&session, requested) {
        return finish(Err(error), session.close(host));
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
    Ok((session, Preferences(file)))
}

pub(super) fn validate(session: &LibretroSession, requested: Choices) -> AppResult<()> {
    for (key, value) in requested {
        let option = session.options().iter().find(|o| o.key == key);
        if !option.is_some_and(|o| o.values.contains(&value)) {
            let reason = match option {
                None => format!("unknown core option {key:?}; use --list-options"),
                Some(o) => format!(
                    "invalid value {value:?} for {key:?}; expected one of {:?}",
                    o.values
                ),
            };
            return Err(reason.into());
        }
    }
    Ok(())
}

impl Preferences {
    pub(super) fn list(&self, session: &LibretroSession) {
        println!("Core preferences: {}", self.0.path().display());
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
        PendingOptions(self.0, session.option_preferences().clone())
    }
}

pub(super) struct PendingOptions(OptionFile, Choices);

impl PendingOptions {
    pub(super) fn commit(self) -> AppResult<()> {
        self.0.commit(&self.1)?;
        Ok(())
    }
}
