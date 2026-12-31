//! Explicitly opt in to live traffic; never use a local ROM directory.
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args == ["--live"] {
        return match retroflux_metadata::run_metadata_benchmark() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("metadata_bench: {error}");
                ExitCode::FAILURE
            }
        };
    }
    eprintln!(
        "metadata_bench --live\nTime Retroflux DB requests for ten fixed public Game Boy titles. Uses a disposable library only."
    );
    if args == ["--help"] || args.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
