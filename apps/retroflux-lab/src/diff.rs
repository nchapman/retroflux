//! Headless, frame-boundary comparisons. Each trusted core runs in its own
//! process; the coordinator never loads a plugin or touches user saves.

pub(super) mod audio_probe;
mod capture;
mod controllers;
mod peer;
mod playtest;
pub(super) mod suite;
pub(super) use playtest::run as play;

use std::path::PathBuf;
use std::process::ExitCode;

use crate::recording::{self, Frame, Replay};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_core::InputSource;
use retroflux_libretro::MemoryRegion;

use super::AppResult;
use capture::difference;
use peer::Peer;
pub(super) use peer::worker;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    Video,
    Audio,
    Av,
    Memory(MemoryRegion),
    Rumble,
}

const CHANNELS: &[(&str, Channel)] = &[
    ("video", Channel::Video),
    ("audio", Channel::Audio),
    ("av", Channel::Av),
    ("system", Channel::Memory(MemoryRegion::SystemRam)),
    ("vram", Channel::Memory(MemoryRegion::VideoRam)),
    ("save", Channel::Memory(MemoryRegion::SaveRam)),
    ("rtc", Channel::Memory(MemoryRegion::Rtc)),
    ("rumble", Channel::Rumble),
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
        mask: 1 << name.parse::<retroflux_core::Button>()? as usize,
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
        .help("Comma-separated: video,audio,av,system,vram,save,rtc,rumble");
    let content = Arg::new("content")
        .value_name("CONTENT")
        .value_parser(value_parser!(PathBuf));
    cli.subcommand(suite::command(
        library("reference"),
        library("candidate"),
        option("candidate-option"),
    ))
    .subcommand(suite::boot::command(
        library("reference"),
        library("candidate"),
        option("candidate-option"),
    ))
    .subcommand(audio_probe::command(
        library("core"),
        option("set-option"),
        content.clone(),
    ))
    .subcommand(suite::bench_worker::command())
    .subcommand(playtest::command(library("core"), content.clone()))
    .subcommand(
        Command::new("diff")
            .about("Compare two trusted software cores headlessly until their first difference")
            .arg(crate::firmware::argument())
            .arg(library("reference"))
            .arg(library("candidate"))
            .arg(option("reference-option"))
            .arg(option("candidate-option"))
            .args(controllers::arguments())
            .arg(recording::replay_arg().conflicts_with_all([
                "press",
                "reference-controller",
                "candidate-controller",
            ]))
            .arg(
                Arg::new("frames")
                    .long("frames")
                    .required_unless_present("replay-input")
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
            .arg(
                Arg::new("first-per-channel")
                    .long("first-per-channel")
                    .action(ArgAction::SetTrue)
                    .help("Continue until each selected channel differs or the window ends"),
            )
            .arg(compare.clone())
            .arg(content.clone()),
    )
    .subcommand(
        Command::new("diff-worker")
            .hide(true)
            .arg(library("core"))
            .arg(
                Arg::new("verbose-core-logs")
                    .long("verbose-core-logs")
                    .value_parser(value_parser!(bool)),
            )
            .arg(
                Arg::new("recording")
                    .long("recording")
                    .action(ArgAction::SetTrue),
            )
            .arg(
                Arg::new("audio-probe")
                    .long("audio-probe")
                    .action(ArgAction::SetTrue),
            )
            .arg(playtest::single_pad_arg())
            .arg(
                Arg::new("controller")
                    .long("controller")
                    .action(ArgAction::Append)
                    .conflicts_with("single-pad"),
            )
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

fn memory_error(
    channels: &[Channel],
    left: &peer::Summary,
    right: &peer::Summary,
    frame: u64,
) -> Option<String> {
    if left.unavailable | right.unavailable == 0
        && left.invalid.is_none()
        && right.invalid.is_none()
    {
        return None;
    }
    let mut errors = Vec::new();
    for (index, channel) in channels.iter().enumerate() {
        let bit = 1 << index;
        let sides = match (left.unavailable & bit != 0, right.unavailable & bit != 0) {
            (true, true) => "reference and candidate",
            (true, false) => "reference",
            (false, true) => "candidate",
            (false, false) => continue,
        };
        errors.push(format!("{} unavailable on {sides}", channel.name()));
    }
    let describe = |side: &str, (index, reason): &(usize, String)| {
        let name = channels[*index].name();
        format!("invalid {name} memory on {side} at frame {frame}: {reason}")
    };
    match (&left.invalid, &right.invalid) {
        (None, None) => return Some(format!("{} at frame {frame}", errors.join("; "))),
        (Some(x), Some(y)) if x == y => errors.push(describe("reference and candidate", x)),
        (reference, candidate) => {
            if let Some(x) = reference {
                errors.push(describe("reference", x));
            }
            if let Some(y) = candidate {
                errors.push(describe("candidate", y));
            }
        }
    }
    Some(errors.join("; "))
}

#[derive(serde::Serialize)]
struct ByteDifference {
    offset: usize,
    reference: u8,
    candidate: u8,
}

#[derive(serde::Serialize)]
struct RumbleDifference {
    port: usize,
    motor: &'static str,
    reference: u16,
    candidate: u16,
}

#[derive(serde::Serialize)]
struct Difference {
    channel: &'static str,
    #[serde(flatten)]
    byte: Option<ByteDifference>,
    #[serde(flatten)]
    rumble: Option<RumbleDifference>,
    #[serde(skip)]
    detail: String,
}

impl std::fmt::Display for Difference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.channel, self.detail)
    }
}

struct Comparison {
    frame: u64,
    shutdown: bool,
    mask: u16,
    remaining: Vec<Channel>,
    differences: Vec<Difference>,
}

fn print_differences(frame: u64, mask: u16, differences: &[Difference]) {
    println!("First difference at frame {frame} (reference vs candidate; joypad {mask:#06x})");
    for detail in differences {
        println!("  {detail}");
    }
}

fn compare(args: &ArgMatches) -> AppResult<bool> {
    let channels = args.get_one::<Vec<Channel>>("compare").unwrap();
    let replay = args
        .get_one::<PathBuf>("replay-input")
        .map(|path| Replay::open(path))
        .transpose()?;
    let layout = match &replay {
        Some(recording) => recording.layout().clone(),
        None => controllers::from_args(args)?,
    };
    let limit = args
        .get_one::<u64>("frames")
        .copied()
        .unwrap_or(u64::MAX)
        .min(replay.as_ref().map_or(u64::MAX, Replay::frames));
    let presses: Vec<_> = args
        .get_many::<Press>("press")
        .into_iter()
        .flatten()
        .collect();
    if presses.iter().any(|p| p.last > limit) {
        return Err("--press extends beyond --frames".into());
    }
    let firmware = crate::firmware::Firmware::standalone(args)?;
    crate::firmware::print(&firmware.pins);
    let first_per_channel = args.get_flag("first-per-channel");
    let Comparison {
        frame,
        shutdown,
        mask,
        remaining,
        differences,
    } = compare_frames(
        (
            Peer::spawn(
                args,
                "reference",
                &firmware,
                replay.as_ref(),
                &layout.reference,
            )?,
            Peer::spawn(
                args,
                "candidate",
                &firmware,
                replay.as_ref(),
                &layout.candidate,
            )?,
        ),
        channels,
        limit,
        replay,
        &presses,
        first_per_channel.then_some(print_differences),
        |_, _, _, _| Ok(()),
    )?;
    if !differences.is_empty() {
        if !first_per_channel {
            print_differences(frame, mask, &differences);
            return Ok(false);
        }
        println!("Later differences are observations, not independent root causes.");
    }
    if !remaining.is_empty() {
        let names = remaining
            .iter()
            .map(|c| c.name())
            .collect::<Vec<_>>()
            .join(",");
        if first_per_channel && frame < limit {
            println!("Incomplete after frame {frame} of {limit} ({names})");
            if shutdown {
                return Err(format!("both cores requested shutdown before frame {limit}").into());
            }
        } else {
            println!("Matched {frame} frames ({names})");
            if frame < limit {
                println!("Both cores requested shutdown");
            }
        }
    }
    Ok(differences.is_empty())
}

// The CLI and acceptance suites use exactly the same worker checks. Suites
// additionally fingerprint the reference stream without parsing CLI output.
fn compare_frames(
    (mut a, mut b): (Peer, Peer),
    channels: &[Channel],
    limit: u64,
    mut replay: Option<Replay>,
    presses: &[&Press],
    first_per_channel: Option<fn(u64, u16, &[Difference])>,
    mut observe: impl FnMut(u64, &peer::Summary, &mut Peer, &mut Peer) -> AppResult<()>,
) -> AppResult<Comparison> {
    let mut frame = 0;
    let mut input = Frame::default();
    let mut differences = Vec::new();
    // Keep the worker channel indices fixed and validate every requested block,
    // even after we stop fetching details for a channel.
    let mut remaining = channels.to_vec();
    // The first observation is power-on state, before either retro_run.
    loop {
        let left = a.receive(frame)?;
        let right = b.receive(frame)?;
        if left.content != right.content {
            a.close()?;
            b.close()?;
            return Err("cores selected different content; pass the same uncompressed file".into());
        }
        if let (Some(recording), Some(id)) = (&replay, left.content)
            && let Err(error) = recording.check_content(id)
        {
            a.close()?;
            b.close()?;
            return Err(error.into());
        }
        if let Some(error) = memory_error(channels, &left, &right, frame) {
            a.close()?;
            b.close()?;
            return Err(error.into());
        }
        if let Err(error) = observe(frame, &left, &mut a, &mut b) {
            a.close()?;
            b.close()?;
            return Err(error);
        }
        let previous = differences.len();
        if left.shutdown != right.shutdown {
            differences.push(Difference {
                channel: "shutdown",
                byte: None,
                rumble: None,
                detail: format!("{} vs {}", left.shutdown, right.shutdown),
            });
        }
        for (index, &channel) in channels.iter().enumerate() {
            if left.hashes[index] != right.hashes[index] && remaining.contains(&channel) {
                differences.push(difference(channel, &a.inspect(index)?, &b.inspect(index)?));
                remaining.retain(|&c| c != channel);
            }
        }
        // Report completed boundaries even if a later step or teardown fails.
        if let Some(report) = first_per_channel
            && differences.len() > previous
        {
            report(frame, input.joypad(0).0, &differences[previous..]);
        }
        if frame == limit
            || left.shutdown
            || right.shutdown
            || remaining.is_empty()
            || (first_per_channel.is_none() && !differences.is_empty())
        {
            a.close()?;
            b.close()?;
            return Ok(Comparison {
                frame,
                shutdown: left.shutdown && right.shutdown,
                mask: input.joypad(0).0,
                remaining,
                differences,
            });
        }
        frame += 1;
        if let Some(recording) = &mut replay {
            input = Frame(recording.read_frame()?);
        } else {
            let mask = presses
                .iter()
                .filter(|p| (p.first..=p.last).contains(&frame))
                .fold(0, |bits, p| bits | p.mask);
            input.0[..2].copy_from_slice(&mask.to_le_bytes());
        }
        a.step(input)?;
        b.step(input)?;
    }
}
