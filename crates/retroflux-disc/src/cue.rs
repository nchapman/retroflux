use crate::{Gap, RelativeFile, invalid};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

/// A FILE declaration. Names are not trusted paths; use a confined resolver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueFile {
    pub name: String,
    pub format: String,
}

/// Times are file-local frames at 75 Hz, never adjusted for virtual gaps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueTrack {
    pub file: usize,
    pub number: u8,
    pub kind: String,
    pub index_zero: Option<u32>,
    pub index_one: u32,
    pub pregap: Gap,
    pub postgap: Gap,
    /// Additional INDEX numbers from 02 onwards and their file times.
    pub indexes: Vec<(u8, u32)>,
    pub flags: Vec<String>,
}

impl CueTrack {
    pub fn sector_bytes(&self) -> Option<usize> {
        match self.kind.as_str() {
            "MODE1/2048" | "MODE2/2048" => Some(2048),
            "MODE2/2336" | "CDI/2336" => Some(2336),
            "MODE1/2352" | "MODE2/2352" | "CDI/2352" | "AUDIO" => Some(2352),
            _ => None,
        }
    }
    fn first(&self) -> u32 {
        self.index_zero.unwrap_or(self.index_one)
    }
}

/// Parsed CUE without filesystem access. Split FILE boundaries and gap storage
/// are explicit; fields such as REM LOOP remain available to the core.
#[derive(Debug, Default)]
pub struct CueSheet {
    pub files: Vec<CueFile>,
    pub tracks: Vec<CueTrack>,
    pub remarks: Vec<String>,
}

// Keep source locations through mount without changing the public sheet.
#[derive(Default)]
struct Declarations {
    files: Vec<Location>,
    tracks: Vec<Location>,
}

#[derive(Clone, Copy)]
struct Location {
    line: usize,
    file: usize,
    track: Option<usize>,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CUE line {}", self.line)?;
        if self.file != 0 {
            write!(f, ", FILE {}", self.file)?;
        }
        if let Some(number) = self.track {
            write!(f, ", TRACK {number}")?;
        }
        Ok(())
    }
}

impl Location {
    fn invalid(self, reason: &str) -> io::Error {
        invalid(format!("{self}: {reason}"))
    }

    fn context(self, err: io::Error) -> io::Error {
        io::Error::new(err.kind(), format!("{self}: {err}"))
    }
}

fn pair(args: &str) -> io::Result<(&str, &str)> {
    args.split_once(char::is_whitespace)
        .map(|(a, b)| (a, b.trim()))
        .filter(|(_, b)| !b.is_empty())
        .ok_or_else(|| invalid("missing CUE argument"))
}

fn time(value: &str) -> io::Result<u32> {
    let mut parts = value.split(':');
    let mut component = |limit| {
        parts
            .next()
            .and_then(|part| part.parse::<u32>().ok())
            .filter(|n| *n < limit)
            .ok_or_else(|| invalid("invalid CUE time"))
    };
    let frames = component(1000)? * 4500 + component(60)? * 75 + component(75)?;
    if parts.next().is_some() {
        return Err(invalid("invalid CUE time"));
    }
    Ok(frames)
}

impl CueFile {
    fn parse(args: &str) -> io::Result<Self> {
        let (name, format) = if let Some(quoted) = args.strip_prefix('"') {
            let (name, rest) = quoted
                .split_once('"')
                .ok_or_else(|| invalid("unclosed CUE filename"))?;
            if !rest.starts_with(char::is_whitespace) {
                return Err(invalid("missing CUE file type"));
            }
            (name, rest.trim())
        } else {
            pair(args)?
        };
        if name.is_empty()
            || name.len() > 2048
            || name.contains('"')
            || format.split_ascii_whitespace().count() != 1
        {
            return Err(invalid("invalid CUE file declaration"));
        }
        Ok(Self {
            name: name.into(),
            format: format.to_ascii_uppercase(),
        })
    }
}

#[derive(Default)]
struct Pending {
    number: u8,
    kind: String,
    pregap: Option<u32>,
    postgap: Option<u32>,
    indexes: Vec<(u8, u32)>,
    flags: Vec<String>,
}

impl Pending {
    fn directive(&mut self, op: &str, args: &str) -> io::Result<()> {
        match op {
            "PREGAP" if self.indexes.is_empty() && self.pregap.is_none() => {
                self.pregap = Some(time(args)?)
            }
            "POSTGAP" if !self.indexes.is_empty() && self.postgap.is_none() => {
                self.postgap = Some(time(args)?)
            }
            "FLAGS" if self.flags.is_empty() && !args.is_empty() => {
                self.flags = args
                    .split_ascii_whitespace()
                    .map(str::to_ascii_uppercase)
                    .collect()
            }
            "INDEX" if self.postgap.is_none() => {
                let (number, value) = pair(args)?;
                let index = number
                    .parse::<u8>()
                    .map_err(|_| invalid("invalid CUE index"))?;
                let at = time(value)?;
                let valid = match self.indexes.last() {
                    None => index == 1 || (index == 0 && self.pregap.is_none()),
                    Some(&(prior, before)) => index < 100 && index == prior + 1 && at > before,
                };
                if !valid {
                    return Err(invalid("duplicate or out of order CUE index"));
                }
                self.indexes.push((index, at));
            }
            _ => return Err(invalid("unknown or misplaced CUE directive")),
        }
        Ok(())
    }

    fn finish(self, sheet: &mut CueSheet, declarations: &Declarations) -> io::Result<()> {
        let file = sheet.files.len() - 1;
        let here = declarations.tracks[usize::from(self.number) - 1];
        let mut indexes = self.indexes.into_iter().peekable();
        let zero = indexes.next_if(|(n, _)| *n == 0).map(|(_, t)| t);
        let (_, one) = indexes
            .next()
            .ok_or_else(|| here.invalid("CUE track requires INDEX 01"))?;
        if let Some(last) = sheet.tracks.last().filter(|t| t.file == file)
            && zero.unwrap_or(one) <= last.indexes.last().map_or(last.index_one, |&(_, t)| t)
        {
            return Err(here.invalid("overlapping CUE tracks"));
        }
        sheet.tracks.push(CueTrack {
            file,
            number: self.number,
            kind: self.kind,
            index_zero: zero,
            index_one: one,
            pregap: Gap {
                frames: zero.map_or(self.pregap.unwrap_or(0), |z| one - z),
                stored: zero.is_some(),
            },
            postgap: Gap {
                frames: self.postgap.unwrap_or(0),
                stored: false,
            },
            indexes: indexes.collect(),
            flags: self.flags,
        });
        Ok(())
    }
}

impl CueSheet {
    /// Parse up to 99 sequential tracks in at most 1 MiB of UTF-8 text.
    pub fn parse(text: &str) -> io::Result<Self> {
        Self::parse_with_lines(text, true).map(|(sheet, _)| sheet)
    }

    fn parse_with_lines(text: &str, name_trackless_file: bool) -> io::Result<(Self, Declarations)> {
        if text.len() > 1 << 20 || text.contains('\0') {
            return Err(invalid("invalid or oversize CUE"));
        }
        let mut sheet = Self::default();
        let mut declarations = Declarations::default();
        let mut pending: Option<Pending> = None;
        for (line, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let mut here = Location {
                line: line + 1,
                file: sheet.files.len(),
                track: None,
            };
            let raw = raw.trim();
            let (op, args) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
            let args = args.trim();
            let op = op.to_ascii_uppercase();
            if matches!(op.as_str(), "FILE" | "TRACK")
                && let Some(track) = pending.take()
            {
                track.finish(&mut sheet, &declarations)?;
            }
            match op.as_str() {
                "" | "TITLE" | "PERFORMER" | "SONGWRITER" | "ISRC" | "CATALOG" | "CDTEXTFILE" => (),
                "REM" => sheet.remarks.push(args.into()),
                "FILE" => {
                    sheet.check_file(&declarations, name_trackless_file)?;
                    here.file += 1;
                    sheet
                        .files
                        .push(CueFile::parse(args).map_err(|e| here.context(e))?);
                    declarations.files.push(here);
                }
                "TRACK" => {
                    let expected = sheet.tracks.len() + 1;
                    here.track = Some(expected);
                    let (number, kind) = pair(args).map_err(|e| here.context(e))?;
                    if sheet.files.is_empty()
                        || expected > 99
                        || number.parse::<usize>() != Ok(expected)
                        || kind.contains(char::is_whitespace)
                    {
                        return Err(here.invalid("expected consecutive CUE tracks within FILE"));
                    }
                    declarations.tracks.push(here);
                    pending = Some(Pending {
                        number: expected as u8,
                        kind: kind.to_ascii_uppercase(),
                        ..Pending::default()
                    });
                }
                _ => {
                    let track = pending
                        .as_mut()
                        .ok_or_else(|| here.invalid("missing CUE track"))?;
                    here.track = Some(usize::from(track.number));
                    track.directive(&op, args).map_err(|e| here.context(e))?;
                }
            }
        }
        if let Some(track) = pending {
            track.finish(&mut sheet, &declarations)?;
        }
        sheet.check_file(&declarations, name_trackless_file)?;
        if sheet.tracks.is_empty() {
            return Err(invalid("empty CUE"));
        }
        Ok((sheet, declarations))
    }

    fn check_file(&self, declarations: &Declarations, name_trackless_file: bool) -> io::Result<()> {
        if let Some(here) = declarations.files.last()
            && self
                .tracks
                .last()
                .is_none_or(|t| t.file + 1 != self.files.len())
        {
            // Preserve the parser's missing-track hint for simple names. Mount
            // errors never include names, even when parsing fails before I/O.
            let name = &self.files[here.file - 1].name;
            if name_trackless_file
                && name.len() <= 128
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._- ".contains(&b))
            {
                return Err(here.invalid(&format!("FILE {name} has no tracks")));
            }
            return Err(here.invalid("FILE has no tracks"));
        }
        Ok(())
    }
}

/// Mounted CUE: one retained handle per FILE. `sectors` and `offsets` correspond
/// to `sheet.tracks` and describe INDEX 01, excluding all gaps.
#[derive(Debug)]
pub struct Cue {
    pub sheet: CueSheet,
    pub files: Vec<File>,
    pub sectors: Vec<u32>,
    pub offsets: Vec<u64>,
}

impl Cue {
    /// Mount sibling BINs. A CUE cannot address directories or links here.
    pub fn open(mut descriptor: RelativeFile) -> io::Result<Self> {
        let text = descriptor.text(1 << 20)?;
        Self::mount_with(&text, |name| {
            if name.contains('/') {
                return Err(invalid("expected sibling CUE file"));
            }
            Ok(descriptor.relative(name)?.file)
        })
    }

    /// Mount with caller-controlled filename policy (e.g. legacy DOS basenames).
    /// The resolver must confine untrusted filenames to the authorized directory.
    /// Only its error kind is retained; its message may contain private paths.
    pub fn mount(
        text: &str,
        mut resolve: impl FnMut(&str) -> io::Result<File>,
    ) -> io::Result<Self> {
        Self::mount_with(text, |name| resolve(name).map_err(|err| err.kind().into()))
    }

    // Only the built-in resolver's path-free diagnostics may pass through.
    fn mount_with(
        text: &str,
        mut resolve: impl FnMut(&str) -> io::Result<File>,
    ) -> io::Result<Self> {
        let (sheet, declarations) = CueSheet::parse_with_lines(text, false)?;
        let mut files = Vec::new();
        let mut sectors = Vec::new();
        let mut offsets = Vec::new();
        for (id, spec) in sheet.files.iter().enumerate() {
            let here = declarations.files[id];
            let mut file = resolve(&spec.name).map_err(|err| {
                io::Error::new(
                    err.kind(),
                    format!("{here}: cannot open referenced file: {err}"),
                )
            })?;
            let length = file.metadata().map_err(|e| here.context(e))?.len();
            let (mut offset, end) = match spec.format.as_str() {
                "BINARY" | "MOTOROLA" => (0, length),
                "WAVE" => wave(&mut file, length)
                    .map_err(|err| io::Error::new(err.kind(), format!("{here}: WAVE: {err}")))?,
                _ => return Err(here.invalid("unsupported CUE file format")),
            };
            let mut tracks = sheet.tracks.iter().filter(|t| t.file == id).peekable();
            let mut first = true;
            while let Some(track) = tracks.next() {
                let here = declarations.tracks[usize::from(track.number) - 1];
                let width = track
                    .sector_bytes()
                    .ok_or_else(|| here.invalid("unsupported CUE sector type"))?
                    as u64;
                if spec.format == "WAVE" && track.kind != "AUDIO" {
                    return Err(here.invalid("non-audio WAVE track"));
                }
                if first {
                    first = false;
                    offset += u64::from(track.first()) * width;
                }
                offset += u64::from(track.pregap.stored_frames()) * width;
                offsets.push(offset);
                let bytes = end
                    .checked_sub(offset)
                    .ok_or_else(|| here.invalid("CUE track outside file"))?;
                let count = match tracks.peek() {
                    Some(next) => u64::from(next.first() - track.index_one),
                    None if bytes.is_multiple_of(width) || spec.format == "WAVE" => bytes / width,
                    None => return Err(here.invalid("partial CUE sector")),
                };
                if count == 0
                    || count > 1_000_000
                    || count > bytes / width
                    || track
                        .indexes
                        .last()
                        .is_some_and(|&(_, at)| u64::from(at - track.index_one) >= count)
                {
                    return Err(here.invalid("invalid CUE track extent"));
                }
                sectors.push(count as u32);
                offset += count * width;
            }
            files.push(file);
        }
        Ok(Self {
            sheet,
            files,
            sectors,
            offsets,
        })
    }

    /// Read a stored sector relative to INDEX 01 of a zero-based track. Negative
    /// positions are allowed only within that track's stored INDEX 00.
    pub fn read_sector(&mut self, track: usize, relative: i32, out: &mut [u8]) -> io::Result<()> {
        let entry = self
            .sheet
            .tracks
            .get(track)
            .ok_or_else(|| invalid("CUE track outside sheet"))?;
        if Some(out.len()) != entry.sector_bytes()
            || relative < -(entry.pregap.stored_frames() as i32)
            || relative >= self.sectors[track] as i32
        {
            return Err(invalid("invalid CUE sector request"));
        }
        let pos = self.offsets[track]
            .checked_add_signed(i64::from(relative) * out.len() as i64)
            .ok_or_else(|| invalid("invalid CUE offset"))?;
        let file = &mut self.files[entry.file];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(out)
    }
}

// Locate the RIFF payload without reading skipped chunks. Audio format policy
// (including PCM conversion) is deliberately outside the image reader.
fn wave(file: &mut File, length: u64) -> io::Result<(u64, u64)> {
    file.rewind()?;
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return Err(invalid("invalid WAVE header"));
    }
    let mut at = 12;
    for _ in 0..1000 {
        file.seek(SeekFrom::Start(at))?;
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let size = u64::from(u32::from_le_bytes(chunk[4..].try_into().unwrap()));
        at += 8;
        if at + size > length {
            return Err(invalid("truncated WAVE chunk"));
        }
        if &chunk[..4] == b"data" {
            return Ok((at, at + size));
        }
        at += size.next_multiple_of(2);
    }
    Err(invalid("too many WAVE chunks"))
}
