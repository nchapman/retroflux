//! Desktop library frontend with playback in the same window and process.

use std::path::PathBuf;

use clap::builder::{PathBufValueParser, TypedValueParser};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_frontend::environment::Root;
use retroflux_frontend::menu::{Menu, ThemeSettings};
use retroflux_frontend::{Application, Platform, playback::Game};

mod host;
#[cfg(target_os = "macos")]
mod installation;
#[cfg(unix)]
mod signals;
#[cfg(target_os = "macos")]
pub use installation::in_app_bundle;
#[cfg(target_os = "linux")]
mod wayland;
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

// RetroArch 69a4f0e, retroarch.c:7348–7365 resolves relative paths against a
// shader directory. Here the explicit CLI path is relative to the working directory.
fn shader_path(path: PathBuf) -> Result<PathBuf, String> {
    if !matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("slangp" | "slang" | "glslp" | "glsl")
    ) {
        return Err("expected a .slangp, .slang, .glslp or .glsl file".into());
    }
    if !path.is_file() {
        return Err("expected an existing local shader file".into());
    }
    Ok(path)
}

pub fn command() -> Command {
    Command::new("ui")
        .about("Play from a trusted root using installed or bundled libretro cores, or open the default library without a root")
        .arg(Arg::new("fullscreen").long("fullscreen").action(ArgAction::SetTrue)
            .help("Start the launcher in borderless fullscreen"))
        .arg(Arg::new("shader").long("shader").value_name("PATH").requires("root").conflicts_with("browse-only")
            .value_parser(PathBufValueParser::new().try_map(shader_path))
            .help("Apply a trusted .slangp, .slang, .glslp or .glsl file to game video"))
        .arg(Arg::new("theme").long("theme").value_name("DIR")
            .value_parser(value_parser!(PathBuf))
            .help("Load a trusted ES-DE theme directory containing capabilities.xml"))
        .args(THEME_OPTIONS.map(|name|
            Arg::new(name).long(name).requires("theme-source").value_name("NAME")
                .help("Select a value declared by the theme")))
        .group(clap::ArgGroup::new("theme-source").args(["theme", "root"]).multiple(true))
        .arg(Arg::new("root").value_name("ROOT").value_parser(value_parser!(PathBuf))
            .help("Library with ROMs/, BIOS/, Saves/, States/, ES-DE/ data, .retroflux/ UI state and optional Theme/ and Themes/. Trusts ROOT/Cores/ then Cores/ beside the executable for in-process native code and ROOT/retroflux.toml for emulator mappings unless --browse-only"))
        .arg(Arg::new("browse-only").long("browse-only").action(ArgAction::SetTrue).requires("root")
            .help("Disable playback; ignore both Cores/ directories and retroflux.toml"))
}

pub fn run(args: &ArgMatches) -> crate::AppResult<()> {
    // Before the library starts its workers.
    let quit = host::Quit::new()?;
    host::run(
        quit,
        application(args)?,
        args.get_flag("fullscreen"),
        args.get_one::<PathBuf>("shader").cloned(),
    )
}

/// Open the installed app without arguments, as Finder does.
#[cfg(target_os = "macos")]
pub fn run_app() -> crate::AppResult<()> {
    let quit = host::Quit::new()?;
    host::run(
        quit,
        Application::installed(Platform::Desktop, installation::find()?),
        false,
        None,
    )
}

fn application(args: &ArgMatches) -> crate::AppResult<Application<Game>> {
    // An explicit root or theme preview is for this run only. Without either,
    // use the player's own library where the host has a folder picker.
    #[cfg(target_os = "macos")]
    if !args.contains_id("root") && !args.contains_id("theme") {
        return Ok(Application::installed(
            Platform::Desktop,
            installation::find()?,
        ));
    }
    Ok(Application::new(Platform::Desktop, setup(args)?))
}

fn setup(args: &ArgMatches) -> crate::AppResult<Menu> {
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
        let resolver = (!args.get_flag("browse-only"))
            .then(|| resolver(&root))
            .transpose()?;
        let menu = root.menu(resolver.as_ref(), theme, settings)?;
        #[cfg(target_os = "linux")]
        let menu = {
            let mut menu = menu;
            menu.set_battery_reader(linux_power::battery);
            menu
        };
        return Ok(menu);
    }
    let mut menu = Menu::new(None, false);
    if let Some(path) = theme {
        menu.set_theme(path, settings.unwrap_or_default())?;
    }
    Ok(menu)
}

#[cfg(test)]
pub(crate) mod tests;
