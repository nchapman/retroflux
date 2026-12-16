//! Headless, frame-boundary comparisons. Each trusted core runs in its own
//! process; the coordinator never loads a plugin or touches user saves.

mod capture;
mod peer;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_libretro::MemoryRegion;

use super::{AppResult, controls};
use capture::difference;
use peer::Peer;
pub(super) use peer::worker;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    Video,
    Audio,
    Av,
    Memory(MemoryRegion),
}

const CHANNELS: &[(&str, Channel)] = &[
    ("video", Channel::Video),
    ("audio", Channel::Audio),
    ("av", Channel::Av),
    ("system", Channel::Memory(MemoryRegion::SystemRam)),
    ("vram", Channel::Memory(MemoryRegion::VideoRam)),
    ("save", Channel::Memory(MemoryRegion::SaveRam)),
    ("rtc", Channel::Memory(MemoryRegion::Rtc)),
];

impl Channel {
    fn name(self) -> &'static str {
        CHANNELS.iter().find(|(_, c)| *c == self).unwrap().0
    }
}

fn channels(text: &str) -> Result<Vec<Channel>, String> {
    let mut selected = Vec::new();
    for name in text.split(',') {
        let &(_, channel) = CHANNELS
            .iter()
            .find(|(n, _)| *n == name)
            .ok_or_else(|| format!("unknown comparison channel {name:?}"))?;
        if selected.contains(&channel) {
            return Err(format!("duplicate comparison channel {name:?}"));
        }
        selected.push(channel);
    }
    Ok(selected)
}

#[derive(Clone)]
struct Press {
    first: u64,
    last: u64,
    mask: u16,
}

fn press(text: &str) -> Result<Press, String> {
    let syntax = "expected FRAME:BUTTON or FIRST-LAST:BUTTON (one-based, inclusive)";
    let (range, name) = text.split_once(':').ok_or(syntax)?;
    let (first, last) = range.split_once('-').unwrap_or((range, range));
    let first = first.parse().map_err(|_| syntax)?;
    let last = last.parse().map_err(|_| syntax)?;
    if first == 0 || last < first {
        return Err(syntax.into());
    }
    Ok(Press {
        first,
        last,
        mask: 1 << controls::button(name)? as usize,
    })
}

pub(super) fn commands(cli: Command) -> Command {
    let library = |name: &'static str| {
        Arg::new(name)
            .long(name)
            .required(true)
            .value_parser(value_parser!(PathBuf))
            .value_name("PATH")
            .help("Trusted libretro library; executes native code in a child process")
    };
    let option = |name: &'static str| {
        Arg::new(name)
            .long(name)
            .action(ArgAction::Append)
            .value_name("KEY=VALUE")
            .help("Override a core default for this run only (repeatable)")
    };
    let compare = Arg::new("compare")
        .long("compare")
        .value_name("CHANNELS")
        .default_value("video,audio,av")
        .value_parser(channels)
        .help("Comma-separated: video,audio,av,system,vram,save,rtc");
    let content = Arg::new("content")
        .value_name("CONTENT")
        .value_parser(value_parser!(PathBuf));
    cli.subcommand(
        Command::new("diff")
            .about("Compare two trusted software cores headlessly until their first difference")
            .arg(library("reference"))
            .arg(library("candidate"))
            .arg(option("reference-option"))
            .arg(option("candidate-option"))
            .arg(
                Arg::new("frames")
                    .long("frames")
                    .required(true)
                    .value_name("N")
                    .value_parser(value_parser!(u64).range(1..))
                    .help("Maximum number of steps per core"),
            )
            .arg(
                Arg::new("press")
                    .long("press")
                    .action(ArgAction::Append)
                    .value_name("FIRST[-LAST]:BUTTON")
                    .value_parser(press)
                    .help("Player 1, one-based inclusive frame numbers; repeat to combine buttons"),
            )
            .arg(compare.clone())
            .arg(content.clone()),
    )
    .subcommand(
        Command::new("diff-worker")
            .hide(true)
            .arg(library("core"))
            .arg(option("set-option"))
            .arg(compare)
            .arg(content)
            .arg(
                Arg::new("work")
                    .long("work")
                    .required(true)
                    .value_parser(value_parser!(PathBuf)),
            ),
    )
}

pub(super) fn run(args: &ArgMatches) -> ExitCode {
    match compare(args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn compare(args: &ArgMatches) -> AppResult<bool> {
    let channels = args.get_one::<Vec<Channel>>("compare").unwrap();
    let limit = *args.get_one::<u64>("frames").unwrap();
    let presses: Vec<_> = args
        .get_many::<Press>("press")
        .into_iter()
        .flatten()
        .collect();
    if presses.iter().any(|p| p.last > limit) {
        return Err("--press extends beyond --frames".into());
    }
    let mut a = Peer::spawn(args, "reference")?;
    let mut b = Peer::spawn(args, "candidate")?;
    let mut frame = 0;
    let mut mask = 0;
    let mut differences = Vec::new();
    // The first observation is power-on state, before either retro_run.
    loop {
        let left = a.receive(frame)?;
        let right = b.receive(frame)?;
        if left.content != right.content {
            a.close()?;
            b.close()?;
            return Err("cores selected different content; pass the same uncompressed file".into());
        }
        if left.shutdown != right.shutdown {
            differences.push(format!("shutdown: {} vs {}", left.shutdown, right.shutdown));
        }
        for (index, &channel) in channels.iter().enumerate() {
            if left.hashes[index] != right.hashes[index] {
                let detail = difference(channel, &a.inspect(index)?, &b.inspect(index)?);
                differences.push(format!("{}: {detail}", channel.name()));
            }
        }
        if !differences.is_empty() || frame == limit || left.shutdown {
            break;
        }
        frame += 1;
        mask = presses
            .iter()
            .filter(|p| (p.first..=p.last).contains(&frame))
            .fold(0, |bits, p| bits | p.mask);
        a.step(mask)?;
        b.step(mask)?;
    }
    a.close()?;
    b.close()?;
    if differences.is_empty() {
        println!(
            "Matched {frame} frames ({})",
            args.get_raw("compare")
                .unwrap()
                .next()
                .unwrap()
                .to_string_lossy()
        );
        if frame < limit {
            println!("Both cores requested shutdown");
        }
    } else {
        println!("First difference at frame {frame} (reference vs candidate; joypad {mask:#06x})");
        for detail in &differences {
            println!("  {detail}");
        }
    }
    Ok(differences.is_empty())
}
