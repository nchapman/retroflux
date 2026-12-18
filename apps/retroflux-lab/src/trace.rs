//! CPU trace capture, offline inspection and lockstep comparison.

mod filtered;
mod inspect;
mod investigate;

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufReader, Read, Seek, Write};
use std::path::PathBuf;
use std::process::{Command as Process, ExitCode};
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgGroup, ArgMatches, Command, value_parser};
use retroflux_trace::sm83::recording::Recording;
use retroflux_trace::sm83::{Format, Instruction, Model, Record, TraceHeader, TraceReader};
use tempfile::NamedTempFile;

use super::AppResult;

pub(super) fn commands(cli: Command) -> Command {
    let path = |name: &'static str| {
        Arg::new(name)
            .long(name)
            .required(true)
            .value_name("PATH")
            .value_parser(value_parser!(PathBuf))
    };
    let budget = |name: &'static str| {
        Arg::new(name)
            .long(name)
            .value_name("N")
            .value_parser(value_parser!(u32).range(1..=10_000_000))
    };
    cli.subcommand(
        Command::new("trace")
            .about("Capture a post-boot SM83 instruction or bus trace")
            .arg(path("adapter").help("Trusted trace executable, not a libretro library"))
            .arg(path("output").help("New .rft file (never overwritten)"))
            .arg(crate::recording::replay_arg())
            .arg(
                Arg::new("from-frame")
                    .long("from-frame")
                    .value_name("N")
                    .value_parser(value_parser!(u32).range(1..))
                    .requires("replay-input")
                    .help("Play from power-on but start tracing at recording step N (one-based)"),
            )
            .arg(
                Arg::new("model")
                    .long("model")
                    .default_value("dmg")
                    .value_parser(["dmg", "cgb"]),
            )
            .group(
                ArgGroup::new("budget")
                    .args(["instructions", "bus-events"])
                    .required(true),
            )
            .arg(budget("instructions").help("Capture N pre-execution instruction snapshots"))
            .arg(budget("bus-events").help("Capture N CPU bus accesses, including opcode fetches"))
            .arg(
                Arg::new("rom")
                    .required(true)
                    .value_name("ROM")
                    .value_parser(value_parser!(PathBuf)),
            ),
    )
    .subcommand(inspect::command())
    .subcommand(
        investigate::command()
            .arg(path("reference"))
            .arg(path("candidate")),
    )
    .subcommand(
        Command::new("diff-trace")
            .about("Locate the first divergent SM83 record in two .rft traces")
            .after_help(
                "Bus examples: --kind fetch  |  --kind read --address 0xff41
Filters compare selected events in order, not the entire trace.
Exit: 0 match, 1 difference, 2 invalid input or empty selection.",
            )
            .arg(path("reference").help("Expected instruction or bus trace (.rft)"))
            .arg(path("candidate").help("Trace to check against the reference"))
            .arg(filtered::kind_arg())
            .arg(filtered::address_arg())
            .arg(
                Arg::new("history")
                    .long("history")
                    .default_value("8")
                    .value_name("N")
                    .help("Preceding matches to show (0–256)")
                    .value_parser(value_parser!(u32).range(0..=256)),
            )
            .arg(
                Arg::new("ignore-timing")
                    .long("ignore-timing")
                    .action(ArgAction::SetTrue)
                    .help("Compare all fields except T-cycle counts"),
            ),
    )
}

pub(super) fn run(command: &str, args: &ArgMatches) -> ExitCode {
    let result = match command {
        "trace" => capture(args).map(|()| true),
        "inspect-trace" => inspect::run(args).map(|()| true),
        "diff-trace" => compare(args),
        "investigate" => return investigate::run(args),
        _ => unreachable!("not a trace command"),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn capture(args: &ArgMatches) -> AppResult<()> {
    let path = args.get_one::<PathBuf>("output").unwrap();
    if path.try_exists()? {
        return Err(format!("{} already exists", path.display()).into());
    }
    let adapter = args.get_one::<PathBuf>("adapter").unwrap().canonicalize()?;
    let model = args.get_one::<String>("model").unwrap();
    let (format, count, unit) = match args.get_one::<u32>("bus-events") {
        Some(&count) => (Format::Bus, count, "bus events"),
        None => (
            Format::Instructions,
            *args.get_one::<u32>("instructions").unwrap(),
            "instructions",
        ),
    };
    let mut rom = Vec::new();
    const MAX_ROM: usize = 8 * 1024 * 1024;
    File::open(args.get_one::<PathBuf>("rom").unwrap())?
        .take(MAX_ROM as u64 + 1)
        .read_to_end(&mut rom)?;
    if !(32768..=MAX_ROM).contains(&rom.len()) {
        return Err("expected a raw 32 KiB to 8 MiB Game Boy cartridge".into());
    }
    // The adapter reads exactly the bytes we hashed, not a second open of the path.
    let mut input = tempfile::tempfile()?;
    input.write_all(&rom)?;
    let hardware = if model == "dmg" {
        Model::Dmg
    } else {
        Model::Cgb
    };
    let header = if let Some(path) = args.get_one::<PathBuf>("replay-input") {
        let first = args.get_one::<u32>("from-frame").copied().unwrap_or(1);
        let recording = Recording::open(path, &rom, first)?;
        input.write_all(recording.buttons())?;
        recording.header(format, hardware, count)
    } else {
        TraceHeader::new(format, hardware, &rom, count)
    };
    input.rewind()?;
    let mut file = NamedTempFile::new_in(path.parent().ok_or("expected an output file")?)?;
    header.write_to(&mut file)?;
    // The duplicated descriptor shares the offset immediately after the header.
    let mut command = Process::new(adapter);
    command
        .arg(model)
        .arg(count.to_string())
        .stdin(input)
        .stdout(file.as_file().try_clone()?);
    if format == Format::Bus {
        command.arg("bus");
    }
    if let Some(recording) = header.recording {
        // The external adapter protocol predates the recording terminology.
        command
            .arg("movie")
            .arg(rom.len().to_string())
            .arg(recording.first.to_string());
    }
    execute(&mut command, file.as_file(), header.file_size())?;
    drop(command);
    file.rewind()?;
    let mut records = TraceReader::new(
        BufReader::new(file.as_file()),
        file.as_file().metadata()?.len(),
    )?;
    if records.header() != header {
        return Err("adapter modified the trace header".into());
    }
    while records.read()?.is_some() {}
    let last = records.frame();
    file.persist_noclobber(path)?;
    if let (Some(recording), Some(last)) = (header.recording, last) {
        println!(
            "Recording frames {} through {last} of {}",
            recording.first, recording.frames
        );
    }
    println!("Captured {count} {unit} ({model}) in {}", path.display());
    Ok(())
}

// A trace adapter can stall in HALT, including before its first fetch. A file
// rather than a pipe also avoids blocking the watchdog on a partial record.
fn execute(command: &mut Process, file: &File, limit: u64) -> AppResult<()> {
    let mut child = command.spawn()?;
    let start = Instant::now();
    let result = (|| -> AppResult<()> {
        loop {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(format!("trace adapter: {status}").into());
                }
                return Ok(());
            }
            if file.metadata()?.len() > limit {
                return Err("adapter exceeded record budget".into());
            }
            if start.elapsed() > Duration::from_secs(60) {
                return Err("adapter exceeded 60 seconds".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

type Reader = TraceReader<BufReader<File>>;

fn pair(args: &ArgMatches) -> AppResult<(Reader, Reader)> {
    let open = |side| -> AppResult<_> {
        let path = args.get_one::<PathBuf>(side).unwrap();
        let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let len = file.metadata()?.len();
        Ok(TraceReader::new(BufReader::new(file), len).map_err(|e| format!("{side}: {e}"))?)
    };
    let reference = open("reference")?;
    let candidate = open("candidate")?;
    let header = reference.header();
    if header.format != candidate.header().format {
        return Err("cannot compare instruction and bus traces".into());
    }
    if header.rom_hash != candidate.header().rom_hash {
        return Err("different ROMs".into());
    }
    if header.recording != candidate.header().recording {
        return Err("different input recordings or starting frames".into());
    }
    if header.model != candidate.header().model {
        return Err("different hardware models".into());
    }
    Ok((reference, candidate))
}

fn compare(args: &ArgMatches) -> AppResult<bool> {
    let (mut reference, mut candidate) = pair(args)?;
    let header = reference.header();
    let (position, unit, matched) = match header.format {
        Format::Instructions => ("before instruction", "instruction", "instruction fetches"),
        Format::Bus => ("at bus event", "bus event", "bus events"),
    };
    let filter = filtered::Filter::from_args(args);
    if !filter.active() && header.count != candidate.header().count {
        return Err(format!("different {unit} budgets: reference {}, candidate {}; capture both with the same budget", header.count, candidate.header().count).into());
    }
    let history = *args.get_one::<u32>("history").unwrap() as usize;
    let timing = !args.get_flag("ignore-timing");
    if !timing {
        println!("Ignoring T-cycle differences; history shows reference times");
    }
    if filter.active() {
        return filtered::compare(reference, candidate, filter, history, timing);
    }
    let mut previous = VecDeque::with_capacity(history);
    for index in 1..=header.count {
        let left = reference
            .read()
            .map_err(|e| format!("reference #{index}: {e}"))?
            .unwrap();
        let right = candidate
            .read()
            .map_err(|e| format!("candidate #{index}: {e}"))?
            .unwrap();
        let mut comparable = right;
        if !timing {
            match &mut comparable {
                Record::Instruction(i) => i.ticks = left.ticks(),
                Record::Bus(e) => e.ticks = left.ticks(),
            }
        }
        if left != comparable || reference.frame() != candidate.frame() {
            println!("First difference {position} #{index} ({:?})", header.model);
            for (n, frame, record) in previous {
                if let Some(step) = frame {
                    println!("  #{n} frame={step} {record}");
                } else {
                    println!("  #{n} {record}");
                }
            }
            if let (Some(a), Some(b)) = (reference.frame(), candidate.frame()) {
                println!("Recording frame: reference {a}, candidate {b}");
            }
            println!("reference: {left}\ncandidate: {right}");
            differences(left, right, timing);
            return Ok(false);
        }
        if history != 0 {
            if previous.len() == history {
                previous.pop_front();
            }
            previous.push_back((index, reference.frame(), left));
        }
    }
    println!("Matched {} {matched} ({:?})", header.count, header.model);
    Ok(true)
}

fn differences(a: Record, b: Record, timing: bool) {
    if timing && a.ticks() != b.ticks() {
        println!("  T-cycles: {} vs {}", a.ticks(), b.ticks());
    }
    match (a, b) {
        (Record::Instruction(a), Record::Instruction(b)) => instruction_differences(a, b),
        (Record::Bus(a), Record::Bus(b)) => {
            if a.kind != b.kind {
                println!("  kind: {:?} vs {:?}", a.kind, b.kind);
            }
            if a.address != b.address {
                println!("  address: 0x{:04X} vs 0x{:04X}", a.address, b.address);
            }
            if a.data != b.data {
                println!("  data: 0x{:02X} vs 0x{:02X}", a.data, b.data);
            }
        }
        _ => unreachable!("checked matching trace formats"),
    }
}

fn instruction_differences(a: Instruction, b: Instruction) {
    for (name, x, y) in [
        ("PC", a.pc, b.pc),
        ("opcode", a.opcode, b.opcode),
        ("SP", a.sp, b.sp),
    ] {
        if x != y {
            println!("  {name}: 0x{x:04X} vs 0x{y:04X}");
        }
    }
    for (name, x, y) in [
        ("A", a.a, b.a),
        ("F", a.f, b.f),
        ("B", a.b, b.b),
        ("C", a.c, b.c),
        ("D", a.d, b.d),
        ("E", a.e, b.e),
        ("H", a.h, b.h),
        ("L", a.l, b.l),
    ] {
        if x != y {
            println!("  {name}: 0x{x:02X} vs 0x{y:02X}");
        }
    }
}
