use std::fs::File;
use std::io::{self, BufReader, Write};
use std::ops::RangeInclusive;
use std::path::PathBuf;

use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_trace::sm83::{Format, TraceReader};

use super::{AppResult, filtered};

pub(super) fn command() -> Command {
    Command::new("inspect-trace")
        .about("Stream accesses to one CPU address from an SM83 bus trace")
        .arg(
            Arg::new("trace")
                .required(true)
                .value_name("PATH")
                .help("Bus trace to inspect (.rft)")
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(filtered::address_arg().required(true))
        .arg(filtered::kind_arg())
        .arg(
            Arg::new("frames")
                .long("frames")
                .value_name("FIRST-LAST")
                .value_parser(parse_frames)
                .help("Inclusive one-based step range (traces with recorded input only)"),
        )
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
    let filter = filtered::Filter::from_args(args);
    let frames = args.get_one::<RangeInclusive<u32>>("frames");
    let path = args.get_one::<PathBuf>("trace").unwrap();
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = file.metadata()?.len();
    let reader = TraceReader::new(BufReader::new(file), len)?;
    let header = reader.header();
    if header.format != Format::Bus {
        return Err("inspect-trace requires a bus trace".into());
    }
    if frames.is_some() && header.recording.is_none() {
        return Err("--frames requires a trace captured with an input recording".into());
    }

    let mut out = io::stdout().lock();
    // Validate every record, including the tail after the requested window.
    for observation in filtered::selected(reader, "trace", filter) {
        let observation = observation?;
        if let (Some(step), Some(range)) = (observation.frame, frames)
            && !range.contains(&step)
        {
            continue;
        }
        writeln!(out, "{observation}")?;
    }
    Ok(())
}
