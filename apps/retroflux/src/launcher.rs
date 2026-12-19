//! Desktop library frontend with opt-in playback in the same window and process.

use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};

pub(crate) mod graphics;
mod host;
pub(crate) mod menu;
mod player;
mod power;

pub(crate) const FONT: &[u8] = include_bytes!("../../../crates/retroflux-ui/fonts/InterTight.ttf");

struct Library {
    root: PathBuf,
    options: retroflux_library::ListingOptions,
}

pub fn command() -> Command {
    Command::new("ui")
        .about("Browse a ROM library, or try the generated demo without a directory")
        .arg(Arg::new("fullscreen").long("fullscreen").action(ArgAction::SetTrue)
            .help("Start the launcher in borderless fullscreen"))
        .arg(Arg::new("show-discs").long("show-discs").action(ArgAction::SetTrue).requires("roms")
            .help("Show individual disc images alongside playlists to access direct-disc saves"))
        .arg(Arg::new("roms").value_name("ROMS").value_parser(value_parser!(PathBuf)))
        .arg(Arg::new("emulators").long("emulators").value_name("DIR")
            .value_parser(value_parser!(PathBuf)).requires("roms")
            .help("Trust native <id>_libretro libraries in DIR for repeated in-process use from System (id) folders; omit to browse only"))
}

pub fn run(args: &ArgMatches) -> crate::AppResult<()> {
    let library = args.get_one::<PathBuf>("roms").map(|root| Library {
        root: root.clone(),
        options: retroflux_library::ListingOptions {
            show_discs: args.get_flag("show-discs"),
        },
    });
    let player = args
        .get_one::<PathBuf>("emulators")
        .map(|path| player::Player::new(path))
        .transpose()?;
    host::run(library, player, args.get_flag("fullscreen"))
}
