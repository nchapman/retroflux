//! Desktop library frontend with playback in the same window and process.

use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_frontend::menu::{EXTENSIONS, Menu, ThemeSettings};

use root::{Root, directory_exists};

mod host;
mod player;
mod root;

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
        .about("Play from a trusted root (Game Boy, Game Boy Color and Pulse built in), or try the demo without a root")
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
            .help("Library with ROMs/, BIOS/, Saves/, ES-DE/ data, .retroflux/ UI state and optional Theme/. Trusts optional ROOT/Cores/ for in-process native code and ROOT/retroflux.toml for emulator mappings unless --browse-only"))
        .arg(Arg::new("browse-only").long("browse-only").action(ArgAction::SetTrue).requires("root")
            .help("Disable playback; ignore Cores/ and retroflux.toml"))
}

pub fn run(args: &ArgMatches) -> crate::AppResult<()> {
    let (menu, player) = setup(args)?;
    host::run(menu, player, args.get_flag("fullscreen"))
}

fn setup(args: &ArgMatches) -> crate::AppResult<(Menu, Option<player::Player>)> {
    let mut theme = args.get_one::<PathBuf>("theme").cloned();
    let (mut menu, player) = if let Some(path) = args.get_one::<PathBuf>("root") {
        let root = Root::open(path)?;
        let library = root.library(args.get_flag("show-discs"))?;
        let player = if args.get_flag("browse-only") {
            None
        } else {
            Some(player::Player::new(&root)?)
        };
        if theme.is_none() {
            let path = root.child("Theme")?;
            if directory_exists(&path)? {
                theme = Some(path);
            }
        }
        (
            Menu::with_storage(library, root.path, player.is_some(), EXTENSIONS),
            player,
        )
    } else {
        (Menu::new(None, false), None)
    };
    let customize = THEME_OPTIONS.iter().any(|name| args.contains_id(name));
    if let Some(path) = theme {
        if !customize && !args.contains_id("theme") {
            menu.load_optional_theme(&path);
            return Ok((menu, player));
        }
        let setting = |name| args.get_one::<String>(name).cloned().unwrap_or_default();
        menu.set_theme(
            &path,
            ThemeSettings {
                variant: setting("variant"),
                color_scheme: setting("color-scheme"),
                font_size: setting("font-size"),
                language: setting("language"),
                aspect_ratio: setting("aspect-ratio"),
                transitions: setting("transitions"),
                ..Default::default()
            },
        )?;
    } else if customize {
        return Err("Theme options require ROOT/Theme or --theme".into());
    }
    Ok((menu, player))
}

#[cfg(test)]
pub(crate) mod tests;
