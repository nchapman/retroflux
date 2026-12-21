//! Desktop library frontend with opt-in playback in the same window and process.

use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_frontend::{
    Library,
    menu::{Menu, ThemeSettings},
};

mod host;
mod player;

pub fn command() -> Command {
    Command::new("ui")
        .about("Browse a ROM library, or try the generated demo without a directory")
        .arg(Arg::new("fullscreen").long("fullscreen").action(ArgAction::SetTrue)
            .help("Start the launcher in borderless fullscreen"))
        .arg(Arg::new("show-discs").long("show-discs").action(ArgAction::SetTrue).requires("roms")
            .help("Show individual disc images alongside playlists to access direct-disc saves"))
        .arg(Arg::new("theme").long("theme").value_name("DIR")
            .value_parser(value_parser!(PathBuf))
            .help("Load a trusted ES-DE theme directory containing capabilities.xml"))
        .args(["variant", "color-scheme", "font-size", "language", "aspect-ratio", "transitions"].map(|name|
            Arg::new(name).long(name).requires("theme").value_name("NAME")
                .help("Select a value declared by the theme")))
        .arg(Arg::new("roms").value_name("ROMS").value_parser(value_parser!(PathBuf)))
        .arg(Arg::new("es-de").long("es-de").value_name("DIR")
            .value_parser(value_parser!(PathBuf)).requires("roms")
            .help("Use DIR for ES-DE library data, including favorite and play history updates"))
        .arg(Arg::new("emulator-preferences").long("emulator-preferences").value_name("PATH")
            .value_parser(value_parser!(PathBuf)).requires("emulators")
            .help("Read trusted Retroflux TOML mapping [games] ROM-relative paths and [systems] IDs to emulator IDs"))
        .arg(Arg::new("emulators").long("emulators").value_name("DIR")
            .value_parser(value_parser!(PathBuf)).requires("roms")
            .help("Trust native <id>_libretro libraries in DIR for repeated in-process use; omit to browse only"))
}

pub fn run(args: &ArgMatches) -> crate::AppResult<()> {
    let library = args.get_one::<PathBuf>("roms").map(|root| Library {
        root: root.clone(),
        options: retroflux_library::ListingOptions {
            show_discs: args.get_flag("show-discs"),
            data_dir: args.get_one::<PathBuf>("es-de").cloned(),
        },
    });
    let player = args
        .get_one::<PathBuf>("emulators")
        .map(|path| {
            player::Player::new(
                path,
                args.get_one::<PathBuf>("emulator-preferences")
                    .map(PathBuf::as_path),
            )
        })
        .transpose()?;
    let mut menu = Menu::new(library, player.is_some());
    if let Some(path) = args.get_one::<PathBuf>("theme") {
        let setting = |name| args.get_one::<String>(name).cloned().unwrap_or_default();
        menu.set_theme(
            path,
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
    }
    host::run(menu, player, args.get_flag("fullscreen"))
}
