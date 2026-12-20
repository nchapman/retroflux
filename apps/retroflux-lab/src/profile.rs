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
    let captures = || {
        file("input")
            .action(clap::ArgAction::Append)
            .help("Capture JSON; repeat for distinct unpaired routes from one build")
    };
    let report = |name| {
        Command::new(name)
            .arg(if name == "report" {
                captures()
            } else {
                file("input").help("Candidate capture JSON")
            })
            .arg(file("output").help("New analysis JSON file"))
            .arg(file("html").help("New self-contained interactive report"))
    };
    Command::new("profile")
        .about("Analyze native frame timings, work counters and sampled stacks offline")
        .subcommand_required(true)
        .subcommand(report("report").about("Inspect one capture or combine sampled routes"))
        .subcommand(Command::new("opportunities")
            .about("Print shared work patterns, coverage and sampled hotspots as JSON")
            .arg(captures()))
        .subcommand(Command::new("contrast")
            .about("Find similar work at different frame times across routes or fixed windows")
            .arg(captures())
            .arg(Arg::new("counter").long("counter").required(true).action(clap::ArgAction::Append)
                .help("Match mean events per frame for this counter; repeat to require all"))
            .arg(Arg::new("frames").long("frames").value_parser(value_parser!(usize))
                .help("Compare complete nonoverlapping windows of this size instead of whole routes"))
            .arg(Arg::new("tolerance-pct").long("tolerance-pct").default_value("10")
                .value_parser(value_parser!(u32).range(0..=100))
                .help("Maximum percent difference in each matched counter (0 for exact)")))
        .subcommand(Command::new("breakdown")
            .about("Rank routes by events per frame and show bucket shares, peaks and missing coverage")
            .arg(captures())
            .arg(Arg::new("counter").long("counter").required(true).help("Exact counter name")))
        .subcommand(Command::new("explain")
            .about("Contrast slow and typical frames with contextual work and sampling evidence as JSON")
            .arg(file("input").help("Capture JSON (not report JSON)"))
            .arg(Arg::new("case").long("case").help("Exact route name, required for a suite"))
            .arg(Arg::new("first").long("first").value_parser(value_parser!(u64).range(1..)).help("Absolute one-based start frame (default: capture start)"))
            .arg(Arg::new("frames").long("frames").value_parser(value_parser!(u64).range(1..)).help("Frame count (default: through capture end)"))
            .arg(Arg::new("counter").long("counter").help("Include a specific counter even if constant or outside the top associations")))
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
    let mut inputs = Vec::new();
    let mut remaining = MAX_BYTES;
    for file in args.get_many::<PathBuf>("input").unwrap() {
        let input = read(file)?;
        remaining = remaining
            .checked_sub(input.len() as u64)
            .ok_or("combined captures exceed 32 MiB")?;
        inputs.push(input);
    }
    let captures: Vec<_> = inputs.iter().map(Vec::as_slice).collect();
    if matches!(mode, "explain" | "opportunities" | "breakdown" | "contrast") {
        let result = if mode == "explain" {
            retroflux_profile::explain(
                captures[0],
                args.get_one::<String>("case").map(String::as_str),
                args.get_one::<u64>("first").copied(),
                args.get_one::<u64>("frames").copied(),
                args.get_one::<String>("counter").map(String::as_str),
            )?
        } else if mode == "contrast" {
            let counters: Vec<_> = args
                .get_many::<String>("counter")
                .unwrap()
                .map(String::as_str)
                .collect();
            retroflux_profile::contrast(
                &captures,
                &counters,
                args.get_one::<usize>("frames").copied(),
                *args.get_one::<u32>("tolerance-pct").unwrap(),
            )?
        } else if mode == "breakdown" {
            retroflux_profile::breakdown(&captures, args.get_one::<String>("counter").unwrap())?
        } else {
            retroflux_profile::opportunities(&captures)?
        };
        writeln!(std::io::stdout().lock(), "{result}")?;
        return Ok(());
    }
    let base = (mode == "compare")
        .then(|| read(path("base")))
        .transpose()?;
    let (json, page) = retroflux_profile::render_inputs(&captures, base.as_deref())?;
    let output = path("output");
    let html = path("html");
    if output.file_name() == html.file_name() && directory(output)? == directory(html)? {
        return Err("use separate report and HTML destinations".into());
    }
    let data_file = pending(output, &json)?;
    let page_file = pending(html, &page)?;
    data_file.persist_noclobber(output)?;
    page_file.persist_noclobber(html)?;
    Ok(())
}
