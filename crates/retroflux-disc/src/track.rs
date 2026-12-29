use crate::invalid;
use std::io::{self, Read, Seek, SeekFrom};

/// Gap length in frames. A stored gap consumes image space; a virtual gap does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gap {
    pub frames: u32,
    pub stored: bool,
}
impl Gap {
    pub fn stored_frames(self) -> u32 {
        if self.stored { self.frames } else { 0 }
    }
}

/// One CHD track. Type names are preserved rather than filtered by console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub tag: [u8; 4],
    pub number: u8,
    pub kind: String,
    pub subtype: Option<String>,
    /// FRAMES includes stored pregap and PAD, but not four-frame alignment.
    pub frames: u32,
    pub pad: u32,
    pub pregap: Gap,
    /// Exact PGTYPE token (including the storage prefix `V`, if present).
    pub pgtype: Option<String>,
    pub pgsub: Option<String>,
    pub postgap: Gap,
    /// Physical frame of the track's first stored byte, before any stored pregap.
    pub offset: u32,
}

impl Track {
    /// Physical start of INDEX 01.
    pub fn data_start(&self) -> u32 {
        self.offset + self.pregap.stored_frames()
    }
    /// Playable frames after stored pregap, excluding GD padding.
    pub fn sectors(&self) -> u32 {
        self.frames - self.pregap.stored_frames() - self.pad
    }
    /// First physical frame after alignment padding.
    pub fn next_offset(&self) -> u32 {
        self.offset + self.frames.next_multiple_of(4)
    }

    fn parse(tag: [u8; 4], text: &str, offset: u32) -> io::Result<Self> {
        let mut fields = std::collections::BTreeMap::new();
        for token in text.trim_end_matches('\0').split_ascii_whitespace() {
            let (key, value) = token
                .split_once(':')
                .ok_or_else(|| invalid("invalid CHD track token"))?;
            if value.is_empty() || value.contains('\0') || fields.insert(key, value).is_some() {
                return Err(invalid("empty or duplicate CHD track field"));
            }
        }
        let number = |name: &str, default| -> io::Result<u32> {
            let value = fields.get(name).map_or(default, |s| s.parse().ok());
            value
                .filter(|v| *v <= 1_000_000)
                .ok_or_else(|| invalid(format!("invalid CHD {name}")))
        };
        let token = |name: &str| fields.get(name).map(|s| s.to_string());
        let pgtype = token("PGTYPE");
        let track = Self {
            tag,
            offset,
            number: u8::try_from(number("TRACK", None)?)
                .map_err(|_| invalid("invalid CHD track number"))?,
            kind: token("TYPE").ok_or_else(|| invalid("missing CHD track type"))?,
            subtype: token("SUBTYPE"),
            frames: number("FRAMES", None)?,
            pad: number("PAD", Some(0))?,
            pregap: Gap {
                frames: number("PREGAP", Some(0))?,
                stored: pgtype.as_deref().is_some_and(|s| s.starts_with('V')),
            },
            pgtype,
            pgsub: token("PGSUB"),
            postgap: Gap {
                frames: number("POSTGAP", Some(0))?,
                stored: false,
            },
        };
        if track.pregap.stored_frames() + track.pad >= track.frames {
            return Err(invalid("CHD track has no sectors"));
        }
        Ok(track)
    }
}

pub(super) fn tracks(
    reader: &mut (impl Read + Seek),
    mut at: u64,
    header_len: u64,
    size: u64,
    frames: u32,
) -> io::Result<Vec<Track>> {
    let mut seen = std::collections::BTreeSet::new();
    let mut result = Vec::new();
    let mut offset = 0;
    while at != 0 {
        if seen.len() >= 256 || !seen.insert(at) || !(header_len..=size - 16).contains(&at) {
            return Err(invalid("invalid CHD metadata chain"));
        }
        reader.seek(SeekFrom::Start(at))?;
        let mut record = [0; 16];
        reader.read_exact(&mut record)?;
        let tag = record[..4].try_into().unwrap();
        let len = u32::from_be_bytes(record[4..8].try_into().unwrap()) & 0x00ff_ffff;
        if u64::from(len) > size - at - 16 {
            return Err(invalid("truncated CHD metadata"));
        }
        at = u64::from_be_bytes(record[8..].try_into().unwrap());
        if !matches!(&tag, b"CHTR" | b"CHT2" | b"CHGT" | b"CHGD") {
            continue;
        }
        if len > 4096 || result.len() >= 99 {
            return Err(invalid("oversize CHD track list"));
        }
        let mut bytes = vec![0; len as usize];
        reader.read_exact(&mut bytes)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| invalid("invalid CHD metadata text"))?;
        let track = Track::parse(tag, text, offset)?;
        if usize::from(track.number) != result.len() + 1 || offset + track.frames > frames {
            return Err(invalid("invalid CHD track order or extent"));
        }
        offset = track.next_offset();
        result.push(track);
    }
    if result.is_empty() {
        return Err(invalid("missing CHD track metadata"));
    }
    Ok(result)
}
