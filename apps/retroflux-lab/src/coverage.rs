//! Ordered, offline execution coverage over validated timeline captures.
mod registers;

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_trace::timeline::{Event, Kind, Physical, Reader};
use serde_json::{Value, json};

use super::AppResult;
use registers::Registers;

const MAX_FILES: usize = 256;
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FETCHES: usize = 500_000;
const MAX_LABELS: usize = 8192;
const MAX_REPORT: usize = 4 * 1024 * 1024;

pub(super) fn command() -> Command {
    Command::new("coverage")
        .about("Summarize ordered timeline captures and suggest a subset (JSON, not a verdict)")
        .arg(
            Arg::new("io-space")
                .long("io-space")
                .value_name("SPACE")
                .requires("io-range")
                .help("Report bus reads, writes and bit masks in this exact logical space, not hardware effects"),
        )
        .arg(
            Arg::new("io-range")
                .long("io-range")
                .value_name("ADDRESS|START-END")
                .action(ArgAction::Append)
                .value_parser(registers::range)
                .requires("io-space")
                .help("Inclusive decimal or 0x addresses (repeatable, disjoint, 4096 addresses total)"),
        )
        .arg(
            Arg::new("files")
                .value_name("FILE")
                .required(true)
                .num_args(1..=MAX_FILES)
                .value_parser(value_parser!(PathBuf)),
        )
}

pub(super) fn run(args: &ArgMatches) -> ExitCode {
    match execute(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: coverage: {error}");
            ExitCode::from(2)
        }
    }
}

fn execute(args: &ArgMatches) -> AppResult<()> {
    let mut coverage = Coverage {
        registers: Registers::from_args(args)?,
        ..Coverage::default()
    };
    let mut files = Vec::new();
    let mut selected = Vec::new();
    for (index, path) in args.get_many::<PathBuf>("files").unwrap().enumerate() {
        let (report, adds_coverage) = coverage
            .capture(index, path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if adds_coverage {
            selected.push(index);
        }
        files.push(report);
    }
    let (stream, domain, clock) = coverage.identity.expect("at least one file required");
    let mut report = json!({
        "schema": "retroflux.execution-coverage.v1",
        "stream": stream, "domain": domain, "clock": clock,
        "files": files, "selected": selected,
        "union": {
            "physical_fetches": coverage.physical.len(),
            "unmapped_fetches": coverage.unmapped.len(),
            "hardware_events": coverage.hardware.len(),
            "points": coverage.points.len(),
        },
    });
    if let Some(registers) = coverage.registers {
        report["io"] = registers.summary();
    }
    let mut bytes = serde_json::to_vec(&report)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_REPORT {
        return Err("report exceeds 4 MiB".into());
    }
    let mut out = io::stdout().lock();
    out.write_all(&bytes)?;
    Ok(out.flush()?)
}

#[derive(Default)]
struct Coverage {
    registers: Option<Registers>,
    identity: Option<(String, String, String)>,
    bytes: u64,
    labels: usize,
    physical: HashMap<Physical, usize>,
    unmapped: HashMap<(String, u64), usize>,
    hardware: BTreeSet<(String, String)>,
    points: BTreeSet<(String, String)>,
}

#[derive(Default)]
struct FetchCounts {
    unique: usize,
    novel: usize,
}

impl FetchCounts {
    // Each key remembers only its most recent file, not the full incidence matrix.
    fn observe(&mut self, previous: Option<usize>, index: usize) {
        if previous != Some(index) {
            self.unique += 1;
        }
        if previous.is_none() {
            self.novel += 1;
        }
    }
}

impl Coverage {
    fn capture(&mut self, index: usize, path: &Path) -> AppResult<(Value, bool)> {
        let name = path.to_str().ok_or("expected a UTF-8 file name")?;
        if name.len() > 4096 {
            return Err("file name exceeds 4096 bytes".into());
        }
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err("expected a regular file".into());
        }
        if metadata.len() > MAX_BYTES - self.bytes {
            return Err("captures exceed 512 MiB".into());
        }
        self.bytes += metadata.len();
        // Don't let a growing file bypass the aggregate input limit.
        let mut input = file.take(metadata.len() + 1);
        let reader = Reader::new(BufReader::new(&mut input))?;
        let header = reader.header();
        let identity = (
            header.stream.clone(),
            header.domain.clone(),
            header.clock.clone(),
        );
        if self.identity.get_or_insert_with(|| identity.clone()) != &identity {
            return Err("timeline stream, domain or clock differs from first file".into());
        }
        let request_id = header.request_id.clone();
        let mut physical = FetchCounts::default();
        let mut unmapped = FetchCounts::default();
        let mut hardware = BTreeSet::new();
        let mut points = BTreeSet::new();
        for record in reader {
            match record?.event {
                Event::Bus {
                    kind: Kind::Fetch,
                    space,
                    address,
                    location,
                    ..
                } => {
                    if let Some(key) = location {
                        physical.observe(self.physical.insert(key, index), index);
                    } else {
                        unmapped.observe(self.unmapped.insert((space, address), index), index);
                    }
                    if self.physical.len() + self.unmapped.len() > MAX_FETCHES {
                        return Err("more than 500000 distinct fetch locations".into());
                    }
                }
                Event::Bus {
                    kind,
                    space,
                    address,
                    value,
                    ..
                } => {
                    if let Some(registers) = &mut self.registers {
                        registers.observe(&space, address, kind, value);
                    }
                }
                Event::Execution { .. } | Event::Rate { .. } => {}
                Event::Hardware {
                    component, event, ..
                } => {
                    hardware.insert((component, event));
                }
                Event::Point { component, point } => {
                    points.insert((component, point));
                }
            }
            if self.labels + hardware.len() + points.len() > MAX_LABELS {
                return Err("more than 8192 per-file hardware events and points".into());
            }
        }
        if input.limit() != 1 {
            return Err("file size changed during analysis".into());
        }
        self.labels += hardware.len() + points.len();
        let components: BTreeSet<_> = hardware
            .iter()
            .chain(&points)
            .map(|(name, _)| name)
            .collect();
        let novel_hardware = hardware.difference(&self.hardware).count();
        let novel_points = points.difference(&self.points).count();
        let adds_coverage = physical.novel + unmapped.novel + novel_hardware + novel_points > 0;
        let mut report = json!({
            "file": name, "request_id": request_id,
            "physical_fetches": physical.unique, "unmapped_fetches": unmapped.unique,
            "components": components, "hardware_events": hardware, "points": points,
            "novel": {
                "physical_fetches": physical.novel, "unmapped_fetches": unmapped.novel,
                "hardware_events": novel_hardware, "points": novel_points,
            },
        });
        if let Some(registers) = &mut self.registers {
            report["registers"] = registers.finish_file()?;
        }
        self.hardware.extend(hardware);
        self.points.extend(points);
        Ok((report, adds_coverage))
    }
}
