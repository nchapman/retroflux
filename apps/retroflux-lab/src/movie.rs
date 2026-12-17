use std::path::PathBuf;

use clap::{Arg, value_parser};
#[cfg(unix)]
use retroflux_libretro::LibretroSession;
#[cfg(unix)]
pub(super) use retroflux_movie::{Frame, Recording, Replay};

#[cfg(unix)]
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
    Ok(retroflux_movie::content_id(session.content_reader()?)?)
}
