//! Desktop library frontend. Only a separately launched player loads a core.

use std::path::PathBuf;

use clap::{Arg, ArgMatches, Command, value_parser};

pub(crate) mod graphics;
mod host;
pub(crate) mod menu;
mod player;

pub(crate) const FONT: &[u8] = include_bytes!("../../../crates/retroflux-ui/fonts/InterTight.ttf");

pub fn command() -> Command {
    Command::new("ui")
        .about("Browse a ROM library, or try the generated demo without a directory")
        .arg(Arg::new("roms").value_name("ROMS").value_parser(value_parser!(PathBuf)))
        .arg(Arg::new("emulators").long("emulators").value_name("DIR")
            .value_parser(value_parser!(PathBuf)).requires("roms")
            .help("Trust native <id>_libretro libraries in DIR for launch from System (id) folders; omit to browse only"))
}

pub fn run(args: &ArgMatches) -> crate::AppResult<()> {
    let root = args.get_one::<PathBuf>("roms").cloned();
    let player = args
        .get_one::<PathBuf>("emulators")
        .map(|path| player::Player::new(path))
        .transpose()?;
    host::run(root, player)
}
