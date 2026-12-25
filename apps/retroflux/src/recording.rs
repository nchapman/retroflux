//! A recording stores one virtual controller frame per emulation step, never
//! keyboard events, presentation times or a core's input polling schedule.

use std::path::PathBuf;

use clap::{Arg, ArgGroup, Command, value_parser};
use retroflux_core::InputSource;
use retroflux_libretro::LibretroSession;
pub(super) use retroflux_recording::{Frame, Recording, Replay};

use super::AppResult;
use crate::config::Recording as Request;

fn replay_arg() -> Arg {
    Arg::new("replay-input")
        .long("replay-input")
        .value_name("PATH")
        .value_parser(value_parser!(PathBuf))
        .help("Replay inputs from power-on without user saves or preferences; stop at end")
}

pub(super) fn arguments(run: Command) -> Command {
    run.arg(
        Arg::new("record-input")
            .long("record-input")
            .value_name("PATH")
            .value_parser(value_parser!(PathBuf))
            .help("Record neutral inputs from power-on to a new .rfr file (.rfm for legacy; no user saves or preferences)"),
    )
    .arg(replay_arg())
    .group(
        ArgGroup::new("recording")
            .args(["record-input", "replay-input"])
            .conflicts_with_all([
                "inspection",
                "load-state",
                "save-state",
                "save-dir",
                "reset-options",
                "controller",
            ]),
    )
}

/// Hash the selected archive member, distinguishing no content from an empty file.
pub(super) fn content_id(session: &LibretroSession) -> AppResult<[u8; 32]> {
    if let Some(subsystem) = session.subsystem() {
        return Ok(retroflux_runtime::SubsystemIdentity::new(
            &subsystem.ident,
            session.component_readers(),
        )?
        .content_id());
    }
    Ok(retroflux_recording::content_id(session.content_reader()?)?)
}

#[derive(Default)]
pub(super) enum RecordingMode {
    #[default]
    Off,
    Record(Box<Recording>),
    Play(Box<Replay>),
}

impl RecordingMode {
    pub fn start(request: Option<&Request>, session: &LibretroSession) -> AppResult<Self> {
        match request {
            Some(Request::Record(path)) => Ok(Self::Record(Box::new(Recording::create(
                path,
                content_id(session)?,
            )?))),
            Some(Request::Replay(path)) => {
                let replay = Replay::open(path)?;
                replay.check_content(content_id(session)?)?;
                Ok(Self::Play(Box::new(replay)))
            }
            None => Ok(Self::Off),
        }
    }

    pub fn budget(&self, limit: Option<usize>) -> AppResult<usize> {
        if let Self::Play(replay) = self {
            let frames = usize::try_from(replay.frames())?;
            return Ok(limit.unwrap_or(frames).min(frames));
        }
        limit.ok_or_else(|| "headless playback requires --frames or --replay-input".into())
    }

    pub fn advance(&mut self, live: &mut dyn InputSource) -> AppResult<Option<Frame>> {
        match self {
            Self::Off => Ok(None),
            Self::Play(replay) => Ok(Some(Frame(replay.read_frame()?))),
            Self::Record(out) => {
                let frame = Frame::sample(live);
                out.push(frame)?;
                Ok(Some(frame))
            }
        }
    }

    pub fn finish(self, steps: usize) -> AppResult<()> {
        match self {
            Self::Record(out) => {
                let path = out.path().to_owned();
                out.publish(steps, |_| Ok(()))?;
                println!("Recorded {steps} input frames: {}", path.display());
            }
            Self::Play(replay) => println!("Replayed {steps} of {} input frames", replay.frames()),
            Self::Off => {}
        }
        Ok(())
    }
}
