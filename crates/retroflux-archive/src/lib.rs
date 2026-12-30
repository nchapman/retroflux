//! Bounded archive selection and decoding for trusted local content.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use zip::{CompressionMethod, ZipArchive};

pub use memory::read as read_checked;

// Bound the index of an archive, which is held in memory. Content itself is
// limited by the memory or disk space it needs.
const MAX_ENTRIES: u64 = 65_536;
const MAX_DIRECTORY_BYTES: u64 = 16 * 1024 * 1024;

fn extension(path: &Path) -> &str {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
}

/// Where a ZIP's directory is, from its footer.
struct Directory {
    start: u64,
    size: u64,
    entries: u64,
}

fn invalid_zip() -> io::Error {
    io::Error::other("invalid or unsupported ZIP directory")
}

impl Directory {
    // zip 9.9 allocates metadata before returning ZipArchive and can retry earlier
    // end records. Require its last candidate to be a conventional single-disk
    // footer, with a real first header and a directory ending exactly there.
    // With these invariants zip won't search for another directory on parse errors.
    fn find(reader: &mut (impl Read + Seek), length: u64) -> io::Result<Self> {
        const FOOTER: usize = 22;
        let mut tail = vec![0; length.min((FOOTER + u16::MAX as usize) as u64) as usize];
        let base = length - tail.len() as u64;
        reader.seek(SeekFrom::Start(base))?;
        reader.read_exact(&mut tail)?;
        let index = tail
            .windows(4)
            .rposition(|w| w == b"PK\x05\x06")
            .ok_or_else(invalid_zip)?;
        let end = &tail[index..];
        if end.len() < FOOTER || end.len() != FOOTER + usize::from(le16(end, 20)) {
            return Err(invalid_zip());
        }
        let footer = base + index as u64;
        // The same conditions under which zip looks for ZIP64 records.
        let extended =
            le16(end, 10) == u16::MAX || le32(end, 12) == u32::MAX || le32(end, 16) == u32::MAX;
        let (directory, directory_end) = match extended {
            true => Self::find_zip64(reader, footer)?,
            false => None,
        }
        .unwrap_or((
            Self {
                start: le32(end, 16).into(),
                size: le32(end, 12).into(),
                entries: le16(end, 10).into(),
            },
            footer,
        ));
        if directory_end == footer && (end[4..8] != [0; 4] || le16(end, 8) != le16(end, 10)) {
            return Err(invalid_zip());
        }
        if directory.entries > MAX_ENTRIES {
            return Err(io::Error::other("too many ZIP entries"));
        }
        if directory.size > MAX_DIRECTORY_BYTES {
            return Err(io::Error::other("ZIP directory too large"));
        }
        if directory.start.checked_add(directory.size) != Some(directory_end) {
            return Err(invalid_zip());
        }
        Ok(directory)
    }

    /// The ZIP64 directory and the position of its record, if there is a locator.
    fn find_zip64(reader: &mut (impl Read + Seek), footer: u64) -> io::Result<Option<(Self, u64)>> {
        const LOCATOR: u64 = 20;
        const RECORD: u64 = 56;
        let Some(position) = footer.checked_sub(LOCATOR) else {
            return Ok(None);
        };
        let mut locator = [0; LOCATOR as usize];
        reader.seek(SeekFrom::Start(position))?;
        reader.read_exact(&mut locator)?;
        if &locator[..4] != b"PK\x06\x07" {
            return Ok(None);
        }
        let start = le64(&locator, 8);
        // Require the plain record, right before its locator.
        if le32(&locator, 4) != 0
            || le32(&locator, 16) != 1
            || start.checked_add(RECORD) != Some(position)
        {
            return Err(invalid_zip());
        }
        let mut record = [0; RECORD as usize];
        reader.seek(SeekFrom::Start(start))?;
        reader.read_exact(&mut record)?;
        if &record[..4] != b"PK\x06\x06"
            || le64(&record, 4) != RECORD - 12
            || record[16..24] != [0; 8]
            || le64(&record, 24) != le64(&record, 32)
        {
            return Err(invalid_zip());
        }
        let directory = Self {
            start: le64(&record, 48),
            size: le64(&record, 40),
            entries: le64(&record, 32),
        };
        Ok(Some((directory, start)))
    }

    /// Count physical headers and return names used more than once, including
    /// Info-ZIP Unicode names, which zip prefers if they are valid. Reject both undercounts and out-of-bounds fields.
    fn check(&self, reader: &mut BufReader<File>) -> io::Result<HashSet<Vec<u8>>> {
        reader.seek(SeekFrom::Start(self.start))?;
        let mut names = HashSet::new();
        let mut repeated = HashSet::new();
        let mut remaining = self.size;
        for _ in 0..self.entries {
            let mut header = [0; 46];
            remaining = remaining
                .checked_sub(header.len() as u64)
                .ok_or_else(invalid_zip)?;
            reader.read_exact(&mut header)?;
            if &header[..4] != b"PK\x01\x02" || le16(&header, 34) != 0 {
                return Err(invalid_zip());
            }
            let mut name = vec![0; le16(&header, 28).into()];
            let mut extra = vec![0; le16(&header, 30).into()];
            let comment = le16(&header, 32);
            remaining = remaining
                .checked_sub((name.len() + extra.len() + usize::from(comment)) as u64)
                .ok_or_else(invalid_zip)?;
            reader.read_exact(&mut name)?;
            reader.read_exact(&mut extra)?;
            reader.seek_relative(comment.into())?;
            let mut entry_names = HashSet::from([name]);
            entry_names.extend(unicode_names(&extra).map(<[u8]>::to_vec));
            for name in entry_names {
                if let Some(name) = names.replace(name) {
                    repeated.insert(name);
                }
            }
        }
        if remaining != 0 {
            return Err(invalid_zip());
        }
        Ok(repeated)
    }
}

/// Info-ZIP Unicode Path fields: a version byte and name CRC, then the name.
fn unicode_names(mut extra: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let (header, rest) = extra.split_at_checked(4)?;
        let (field, rest) = rest.split_at_checked(le16(header, 2).into())?;
        extra = rest;
        Some((le16(header, 0), field))
    })
    .filter(|(id, _)| *id == 0x7075)
    .filter_map(|(_, field)| field.get(5..))
}

type Zip = ZipArchive<BufReader<File>>;

/// Open a ZIP, also returning the names that it uses more than once.
fn open_archive(file: File) -> io::Result<(Zip, HashSet<Vec<u8>>)> {
    let length = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let directory = Directory::find(&mut reader, length)?;
    let mut repeated = directory.check(&mut reader)?;
    let archive = ZipArchive::new(reader)?;
    // zip keeps one entry for each name. If it kept them all, none really repeat.
    if archive.len() as u64 == directory.entries {
        repeated.clear();
    }
    Ok((archive, repeated))
}

fn le16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn le32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn le64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

mod memory;
mod seven_zip;
mod zstandard;

/// Archive formats the frontend can decode for cartridge cores.
pub fn is_archive_extension(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("zip")
        || ext.eq_ignore_ascii_case("7z")
        || zstandard::is_extension(ext)
}

/// Which member to use when several match.
#[derive(Clone, Copy)]
enum Pick {
    /// RetroArch 4e439082, tasks/task_content.c: content_archive_choose_name
    /// calls dir_list_compare_paths(..., false) in libretro-common/lists/dir_list.c.
    /// Compare the full path including extension, folding ASCII case. Keep the
    /// earlier archive entry on ties.
    First,
    /// Refuse to choose, for callers that didn't say what they want.
    Only,
}

impl Pick {
    fn new(extensions: &[String]) -> Self {
        if extensions.is_empty() {
            Self::Only
        } else {
            Self::First
        }
    }

    fn consider(
        self,
        selected: &mut Option<(usize, String)>,
        index: usize,
        name: &str,
    ) -> io::Result<()> {
        if let Some((_, best)) = selected {
            if matches!(self, Self::Only) {
                return Err(io::Error::other("multiple matching archive members"));
            }
            if name.to_ascii_lowercase() >= best.to_ascii_lowercase() {
                return Ok(());
            }
        }
        *selected = Some((index, name.to_owned()));
        Ok(())
    }
}

/// Stream the first matching member in playback order, even if several match.
/// Before decoding, `check` returns how many bytes the consumer will retain in
/// memory. The consumer must check the declared size and read through EOF, e.g.
/// with [`read_checked`] or [`copy_checked`].
pub fn with_first_member<T>(
    path: &Path,
    matches: impl Fn(&Path) -> bool,
    check: impl FnOnce(&str, u64) -> io::Result<u64>,
    consume: impl FnMut(&str, u64, &mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    with_member(path, Pick::First, matches, check, consume)
}

fn with_member<T>(
    path: &Path,
    pick: Pick,
    matches: impl Fn(&Path) -> bool,
    // Returns how much of the member will be kept in memory.
    check: impl FnOnce(&str, u64) -> io::Result<u64>,
    consume: impl FnMut(&str, u64, &mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    let source = File::open(path)?;
    let check = |name: &str, size| {
        if size == 0 {
            return Err(io::Error::other("the archived game is empty"));
        }
        check(name, size)
    };
    if extension(path).eq_ignore_ascii_case("7z") {
        return seven_zip::decode(source, pick, matches, check, consume);
    }
    if zstandard::is_extension(extension(path)) {
        return zstandard::decode(source, path, matches, check, consume);
    }
    with_zip_member(source, pick, matches, check, consume)
}

fn with_zip_member<T>(
    source: File,
    pick: Pick,
    matches: impl Fn(&Path) -> bool,
    check: impl FnOnce(&str, u64) -> io::Result<u64>,
    consume: impl FnOnce(&str, u64, &mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    let (mut archive, repeated) = open_archive(source)?;
    let index = select_member(&archive, pick, matches)?;
    let file = archive.by_index_data(index)?;
    if repeated.contains(file.name_raw()) {
        return Err(io::Error::other("the game's name is repeated in the ZIP"));
    }
    let name = file.name()?.into_owned();
    let size = file.size();
    let kept = check(&name, size)?;
    let method = file.compression();
    let mut header = Vec::new();
    archive
        .by_index_raw(index)?
        .take(9)
        .read_to_end(&mut header)?;
    let window = window_size(method, &header, size);
    memory::left(memory::available(), kept.saturating_add(window))?;
    consume(&name, size, &mut archive.by_index(index)?)
}

/// The memory that a ZIP member's decoder needs for its window, from the start
/// of the compressed data. The ZIP library doesn't limit it. Other methods use
/// little, and the decoder reports damaged headers.
fn window_size(method: CompressionMethod, header: &[u8], size: u64) -> u64 {
    let window = match (method, header) {
        // Version, properties size, properties, dictionary (APPNOTE 5.8.8).
        (CompressionMethod::LZMA, [_, _, _, _, _, dictionary @ ..]) if dictionary.len() == 4 => {
            le32(dictionary, 0).into()
        }
        // Magic, descriptor, window (RFC 8878, 3.1.1.1). A single segment has no
        // window field, because its window is the content.
        (CompressionMethod::ZSTD, [_, _, _, _, descriptor, window, ..])
            if descriptor & 0x20 == 0 =>
        {
            let base = 1u64 << (10 + (window >> 3));
            base + base / 8 * u64::from(window & 7)
        }
        (CompressionMethod::ZSTD, _) => size,
        _ => 0,
    };
    // Neither decoder fills more than the content.
    window.min(size)
}

/// Read the ZIP, 7z or `.zst` member that playback would choose, with the same
/// limits. An empty extension list requires exactly one regular file.
pub fn read_archive_member(path: &Path, extensions: &[String]) -> io::Result<(String, Vec<u8>)> {
    read_archive_member_checked(path, extensions, |_, _| Ok(()))
}

/// Check the selected name and declared size before decoding any file data.
pub fn read_archive_member_checked(
    path: &Path,
    extensions: &[String],
    check: impl FnOnce(&str, u64) -> io::Result<()>,
) -> io::Result<(String, Vec<u8>)> {
    with_member(
        path,
        Pick::new(extensions),
        matching(extensions),
        |name, size| check(name, size).map(|()| size),
        read_member,
    )
}

/// Read one unambiguous, case-sensitive member by its complete archive name.
/// Unlike playback, an explicit workload must never fall back to another file.
/// Reject oversized declarations before decoding; require the actual length to
/// match the declaration and read through EOF for checksum validation.
pub fn read_archive_member_exact(
    path: &Path,
    name: &str,
    max_bytes: u64,
) -> io::Result<(String, Vec<u8>)> {
    if !is_safe(name) {
        return Err(io::Error::other("unsafe archive member name"));
    }
    with_member(
        path,
        Pick::Only,
        // Path equality would normalize repeated separators and `.` components.
        |member| member.to_str() == Some(name),
        |_, size| {
            if size > max_bytes {
                return Err(io::Error::other(format!(
                    "archive member is {size} bytes, exceeding the {max_bytes} byte limit"
                )));
            }
            Ok(size)
        },
        read_member,
    )
}

fn matching(extensions: &[String]) -> impl Fn(&Path) -> bool {
    move |path| {
        extensions.is_empty()
            || path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)))
    }
}

fn read_member(name: &str, size: u64, reader: &mut dyn Read) -> io::Result<(String, Vec<u8>)> {
    Ok((name.to_owned(), memory::read(reader, size)?))
}

/// Read the content member that playback would choose, using the loader's ZIP limits and
/// safety checks, without loading a core or extracting anything to disk.
/// An empty extension list requires exactly one regular file in the archive.
pub fn read_zip_member(path: &Path, extensions: &[String]) -> io::Result<(String, Vec<u8>)> {
    read_zip_member_checked(path, extensions, |_, _| Ok(()))
}

/// As in [`read_zip_member`], with a host check on the selected name and
/// declared size before decompressing. The generic ZIP limits still apply.
pub fn read_zip_member_checked(
    path: &Path,
    extensions: &[String],
    check: impl FnOnce(&str, u64) -> io::Result<()>,
) -> io::Result<(String, Vec<u8>)> {
    with_zip_member(
        File::open(path)?,
        Pick::new(extensions),
        matching(extensions),
        |name, size| check(name, size).map(|()| size),
        read_member,
    )
}

fn select_member<R: Read + Seek>(
    archive: &ZipArchive<R>,
    pick: Pick,
    matches: impl Fn(&Path) -> bool,
) -> io::Result<usize> {
    let mut selected = None;
    let mut skipped = false;
    for index in 0..archive.len() {
        let entry = archive.by_index_data(index)?;
        let Ok(name) = entry.name() else {
            continue;
        };
        if !entry.is_file() && !entry.is_symlink()
            || is_mac_metadata(&name)
            || !matches(Path::new(&*name))
        {
            continue;
        }
        if entry.is_symlink() || !is_safe(&name) {
            skipped = true;
            continue;
        }
        pick.consider(&mut selected, index, &name)?;
    }
    selected
        .map(|(index, _)| index)
        .ok_or_else(|| no_member(skipped))
}

/// macOS stores metadata for `Game.nes` in `__MACOSX/._Game.nes`, which sorts
/// first. Skip it like RetroArch 5ebd916 (`zip_entry_is_appledouble`).
fn is_mac_metadata(name: &str) -> bool {
    let first = name.split(['/', '\\']).next();
    first == Some("__MACOSX") || name.rsplit(['/', '\\']).next().unwrap().starts_with("._")
}

/// Whether a member has a relative path that stays inside its archive. Only its
/// filename is ever used on disk, but the full path is given to cores.
/// Some Windows tools separate directories with backslashes. Like RetroArch,
/// treat those as part of the filename on other systems.
fn is_safe(name: &str) -> bool {
    !name.starts_with(['/', '\\'])
        && !name.contains('\0')
        // Windows gives colons a meaning in paths.
        && !(cfg!(windows) && name.contains(':'))
        && !name.split(['/', '\\']).any(|part| part == "..")
        && !matches!(name.rsplit(['/', '\\']).next(), Some("" | "."))
}

fn no_member(skipped: bool) -> io::Error {
    io::Error::other(if skipped {
        "unsafe path or link for the only matching archive members"
    } else {
        "no matching archive member"
    })
}

fn size_mismatch() -> io::Error {
    io::Error::other("content size differs from declared size")
}

/// Copy through EOF and reject a stream shorter or longer than `size`.
pub fn copy_checked(reader: impl Read, size: u64, mut output: impl Write) -> io::Result<()> {
    // Read through EOF for CRC validation, but don't trust a declared length.
    if io::copy(&mut reader.take(size.saturating_add(1)), &mut output)? != size {
        return Err(size_mismatch());
    }
    output.flush()
}

#[cfg(test)]
mod tests;
