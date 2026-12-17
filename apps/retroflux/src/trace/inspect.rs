use std::fs::File;
use std::io::{self, BufReader, Write};
use std::ops::RangeInclusive;
use std::path::PathBuf;

use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_trace::sm83::{Format, Record, TraceReader, bus::Kind};

use super::AppResult;

pub(super) fn command() -> Command {
    Command::new("inspect-trace")
        .about("Stream accesses to one CPU address from an SM83 bus trace")
        .arg(
            Arg::new("trace")
                .required(true)
                .value_name("PATH")
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(
            Arg::new("address")
                .long("address")
                .required(true)
                .value_parser(parse_address)
                .help("16-bit CPU address in decimal or 0x-prefixed hexadecimal"),
        )
        .arg(
            Arg::new("kind")
                .long("kind")
                .value_parser(["fetch", "read", "write"])
                .help("Only show this access kind (default: all)"),
        )
        .arg(
            Arg::new("frames")
                .long("frames")
                .value_name("FIRST-LAST")
                .value_parser(parse_frames)
                .help("Inclusive one-based step range (movie traces only)"),
        )
}

fn parse_address(value: &str) -> Result<u16, &'static str> {
    let parsed = match value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        Some(hex) => u16::from_str_radix(hex, 16),
        None => value.parse(),
    };
    parsed.map_err(|_| "expected a 16-bit CPU address in decimal or 0x-prefixed hexadecimal")
}

fn parse_frames(value: &str) -> Result<RangeInclusive<u32>, &'static str> {
    let error = "expected FIRST-LAST with 1 <= FIRST <= LAST";
    let (first, last) = value.split_once('-').ok_or(error)?;
    let first = first.parse::<u32>().map_err(|_| error)?;
    let last = last.parse::<u32>().map_err(|_| error)?;
    if first == 0 || first > last {
        return Err(error);
    }
    Ok(first..=last)
}

pub(super) fn run(args: &ArgMatches) -> AppResult<()> {
    let address = *args.get_one::<u16>("address").unwrap();
    let kind = args
        .get_one::<String>("kind")
        .map(|name| match name.as_str() {
            "fetch" => Kind::Fetch,
            "read" => Kind::Read,
            "write" => Kind::Write,
            _ => unreachable!("validated by clap"),
        });
    let frames = args.get_one::<RangeInclusive<u32>>("frames");
    let path = args.get_one::<PathBuf>("trace").unwrap();
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = file.metadata()?.len();
    let mut reader = TraceReader::new(BufReader::new(file), len)?;
    let header = reader.header();
    if header.format != Format::Bus {
        return Err("inspect-trace requires a bus trace".into());
    }
    if frames.is_some() && header.movie.is_none() {
        return Err("--frames requires a movie trace".into());
    }

    let mut out = io::stdout().lock();
    // Validate every record, including the tail after the requested window.
    for index in 1..=header.count {
        let Some(Record::Bus(event)) = reader.read().map_err(|e| format!("trace #{index}: {e}"))?
        else {
            unreachable!("checked bus format and record budget");
        };
        if event.address != address || kind.is_some_and(|k| k != event.kind) {
            continue;
        }
        if let Some(step) = reader.frame() {
            if frames.is_some_and(|range| !range.contains(&step)) {
                continue;
            }
            writeln!(out, "#{index} frame={step} {event}")?;
        } else {
            writeln!(out, "#{index} {event}")?;
        }
    }
    Ok(())
}
