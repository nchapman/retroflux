//! Offline instruction lockstep. No core code runs during comparison.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufReader, Read, Seek, Write};
use std::path::PathBuf;
use std::process::{Command as Process, ExitCode};
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_trace::sm83::{Header, Instruction, Model, Reader};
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
    cli.subcommand(
        Command::new("trace")
            .about("Capture a post-boot SM83 instruction trace with a trusted adapter executable")
            .arg(path("adapter").help("Trusted trace executable, not a libretro library"))
            .arg(path("output").help("New .rft file (never overwritten)"))
            .arg(
                Arg::new("model")
                    .long("model")
                    .default_value("dmg")
                    .value_parser(["dmg", "cgb"]),
            )
            .arg(
                Arg::new("instructions")
                    .long("instructions")
                    .required(true)
                    .value_name("N")
                    .value_parser(value_parser!(u32).range(1..=10_000_000)),
            )
            .arg(
                Arg::new("rom")
                    .required(true)
                    .value_name("ROM")
                    .value_parser(value_parser!(PathBuf)),
            ),
    )
    .subcommand(
        Command::new("diff-trace")
            .about("Locate the first divergent SM83 instruction in two .rft traces")
            .arg(path("reference"))
            .arg(path("candidate"))
            .arg(
                Arg::new("history")
                    .long("history")
                    .default_value("8")
                    .value_name("N")
                    .help("Preceding matching instructions to show")
                    .value_parser(value_parser!(u32).range(0..=256)),
            )
            .arg(
                Arg::new("ignore-timing")
                    .long("ignore-timing")
                    .action(ArgAction::SetTrue)
                    .help("Compare opcode and registers without requiring equal T-cycle counts"),
            ),
    )
}

pub(super) fn run(command: &str, args: &ArgMatches) -> ExitCode {
    let result = match command {
        "trace" => capture(args).map(|()| true),
        _ => compare(args),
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
    let count = *args.get_one::<u32>("instructions").unwrap();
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
    input.rewind()?;
    let header = Header::new(
        if model == "dmg" {
            Model::Dmg
        } else {
            Model::Cgb
        },
        &rom,
        count,
    );
    let mut file = NamedTempFile::new_in(path.parent().ok_or("expected an output file")?)?;
    header.write_to(&mut file)?;
    // The duplicated descriptor shares the offset immediately after the header.
    let mut command = Process::new(adapter);
    command
        .arg(model)
        .arg(count.to_string())
        .stdin(input)
        .stdout(file.as_file().try_clone()?);
    execute(&mut command, file.as_file(), header.file_size())?;
    drop(command);
    file.rewind()?;
    let mut records = Reader::new(
        BufReader::new(file.as_file()),
        file.as_file().metadata()?.len(),
    )?;
    if records.header() != header {
        return Err("adapter modified the trace header".into());
    }
    while records.read()?.is_some() {}
    file.persist_noclobber(path)?;
    println!(
        "Captured {count} instructions ({model}) in {}",
        path.display()
    );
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
                return Err("adapter exceeded instruction budget".into());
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

fn compare(args: &ArgMatches) -> AppResult<bool> {
    let open = |side| -> AppResult<_> {
        let path = args.get_one::<PathBuf>(side).unwrap();
        let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let len = file.metadata()?.len();
        Ok(Reader::new(BufReader::new(file), len).map_err(|e| format!("{side}: {e}"))?)
    };
    let mut reference = open("reference")?;
    let mut candidate = open("candidate")?;
    let header = reference.header();
    if header.rom_hash != candidate.header().rom_hash {
        return Err("different ROMs".into());
    }
    if header.model != candidate.header().model {
        return Err("different hardware models".into());
    }
    if header.instructions != candidate.header().instructions {
        return Err("different instruction budgets".into());
    }
    let history = *args.get_one::<u32>("history").unwrap() as usize;
    let mut previous = VecDeque::with_capacity(history);
    let timing = !args.get_flag("ignore-timing");
    if !timing {
        println!("Ignoring T-cycle differences; history shows reference times");
    }
    for index in 1..=header.instructions {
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
            comparable.ticks = left.ticks;
        }
        if left != comparable {
            println!(
                "First difference before instruction #{index} ({:?})",
                header.model
            );
            for (n, instruction) in previous {
                println!("  #{n} {instruction}");
            }
            println!("reference: {left}\ncandidate: {right}");
            differences(left, right, timing);
            return Ok(false);
        }
        if history != 0 {
            if previous.len() == history {
                previous.pop_front();
            }
            previous.push_back((index, left));
        }
    }
    println!(
        "Matched {} instruction fetches ({:?})",
        header.instructions, header.model
    );
    Ok(true)
}

fn differences(a: Instruction, b: Instruction, timing: bool) {
    if timing && a.ticks != b.ticks {
        println!("  T-cycles: {} vs {}", a.ticks, b.ticks);
    }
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
