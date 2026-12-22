//! Offline tools for verified controller recordings.
mod inspect;

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
#[cfg(unix)]
use retroflux_libretro::LibretroSession;
pub(super) use retroflux_recording::{Frame, Recording, Replay};

use super::AppResult;

pub(super) fn replay_arg() -> Arg {
    Arg::new("replay-input")
        .long("replay-input")
        .value_name("PATH")
        .value_parser(value_parser!(PathBuf))
        .help("Replay inputs from power-on without user saves or preferences; stop at end")
}

/// Hash the selected archive member, distinguishing no content from an empty file.
#[cfg(unix)]
pub(super) fn content_id(session: &LibretroSession) -> AppResult<[u8; 32]> {
    Ok(retroflux_recording::content_id(session.content_reader()?)?)
}

pub(super) fn commands(cli: Command) -> Command {
    let command = |name: &'static str, about: &'static str| {
        Command::new(name).about(about).arg(
            Arg::new("input")
                .required(true)
                .value_name("INPUT")
                .help("Input recording (.rfr or legacy .rfm)")
                .value_parser(value_parser!(PathBuf)),
        )
    };
    cli.subcommand(
        Command::new("recording")
            .about("Check and inspect input recordings without a core or game")
            .subcommand_required(true)
            .arg_required_else_help(true)
            .arg(
                Arg::new("json")
                    .long("json")
                    .global(true)
                    .action(ArgAction::SetTrue)
                    .help("Write a JSON object to stdout"),
            )
            .subcommand(command(
                "info",
                "Show encoding, frame count, content ID and logical checksum",
            ))
            .subcommand(command(
                "verify",
                "Validate the complete recording and its checksum (not gameplay)",
            ))
            .subcommand(inspect::command(command(
                "inspect",
                "Stream button and stick changes by player",
            )))
            .subcommand(
                command(
                    "convert",
                    "Convert to .rfr and verify replay identity before publishing",
                )
                .arg(
                    Arg::new("output")
                        .long("output")
                        .required(true)
                        .value_name("PATH")
                        .value_parser(value_parser!(PathBuf))
                        .help("New .rfr file (never overwritten)"),
                ),
            ),
    )
}

pub(super) fn run(args: &ArgMatches) -> ExitCode {
    let (command, args) = args.subcommand().expect("required by clap");
    match execute(command, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: recording {command}: {error}");
            ExitCode::from(2)
        }
    }
}

fn execute(command: &str, args: &ArgMatches) -> AppResult<()> {
    // Replay::open verifies the entire stream, even for a short inspection.
    let source = args.get_one::<PathBuf>("input").unwrap();
    let mut replay = Replay::open(source)?;
    let json = args.get_flag("json");
    let mut out = io::BufWriter::new(io::stdout().lock());
    if command == "info" {
        return info(replay, source, json, &mut out);
    }
    let mut encoding = replay.encoding();
    let title = match command {
        "verify" => "Verified recording".to_owned(),
        "inspect" => {
            inspect::stream(&mut replay, args, json, &mut out)?;
            return Ok(out.flush()?);
        }
        "convert" => {
            let path = args.get_one::<PathBuf>("output").unwrap();
            encoding = convert(&mut replay, path)?;
            format!("Converted and verified {}", path.display())
        }
        _ => unreachable!("unknown recording command"),
    };
    let frames = replay.frames;
    let content = blake3::Hash::from(replay.content());
    let checksum = blake3::Hash::from(replay.checksum);
    if json {
        writeln!(
            out,
            r#"{{"verified":true,"encoding":"{encoding}","frames":{frames},"content_id":"{content}","checksum":"{checksum}"}}"#
        )?;
    } else {
        writeln!(out, "{title}: {frames} frames ({encoding})")?;
        writeln!(out, "Content ID: {content}\nLogical checksum: {checksum}")?;
    }
    Ok(out.flush()?)
}

fn info(mut replay: Replay, path: &Path, json: bool, out: &mut impl Write) -> AppResult<()> {
    let mut active = [false; 4];
    let mut analog = false;
    for _ in 0..replay.frames {
        let frame = replay.read_frame()?;
        for (player, pad) in active.iter_mut().zip(frame.as_chunks::<10>().0) {
            *player |= *pad != [0; 10];
            analog |= pad[2..] != [0; 8];
        }
    }
    let players: Vec<_> = (1..=4).filter(|&i| active[i - 1]).collect();
    let content = blake3::Hash::from(replay.content());
    let checksum = blake3::Hash::from(replay.checksum);
    let stored = path.metadata()?.len();
    let raw = replay.frames * retroflux_recording::FRAME_BYTES as u64;
    let encoding = replay.encoding();
    let describe = |devices: &[(u32, u32)]| {
        devices
            .iter()
            .map(|(port, device)| format!("{}={device}", port + 1))
            .collect::<Vec<_>>()
    };
    let reference = describe(&replay.layout.reference);
    let candidate = describe(&replay.layout.candidate);
    if json {
        let mut report = serde_json::json!({
            "verified": true, "encoding": encoding, "frames": replay.frames,
            "content_id": content.to_string(), "checksum": checksum.to_string(),
            "single_pad": replay.single_pad, "active_players": players, "analog": analog, "stored_bytes": stored, "input_bytes": raw
        });
        if !replay.layout.is_empty() {
            report["reference_controllers"] = serde_json::json!(reference);
            report["candidate_controllers"] = serde_json::json!(candidate);
        }
        writeln!(out, "{report}")?;
    } else {
        let pads = players
            .iter()
            .map(|i| format!("P{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let controls = if players.is_empty() {
            "neutral"
        } else if analog {
            "analog"
        } else {
            "digital"
        };
        writeln!(out, "Recording  {}  (verified)", path.display())?;
        if replay.single_pad {
            writeln!(out, "  Devices    P1 digital joypad, P2 disconnected")?;
        }
        for (side, devices) in [("Reference", reference), ("Candidate", candidate)] {
            if !devices.is_empty() {
                writeln!(out, "  {side} controllers: {}", devices.join(", "))?;
            }
        }
        writeln!(out, "  Frames     {}", replay.frames)?;
        writeln!(
            out,
            "  Input      {controls}{}",
            if pads.is_empty() {
                String::new()
            } else {
                format!("  {pads}")
            }
        )?;
        writeln!(
            out,
            "  Storage    {stored} bytes ({encoding}) / {raw} input bytes"
        )?;
        writeln!(out, "  Content    {content}")?;
        writeln!(out, "  Identity   {checksum}")?;
    }
    Ok(out.flush()?)
}

fn convert(input: &mut Replay, path: &Path) -> AppResult<&'static str> {
    if path
        .extension()
        .is_none_or(|ext| !ext.eq_ignore_ascii_case("rfr"))
    {
        return Err("--output must have a .rfr extension".into());
    }
    let limit = retroflux_recording::MAX_STEPS;
    if input.frames > limit {
        return Err(format!(
            "cannot convert {} steps: .rfr supports at most {limit}",
            input.frames
        )
        .into());
    }
    let steps = usize::try_from(input.frames)?;
    let mut recording =
        Recording::create_with_layout(path, input.content(), input.single_pad, &input.layout)?;
    for _ in 0..steps {
        recording.push(Frame(input.read_frame()?))?;
    }
    let mut encoding = None;
    recording.publish(steps, |temp| {
        let converted = Replay::open(temp)?;
        if converted.encoding() == "raw" {
            return Err("expected a compressed .rfr recording".into());
        }
        converted.check_content(input.content())?;
        if converted.frames != input.frames || converted.checksum != input.checksum {
            return Err("converted recording differs from input".into());
        }
        encoding = Some(converted.encoding());
        Ok(())
    })?;
    Ok(encoding.expect("publish verified the temporary recording"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_legacy_input_is_rejected_before_reading_steps() -> AppResult<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source.rfm");
        let output = dir.path().join("converted.rfr");
        let mut recording = Recording::create(&source, [0; 32])?;
        recording.push(Frame::default())?;
        recording.publish(1, |_| Ok(()))?;
        let mut input = Replay::open(&source)?;
        input.frames = 16_777_217;
        let error = convert(&mut input, &output).unwrap_err();
        assert!(error.to_string().contains("16777216"), "{error}");
        assert_eq!(input.read_frame()?, Frame::default().0);
        assert!(!output.try_exists()?);
        Ok(())
    }

    #[test]
    fn mismatched_identity_prevents_publication() -> AppResult<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source.rfm");
        let output = dir.path().join("converted.rfr");
        let mut recording = Recording::create(&source, [0; 32])?;
        recording.push(Frame::default())?;
        recording.publish(1, |_| Ok(()))?;
        let mut replay = Replay::open(&source)?;
        // Simulate a stream that no longer matches its initially verified identity.
        replay.checksum[0] ^= 1;
        let error = convert(&mut replay, &output).unwrap_err();
        assert!(error.to_string().contains("differs from input"));
        assert!(!output.try_exists()?);
        Ok(())
    }
}
