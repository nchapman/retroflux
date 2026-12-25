use std::io::Write;
use std::ops::RangeInclusive;

use clap::{Arg, ArgMatches, Command};

use super::{AppResult, Frame, Replay};

pub(super) fn command(command: Command) -> Command {
    command
        .after_help(
            "Shows all four players at the first selected frame, then only changed players.
Each row lists all held buttons and signed left/right stick (X,Y) values.
Frame and player numbers start at 1.",
        )
        .arg(
            Arg::new("frames")
                .long("frames")
                .value_name("FIRST-LAST")
                .value_parser(parse_frames)
                .help("Inclusive one-based frame range (default: entire recording)"),
        )
}

fn parse_frames(value: &str) -> Result<RangeInclusive<u64>, &'static str> {
    let error = "expected FIRST-LAST with 1 <= FIRST <= LAST";
    let (first, last) = value.split_once('-').ok_or(error)?;
    let first = first.parse::<u64>().map_err(|_| error)?;
    let last = last.parse::<u64>().map_err(|_| error)?;
    if first == 0 || first > last {
        return Err(error);
    }
    Ok(first..=last)
}

pub(super) fn stream(
    replay: &mut Replay,
    args: &ArgMatches,
    json: bool,
    out: &mut impl Write,
) -> AppResult<()> {
    let (first, last) = args
        .get_one::<RangeInclusive<u64>>("frames")
        .cloned()
        .unwrap_or(1..=replay.frames())
        .into_inner();
    if last > replay.frames() {
        return Err(format!("--frames outside recording ({} frames)", replay.frames()).into());
    }
    for _ in 1..first {
        replay.read_frame()?;
    }
    if json {
        write!(out, r#"{{"first":{first},"last":{last},"changes":["#)?;
    }
    let mut previous = Frame::default();
    let mut separator = "";
    for frame in first..=last {
        let current = Frame(replay.read_frame()?);
        let (pads, _) = current.0.as_chunks::<10>();
        let (previous_pads, _) = previous.0.as_chunks::<10>();
        for (port, (pad, old)) in pads.iter().zip(previous_pads).enumerate() {
            if frame != first && pad == old {
                continue;
            }
            let player = port + 1;
            let buttons = pressed(u16::from_le_bytes([pad[0], pad[1]]));
            let [lx, ly, rx, ry] = [2, 4, 6, 8].map(|i| i16::from_le_bytes([pad[i], pad[i + 1]]));
            if json {
                write!(
                    out,
                    r#"{separator}{{"frame":{frame},"player":{player},"buttons":["#
                )?;
                for (i, name) in buttons.enumerate() {
                    if i != 0 {
                        write!(out, ",")?;
                    }
                    write!(out, "\"{name}\"")?;
                }
                write!(out, r#"],"left":[{lx},{ly}],"right":[{rx},{ry}]}}"#)?;
                separator = ",";
            } else {
                let held = buttons.collect::<Vec<_>>().join("+");
                let held = if held.is_empty() { "-" } else { &held };
                writeln!(
                    out,
                    "Frame {frame} P{player}: {held} left=({lx},{ly}) right=({rx},{ry})"
                )?;
            }
        }
        previous = current;
    }
    if json {
        writeln!(out, "]}}")?;
    }
    Ok(())
}

fn pressed(bits: u16) -> impl Iterator<Item = &'static str> {
    const BUTTONS: [&str; 16] = [
        "B", "Y", "Select", "Start", "Up", "Down", "Left", "Right", "A", "X", "L", "R", "L2", "R2",
        "L3", "R3",
    ];
    BUTTONS
        .into_iter()
        .enumerate()
        .filter_map(move |(id, name)| (bits & (1 << id) != 0).then_some(name))
}
