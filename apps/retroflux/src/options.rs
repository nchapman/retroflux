//! Load persisted choices before retro_set_environment, then check explicit
//! CLI requests against the definitions advertised for the loaded content.

use std::collections::BTreeMap;
use std::path::Path;

use clap::{Arg, ArgAction, ArgMatches, Command};
use retroflux_core::Host;
use retroflux_libretro::{Directories, LibretroSession};
use retroflux_runtime::OptionFile;

use super::{AppResult, controls, finish, open};

mod menu;
pub(super) use menu::MenuPreferences;

type Choices = BTreeMap<String, String>;

pub(super) fn arguments(run: Command) -> Command {
    run.arg(
        Arg::new("hw-render")
            .long("hw-render")
            .value_parser(["auto", "glcore", "vulkan"])
            .help("Limit the graphics API offered to hardware cores (Linux; default: auto)"),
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
            .value_parser(["auto", "cpu", "gpu"])
            .conflicts_with("headless")
            .help("Windowed hardware frame transfer: auto, force readback, or require GPU sharing"),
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

pub(super) enum CorePath<'a> {
    Single(&'a Path),
    Library(&'a Path),
}

pub(super) fn start(
    source: CorePath<'_>,
    host: &mut Host<'_>,
    content: Option<&Path>,
    directories: Directories,
    args: &ArgMatches,
) -> AppResult<(LibretroSession, Preferences)> {
    let requested = retroflux_libretro::parse_option_overrides(
        args.get_many::<String>("set-option")
            .into_iter()
            .flatten()
            .map(String::as_str),
    )?;
    let mut controllers = controls::controllers(args)?;
    let (path, mut core) = match source {
        CorePath::Single(path) => (path, open(path)?),
        CorePath::Library(path) => {
            #[allow(unsafe_code)]
            // SAFETY: --emulators explicitly trusts ABI-conforming, reinitializable
            // cores from the selected directory, including across session threads.
            let core = unsafe { retroflux_libretro::LibretroCore::open_reusable(path) }?;
            (path, core)
        }
    };
    use retroflux_libretro::HardwareApi;
    core.set_hardware_api(
        match args.get_one::<String>("hw-render").map(String::as_str) {
            Some("glcore") => HardwareApi::GlCore,
            Some("vulkan") => HardwareApi::Vulkan,
            _ => HardwareApi::Auto,
        },
    );
    core.set_realtime(
        !args.get_flag("headless")
            && !args.contains_id("inspection")
            && !args.contains_id("recording"),
    );
    if args.get_flag("compatibility-report") {
        core.on_compatibility_report(|report| eprint!("{report}"));
    }
    let file = OptionFile::open(&directories.save, path)?;
    let (preferences, choices) = Preferences::load(file, content, args, &requested)?;
    let mut session = core.start_with_options(host, content, directories, choices)?;
    if let Err(error) = session.validate_options(&requested) {
        return finish(Err(error.into()), session.close(host));
    }
    // Four input slots are capacity, not four connected players. Initialize
    // every supported standard pad port, with additional players opting in
    // via --controller. Leave special peripherals and deterministic recording
    // sessions (which cannot store device selections) at core defaults.
    if !args.contains_id("inspection") && !args.contains_id("recording") {
        const JOYPAD: u32 = 1;
        const NONE: u32 = 0;
        let users = host.input.max_users();
        for choice in session.controllers() {
            if choice.id == JOYPAD && users.is_none_or(|n| choice.port < n) {
                controllers
                    .entry(choice.port)
                    .or_insert(if choice.port == 0 { JOYPAD } else { NONE });
            }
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
    pub(super) fn load(
        file: OptionFile,
        content: Option<&Path>,
        args: &ArgMatches,
        requested: &Choices,
    ) -> std::io::Result<(Self, Choices)> {
        let reset = args.get_flag("reset-options");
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
        if args.get_flag("game-menu") && !args.contains_id("recording") {
            let mut menu =
                MenuPreferences::open(prefs.file.open_menu()?, content, choices.clone())?;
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
