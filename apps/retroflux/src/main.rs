use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Arg, Command, value_parser};
use retroflux_libretro::{CoreError, LibretroCore};

fn main() -> ExitCode {
    let mut cli = Command::new("retroflux")
        .version(env!("CARGO_PKG_VERSION"))
        .about("A clean-room libretro frontend")
        .subcommand(
            Command::new("info")
                .about("Inspect a trusted core without initializing it or loading content")
                .arg(
                    Arg::new("core")
                        .long("core")
                        .required(true)
                        .value_name("PATH")
                        .value_parser(value_parser!(PathBuf))
                        .help("Trusted libretro library (executes native code in this process)"),
                ),
        );

    let matches = cli.get_matches_mut();
    let Some(args) = matches.subcommand_matches("info") else {
        return match cli.print_help() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error}");
                ExitCode::FAILURE
            }
        };
    };
    let path = args.get_one::<PathBuf>("core").expect("required by clap");
    #[allow(unsafe_code)]
    // SAFETY: --core is an explicit request to execute a trusted, ABI-conforming
    // native plugin. We never infer this path from content or discover plugins.
    let core = unsafe { LibretroCore::open(path) };
    let info = match core.and_then(|core| core.system_info()) {
        Ok(info) => info,
        Err(error) => {
            eprintln!("error: {}: {error}", path.display());
            if let CoreError::Load(loader) = &error
                && let Some(detail) = loader.source()
            {
                eprintln!("  {detail}");
            }
            return ExitCode::FAILURE;
        }
    };

    let yes_no = |flag| if flag { "Yes" } else { "No" };
    println!("Core:              {}", info.name);
    println!("Version:           {}", info.version);
    println!("Libretro API:      {}", info.api_version);
    println!("Extensions:        {}", info.extensions.join(", "));
    println!("Requires path:     {}", yes_no(info.need_fullpath));
    println!("Block extraction:  {}", yes_no(info.block_extract));
    ExitCode::SUCCESS
}
