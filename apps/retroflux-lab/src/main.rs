//! Developer tools. Replay workers are isolated; explicit export probes run in-process.
mod conformance;
mod core_info;
mod coverage;
#[cfg(unix)]
mod diff;
#[cfg(unix)]
mod firmware;
mod inspection;
#[cfg(unix)]
mod native;
mod profile;
#[cfg(unix)]
mod project;
mod recording;
#[cfg(unix)]
mod scaffold;
mod timeline;
mod trace;

use std::error::Error;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Command;
use retroflux_libretro::{CoreError, LibretroCore};

type AppResult<T> = Result<T, Box<dyn Error>>;

fn cli() -> Command {
    let cli = Command::new("retroflux-lab")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Compare, benchmark and inspect emulator behavior");
    #[cfg(unix)]
    let cli = project::commands(diff::commands(cli))
        .subcommand(native::command(
            "bench-compare",
            "Compare a trusted Git revision and worktree with a native release benchmark",
        ))
        .subcommand(firmware::command())
        .subcommand(scaffold::command())
        .subcommand(project::minimize::command());
    let profile = profile::command();
    #[cfg(unix)]
    let profile = profile.subcommand(native::command(
        "capture",
        "Run trusted native replay builds, optionally with sampled stacks or a paired base",
    ));
    recording::commands(trace::commands(cli))
        .subcommand(inspection::capabilities())
        .subcommand(inspection::state())
        .subcommand(conformance::command())
        .subcommand(core_info::command())
        .subcommand(coverage::command())
        .subcommand(profile)
        .subcommand(timeline::command())
}

fn main() -> ExitCode {
    let mut cli = cli();
    let matches = cli.get_matches_mut();
    let Some((command, args)) = matches.subcommand() else {
        return match cli.print_help() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error}");
                ExitCode::FAILURE
            }
        };
    };
    match command {
        "capabilities" | "inspect-state" => inspection::run(command, args),
        "conformance" => checked(conformance::run(args)),
        "core-info" => checked(core_info::run(args)),
        "coverage" => coverage::run(args),
        #[cfg(unix)]
        "bench-compare" => checked(native::run(args, native::Driver::Benchmark)),
        "profile" => checked(profile::run(args)),
        "timeline" => timeline::run(args),
        #[cfg(unix)]
        "minimize" => project::exit(project::minimize::run(args)),
        "recording" => recording::run(args),
        "trace" | "diff-trace" | "inspect-trace" | "investigate" => trace::run(command, args),
        #[cfg(unix)]
        "new" => project::exit(scaffold::run(args).map(|()| 0)),
        #[cfg(unix)]
        "doctor" | "verify" => project::exit(project::run(command, args)),
        #[cfg(unix)]
        "boot" => project::exit(diff::suite::boot::run(args)),
        #[cfg(unix)]
        "suite" => diff::suite::run(args),
        #[cfg(unix)]
        "firmware" => project::exit(firmware::describe(args)),
        #[cfg(unix)]
        "audio-probe" => checked(diff::audio_probe::run(args)),
        #[cfg(unix)]
        "diff" => diff::run(args),
        #[cfg(unix)]
        "bench-worker" => match diff::suite::bench_worker::run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("benchmark worker: {error}");
                ExitCode::FAILURE
            }
        },
        #[cfg(unix)]
        "diff-worker" | "playtest" => {
            let path = args.get_one::<PathBuf>("core").expect("required by clap");
            let result = if command == "diff-worker" {
                diff::worker(path, args)
            } else {
                diff::play(args)
            };
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {}: {}", path.display(), describe(error.as_ref()));
                    ExitCode::FAILURE
                }
            }
        }
        _ => unreachable!("unknown subcommand rejected by clap"),
    }
}

fn checked(result: AppResult<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {}", describe(error.as_ref()));
            ExitCode::FAILURE
        }
    }
}

fn open(path: &Path) -> Result<LibretroCore, CoreError> {
    #[allow(unsafe_code)]
    // SAFETY: --core is an explicit request to execute a trusted, ABI-conforming
    // native plugin. We never infer this path from content or discover plugins.
    unsafe {
        LibretroCore::open(path)
    }
}

fn describe(error: &(dyn Error + 'static)) -> String {
    if let Some(CoreError::Load(loader)) = error.downcast_ref::<CoreError>()
        && let Some(detail) = loader.source()
    {
        return format!("{error}\n  {detail}");
    }
    error.to_string()
}

#[cfg(unix)]
fn finish<T>(result: AppResult<T>, close: Result<(), CoreError>) -> AppResult<T> {
    if let (Err(_), Err(error)) = (&result, &close) {
        eprintln!("error: teardown also failed: {error}");
    }
    let value = result?;
    close?;
    Ok(value)
}
