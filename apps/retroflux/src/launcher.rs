//! Desktop library frontend with playback in the same window and process.

use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_frontend::environment::{
    Root,
    catalog::{DiscSwitching, Mode, Policy},
};
use retroflux_frontend::menu::{Menu, ThemeSettings};

mod host;
use retroflux_frontend::emulators::Resolver;
#[cfg(target_os = "linux")]
#[path = "../../linux_power.rs"]
mod linux_power;

#[cfg(test)]
mod resume;

fn resolver(root: &Root) -> crate::AppResult<Resolver> {
    let executable = std::env::current_exe()?.canonicalize()?;
    let parent = executable.parent().ok_or("Missing executable directory")?;
    Resolver::new(root, parent.join("Cores"))
}

const THEME_OPTIONS: [&str; 6] = [
    "variant",
    "color-scheme",
    "font-size",
    "language",
    "aspect-ratio",
    "transitions",
];

pub fn command() -> Command {
    Command::new("ui")
        .about("Play from a trusted root using installed or bundled libretro cores, or try the demo without a root")
        .arg(Arg::new("fullscreen").long("fullscreen").action(ArgAction::SetTrue)
            .help("Start the launcher in borderless fullscreen"))
        .arg(Arg::new("show-discs").long("show-discs").action(ArgAction::SetTrue).requires("root")
            .help("Show individual disc images alongside playlists to access direct-disc saves"))
        .arg(Arg::new("theme").long("theme").value_name("DIR")
            .value_parser(value_parser!(PathBuf))
            .help("Load a trusted ES-DE theme directory containing capabilities.xml"))
        .args(THEME_OPTIONS.map(|name|
            Arg::new(name).long(name).requires("theme-source").value_name("NAME")
                .help("Select a value declared by the theme")))
        .group(clap::ArgGroup::new("theme-source").args(["theme", "root"]).multiple(true))
        .arg(Arg::new("root").value_name("ROOT").value_parser(value_parser!(PathBuf))
            .help("Library with ROMs/, BIOS/, Saves/, ES-DE/ data, .retroflux/ UI state and optional Theme/ and Themes/. Trusts ROOT/Cores/ then Cores/ beside the executable for in-process native code and ROOT/retroflux.toml for emulator mappings unless --browse-only"))
        .arg(Arg::new("browse-only").long("browse-only").action(ArgAction::SetTrue).requires("root")
            .help("Disable playback; ignore both Cores/ directories and retroflux.toml"))
}

pub fn run(args: &ArgMatches) -> crate::AppResult<()> {
    let (menu, resolver) = setup(args)?;
    host::run(menu, resolver, args.get_flag("fullscreen"))
}

fn setup(args: &ArgMatches) -> crate::AppResult<(Menu, Option<Resolver>)> {
    let theme = args.get_one::<PathBuf>("theme").map(PathBuf::as_path);
    let setting = |name| args.get_one::<String>(name).cloned().unwrap_or_default();
    let settings = THEME_OPTIONS
        .iter()
        .any(|name| args.contains_id(name))
        .then(|| ThemeSettings {
            variant: setting("variant"),
            color_scheme: setting("color-scheme"),
            font_size: setting("font-size"),
            language: setting("language"),
            aspect_ratio: setting("aspect-ratio"),
            transitions: setting("transitions"),
            ..Default::default()
        });
    if let Some(path) = args.get_one::<PathBuf>("root") {
        let root = Root::open(path)?;
        let mode = if args.get_flag("browse-only") {
            Mode::BrowseOnly
        } else {
            Mode::RequestLaunch
        };
        let policy = Policy::new(
            mode,
            DiscSwitching::Available,
            args.get_flag("show-discs"),
            [],
        );
        let library = root.library(&policy)?;
        let resolver = match mode {
            Mode::BrowseOnly => None,
            Mode::RequestLaunch => Some(resolver(&root)?),
        };
        let mut menu = Menu::catalog(library, root.path().to_owned(), &policy);
        if let Some(resolver) = &resolver {
            menu.set_resolver(resolver.clone());
        }
        #[cfg(target_os = "linux")]
        menu.set_battery_reader(linux_power::battery);
        match root.theme_dirs() {
            Ok((default, collection)) => {
                menu.load_themes(&default, &collection, theme, settings)?
            }
            Err(error) => {
                // An explicit override doesn't require a usable automatic layout.
                let Some(path) = theme else { return Err(error) };
                eprintln!("Skipping theme discovery: {error}");
                menu.set_theme(path, settings.unwrap_or_default())?;
            }
        }
        return Ok((menu, resolver));
    }
    let mut menu = Menu::new(None, false);
    if let Some(path) = theme {
        menu.set_theme(path, settings.unwrap_or_default())?;
    }
    Ok((menu, None))
}

#[cfg(test)]
pub(crate) mod tests;
