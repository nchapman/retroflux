#![doc = include_str!("../README.md")]

mod cache;
mod container;
mod cue;
mod files;
mod position;
mod track;

pub use cache::Chd;
pub use container::Header;
pub use cue::{Cue, CueFile, CueSheet, CueTrack};
pub use files::{Playlist, RelativeFile, extension_hint};
pub use position::{Position, bcd, msf};
pub use track::{Gap, Track};

use std::io::{self, Read, Seek, SeekFrom};

/// CHD's full physical CD frame, including 96 subcode bytes.
pub const FRAME_BYTES: usize = 2448;
/// Raw CD sector without subcode.
pub const SECTOR_BYTES: usize = 2352;

fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

/// BLAKE3 of the little-endian length and at most 64 evenly spaced 64 KiB
/// windows. This is a cheap save key, **not** an integrity check. Rewinds on success.
pub fn identity(source: &mut (impl Read + Seek)) -> io::Result<[u8; 32]> {
    let size = source.seek(SeekFrom::End(0))?;
    fingerprint(source, size, 64)
}

/// As [`identity`], with a known length and a smaller sampling budget (2..=64)
/// for sets of audio files. Small files contribute all their bytes.
pub fn fingerprint(
    source: &mut (impl Read + Seek),
    size: u64,
    samples: u32,
) -> io::Result<[u8; 32]> {
    const WINDOW: u64 = 65536;
    if !(2..=64).contains(&samples) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut digest = blake3::Hasher::new();
    digest.update(&size.to_le_bytes());
    let mut buf = vec![0; WINDOW as usize];
    let count = u64::from(samples);
    let span = size.saturating_sub(WINDOW);
    let stride = span / (count - 1);
    let mut offset = 0;
    for part in 0..count {
        if size > count * WINDOW {
            offset = if part + 1 == count {
                span
            } else {
                part * stride
            };
        }
        source.seek(SeekFrom::Start(offset))?;
        let chunk = &mut buf[..(size - offset).min(WINDOW) as usize];
        source.read_exact(chunk)?;
        digest.update(chunk);
        offset += chunk.len() as u64;
        if offset == size {
            break;
        }
    }
    if source.seek(SeekFrom::End(0))? != size {
        return Err(invalid("disc length changed"));
    }
    source.rewind()?;
    Ok(*digest.finalize().as_bytes())
}
