use clap::Command;

fn main() -> std::io::Result<()> {
    let mut cli = Command::new("retroflux")
        .version(env!("CARGO_PKG_VERSION"))
        .about("A clean-room libretro frontend. Core loading is not yet available.");

    cli.get_matches_mut();
    cli.print_help()
}
