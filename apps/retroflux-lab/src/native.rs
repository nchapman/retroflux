//! Ship the native drivers with the pinned Lab executable, not in each port.
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command as Process;

use clap::{Arg, ArgMatches, Command, value_parser};

use crate::AppResult;

macro_rules! drivers {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_str!(concat!("../../../tools/native/", $name)))),+]
    };
}

const FILES: &[(&str, &str)] = drivers![
    "__init__.py",
    "build_native.py",
    "bench_compare.py",
    "capture.py",
    "profile_sample.py",
];

pub fn command(name: &'static str, about: &'static str) -> Command {
    // The same parser provides validation and --help for each embedded driver.
    Command::new(name).about(about).disable_help_flag(true).arg(
        Arg::new("options")
            .num_args(0..)
            .allow_hyphen_values(true)
            .value_parser(value_parser!(OsString)),
    )
}

pub enum Driver {
    Benchmark,
    Capture,
}

pub fn run(args: &ArgMatches, driver: Driver) -> AppResult<()> {
    let dir = tempfile::tempdir()?;
    let package = dir.path().join("native");
    std::fs::create_dir(&package)?;
    for &(name, source) in FILES {
        std::fs::write(package.join(name), source)?;
    }
    // Neither cwd nor PYTHONPATH should shadow a driver or standard module.
    let mut python = Process::new("python3");
    python
        .args(["-I", "-S", "-B", "-c"])
        .arg(concat!(
            "import runpy, sys\n",
            "sys.path.insert(0, sys.argv.pop(1))\n",
            "runpy.run_module(sys.argv.pop(1), run_name='__main__')",
        ))
        .arg(dir.path());
    match driver {
        Driver::Benchmark => {
            python.arg("native.bench_compare");
        }
        Driver::Capture => {
            python
                .arg("native.capture")
                .env("RETROFLUX_CAPTURE_LAB", std::env::current_exe()?);
            for key in ["project", "local"] {
                if let Some(value) = args.get_one::<PathBuf>(key) {
                    python.arg(format!("--{key}")).arg(value);
                }
            }
        }
    }
    let status = python
        .args(args.get_many::<OsString>("options").into_iter().flatten())
        .status()
        .map_err(|e| format!("native tools require python3: {e}"))?;
    if !status.success() {
        return Err(format!("native driver failed ({status})").into());
    }
    Ok(())
}
