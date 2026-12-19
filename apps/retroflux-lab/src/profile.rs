//! Offline analysis only. Capture tools own native code execution and private paths.
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command, value_parser};
use tempfile::NamedTempFile;

use crate::AppResult;

const MAX_BYTES: u64 = retroflux_profile::MAX_BYTES as u64;

pub fn command() -> Command {
    let file = |name| {
        Arg::new(name)
            .long(name)
            .value_parser(value_parser!(PathBuf))
            .required(true)
    };
    let report = |name| {
        Command::new(name)
            .arg(file("input").help("Candidate capture JSON"))
            .arg(file("output").help("New analysis JSON file"))
            .arg(file("html").help("New self-contained interactive report"))
    };
    Command::new("profile")
        .about("Analyze native frame timings, work counters and sampled stacks offline")
        .subcommand_required(true)
        .subcommand(report("report").about("Inspect one capture"))
        .subcommand(
            report("compare")
                .about("Check output equivalence and compare paired measurements")
                .arg(file("base").help("Base capture from the same paired run")),
        )
}

fn read(path: &Path) -> AppResult<Vec<u8>> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err("expected a regular capture file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("profile capture exceeds 32 MiB".into());
    }
    Ok(bytes)
}

fn directory(path: &Path) -> AppResult<PathBuf> {
    let parent = path.parent().ok_or("expected a report file name")?;
    Ok(Path::new(".").join(parent).canonicalize()?)
}

fn pending(path: &Path, data: &str) -> AppResult<NamedTempFile> {
    if path.try_exists()? {
        return Err("profile destination exists; choose new paths".into());
    }
    let mut file = NamedTempFile::new_in(directory(path)?)?;
    file.write_all(data.as_bytes())?;
    Ok(file)
}

pub fn run(args: &ArgMatches) -> AppResult<()> {
    let (mode, args) = args.subcommand().unwrap();
    let path = |name: &str| args.get_one::<PathBuf>(name).unwrap().as_path();
    let input = read(path("input"))?;
    let base = (mode == "compare")
        .then(|| read(path("base")))
        .transpose()?;
    let report = retroflux_profile::analyze(&input, base.as_deref())?;
    let output = path("output");
    let html = path("html");
    if output.file_name() == html.file_name() && directory(output)? == directory(html)? {
        return Err("use separate report and HTML destinations".into());
    }
    let json = serde_json::to_string(&report)?;
    let page = retroflux_profile::html(&report);
    let data_file = pending(output, &json)?;
    let page_file = pending(html, &page)?;
    data_file.persist_noclobber(output)?;
    page_file.persist_noclobber(html)?;
    Ok(())
}
