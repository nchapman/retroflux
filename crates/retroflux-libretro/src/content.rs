//! Trusted local files only. The frontend never extracts a directory tree.

use std::collections::{BTreeMap, HashSet};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};

use retroflux_libretro_sys::{retro_game_info, retro_game_info_ext};
use zip::{CompressionMethod, ZipArchive};

use crate::{CoreError, SystemInfo};

/// Content bytes, from memory or a file.
pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

// Bound the index of an archive, which is held in memory. Content itself is
// limited by the memory or disk space it needs.
const MAX_ENTRIES: u64 = 65_536;
const MAX_DIRECTORY_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Handling {
    need_fullpath: bool,
    persistent_data: bool,
}

#[derive(Default)]
pub(super) struct ContentOverrides(BTreeMap<String, Handling>);

impl ContentOverrides {
    pub(super) fn register(
        &mut self,
        extensions: &str,
        need_fullpath: bool,
        persistent_data: bool,
    ) {
        for ext in extensions.split('|').filter(|ext| !ext.is_empty()) {
            self.0.entry(ext.to_ascii_lowercase()).or_insert(Handling {
                need_fullpath,
                persistent_data,
            });
        }
    }

    fn handling(&self, path: &Path, info: &SystemInfo) -> Handling {
        let ext = extension(path);
        if supports(info, ext)
            && let Some(&handling) = self.0.get(&ext.to_ascii_lowercase())
        {
            return handling;
        }
        Handling {
            need_fullpath: info.need_fullpath,
            persistent_data: false,
        }
    }
}

fn extension(path: &Path) -> &str {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
}

pub(super) struct Content {
    path: CString,
    data: Option<Vec<u8>>,
    dir: CString,
    name: CString,
    ext: CString,
    archive: Option<(CString, CString)>,
    persistent_data: bool,
    _extraction: Option<TempDir>,
}

impl Content {
    pub(super) fn prepare(
        path: &Path,
        info: &SystemInfo,
        overrides: &ContentOverrides,
    ) -> Result<Self, CoreError> {
        Self::load(path, info, overrides)
            .map_err(|error| CoreError::Content(format!("{}: {error}", path.display())))
    }

    fn load(path: &Path, info: &SystemInfo, overrides: &ContentOverrides) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let metadata = path.metadata()?;
        let handling = overrides.handling(&path, info);
        // Some engines use an empty .game marker to locate adjacent assets.
        // Keep ordinary ROMs and all in-memory content subject to size checks.
        let marker = handling.need_fullpath
            && extension(&path).eq_ignore_ascii_case("game")
            && supports(info, "game");
        if !metadata.is_file() || (metadata.len() == 0 && !marker) {
            return Err(io::Error::other("expected a nonempty regular file"));
        }
        let ext = extension(&path);
        // Like RetroArch, only block_extract asks for the archive itself. Cores
        // may list archive extensions merely so that frontends offer such files.
        if is_archive_extension(ext) && !info.block_extract {
            return with_member(
                &path,
                Pick::First,
                // Take any file for a core that lists no extensions, as RetroArch
                // does for memory cores. It fails to load others.
                |member| info.extensions.is_empty() || supports(info, extension(member)),
                |name, size| match overrides.handling(Path::new(name), info) {
                    handling if handling.need_fullpath => Ok(0),
                    _ => Ok(size),
                },
                |name, size, file| {
                    let member = Path::new(name);
                    let handling = overrides.handling(member, info);
                    if !handling.need_fullpath {
                        return Self::in_memory(
                            &path,
                            Some(name),
                            file,
                            size,
                            handling.persistent_data,
                        );
                    }
                    // Like RetroArch, keep the member's own filename: cores use it
                    // to identify games and name files. Drop its directories.
                    let file_name = member
                        .file_name()
                        .ok_or_else(|| io::Error::other("unsafe archive member name"))?;
                    let dir = TempDir::new()?;
                    let output = dir.0.join(file_name);
                    copy_checked(file, size, File::create_new(&output)?)?;
                    Self::full_path(&output, Some(dir))
                },
            );
        }
        if handling.need_fullpath {
            Self::full_path(&path, None)
        } else {
            Self::in_memory(
                &path,
                None,
                File::open(&path)?,
                metadata.len(),
                handling.persistent_data,
            )
        }
    }

    fn full_path(path: &Path, extraction: Option<TempDir>) -> io::Result<Self> {
        let mut content = Self::new(path, None)?;
        content._extraction = extraction;
        Ok(content)
    }

    fn in_memory(
        path: &Path,
        member: Option<&str>,
        reader: impl Read,
        size: u64,
        persistent_data: bool,
    ) -> io::Result<Self> {
        let data = memory::read(reader, size)?;
        let mut content = Self::new(path, member)?;
        content.data = Some(data);
        content.persistent_data = persistent_data;
        Ok(content)
    }

    fn new(path: &Path, member: Option<&str>) -> io::Result<Self> {
        fn text(path: &Path) -> io::Result<CString> {
            Ok(CString::new(
                path.to_str()
                    .ok_or_else(|| io::Error::other("path is not UTF-8"))?,
            )?)
        }
        // Like RetroArch, identify memory-backed members by the archive stem.
        // Both descriptors expose archive#member; never open that as a path.
        let full_path = text(path)?;
        let (legacy, archive) = match member {
            Some(name) => (
                CString::new(format!("{}#{name}", path.display()))?,
                Some((full_path, CString::new(name)?)),
            ),
            None => (full_path, None),
        };
        Ok(Self {
            path: legacy,
            dir: text(path.parent().expect("absolute file path"))?,
            name: text(Path::new(path.file_stem().expect("file name")))?,
            ext: CString::new(extension(member.map_or(path, Path::new)).to_ascii_lowercase())?,
            archive,
            data: None,
            persistent_data: false,
            _extraction: None,
        })
    }

    pub(super) fn matches(&self, info: &SystemInfo) -> bool {
        info.extensions.is_empty() || supports(info, self.ext.to_str().expect("UTF-8 extension"))
    }

    pub(super) fn extended(&self) -> retro_game_info_ext {
        let game = self.game_info();
        let (archive_path, archive_file) = match &self.archive {
            Some((archive, member)) => (archive.as_ptr(), member.as_ptr()),
            None => (ptr::null(), ptr::null()),
        };
        retro_game_info_ext {
            full_path: game.path,
            archive_path,
            archive_file,
            dir: self.dir.as_ptr(),
            name: self.name.as_ptr(),
            ext: self.ext.as_ptr(),
            meta: game.meta,
            data: game.data,
            size: game.size,
            file_in_archive: self.archive.is_some(),
            persistent_data: self.persistent_data,
        }
    }

    /// Read the actual selected bytes, not archive metadata or an extraction path.
    pub(super) fn reader(&self) -> io::Result<Box<dyn ReadSeek + '_>> {
        match &self.data {
            Some(bytes) => Ok(Box::new(io::Cursor::new(bytes.as_slice()))),
            None => Ok(Box::new(File::open(
                self.path.to_str().expect("UTF-8 content path"),
            )?)),
        }
    }

    /// The returned pointers borrow this owner, including across moves.
    pub(super) fn game_info(&self) -> retro_game_info {
        retro_game_info {
            path: self.path.as_ptr(),
            data: self
                .data
                .as_ref()
                .map_or(ptr::null(), |data| data.as_ptr().cast()),
            size: self.data.as_ref().map_or(0, Vec::len),
            meta: ptr::null(),
        }
    }
}

fn supports(info: &SystemInfo, extension: &str) -> bool {
    info.extensions
        .iter()
        .any(|ext| ext.eq_ignore_ascii_case(extension))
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
    /// The first by path, ignoring ASCII case, as in RetroArch's
    /// `content_archive_choose_name`. Archive order breaks ties.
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
    let file = archive.by_index(index)?;
    if repeated.contains(file.name_raw()) {
        return Err(io::Error::other("the game's name is repeated in the ZIP"));
    }
    let name = file.name()?.into_owned();
    let size = file.size();
    let kept = check(&name, size)?;
    let method = file.compression();
    drop(file);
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

fn copy_checked(reader: impl Read, size: u64, mut output: impl Write) -> io::Result<()> {
    // Read through EOF for CRC validation, but don't trust a declared length.
    if io::copy(&mut reader.take(size.saturating_add(1)), &mut output)? != size {
        return Err(size_mismatch());
    }
    output.flush()
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut builder = fs::DirBuilder::new();
        builder.recursive(false); // Creation must fail if the directory already exists.
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        let root = std::path::absolute(std::env::temp_dir())?;
        for _ in 0..32 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("retroflux-{}-{id}", std::process::id()));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other(
            "could not allocate a temporary content directory",
        ))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn prepare(path: &Path, info: &SystemInfo) -> Result<Content, CoreError> {
        Content::prepare(path, info, &ContentOverrides::default())
    }

    fn core() -> SystemInfo {
        SystemInfo {
            name: "fixture".into(),
            version: "1".into(),
            api_version: 1,
            extensions: vec!["rom".into(), "BIN".into()],
            need_fullpath: false,
            block_extract: false,
        }
    }

    fn archive(dir: &TempDir, names: &[&str]) -> PathBuf {
        let path = dir.0.join("fixture.ZiP");
        let mut writer = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for &name in names {
            writer.start_file(name, options).unwrap();
            writer.write_all(name.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        path
    }

    fn fails(path: &Path, expected: &str) {
        let Err(CoreError::Content(message)) = prepare(path, &core()) else {
            panic!("expected content error for {path:?}");
        };
        assert!(message.contains(expected), "{message}");
    }

    #[test]
    fn ordinary_content_owns_stable_path_and_optional_data() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("sample.rom");
        fs::write(&path, b"sample").unwrap();
        let content = prepare(&path, &core()).unwrap();
        let raw = content.game_info();
        assert!(!content.extended().persistent_data);
        let moved = Box::new(content);
        assert_eq!(raw.path, moved.path.as_ptr());
        assert_eq!(moved.path.to_str().unwrap(), path.to_str().unwrap());
        let data = moved.data.as_ref().unwrap();
        assert_eq!(data, b"sample");
        assert_eq!(raw.data, data.as_ptr().cast());
        assert_eq!(raw.size, data.len());
        assert!(raw.meta.is_null());

        let info = SystemInfo {
            need_fullpath: true,
            ..core()
        };
        let content = prepare(&path, &info).unwrap();
        assert_eq!(content.path, moved.path);
        assert!(content.game_info().data.is_null());
        assert_eq!(content.game_info().size, 0);
        let ext = content.extended();
        assert_eq!(ext.full_path, content.game_info().path);
        assert!(ext.data.is_null() && !ext.file_in_archive);
    }

    fn seven_zip(dir: &TempDir, names: &[&str]) -> PathBuf {
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter, SourceReader};
        let path = dir.0.join("fixture.7Z");
        let mut writer = ArchiveWriter::new(File::create(&path).unwrap()).unwrap();
        writer
            .push_archive_entries(
                names
                    .iter()
                    .map(|name| ArchiveEntry::new_file(name))
                    .collect(),
                names
                    .iter()
                    .map(|name| SourceReader::new(name.as_bytes()))
                    .collect(),
            )
            .unwrap();
        writer.finish().unwrap();
        path
    }

    #[test]
    fn seven_zip_rejects_missing_unsafe_and_duplicate_members() {
        let dir = TempDir::new().unwrap();
        fails(&seven_zip(&dir, &["note.txt"]), "no matching");
        fails(&seven_zip(&dir, &["../a.bin"]), "unsafe");
        fails(&seven_zip(&dir, &["a.bin", "a.bin"]), "repeated");
    }

    #[test]
    fn seven_zip_checks_host_limits_before_decoding_and_detects_corruption() {
        let dir = TempDir::new().unwrap();
        let path = seven_zip(&dir, &["game.rom"]);
        let mut bytes = fs::read(&path).unwrap();
        // The first packed stream follows the fixed 32-byte signature header.
        bytes[32] ^= 0xff;
        fs::write(&path, bytes).unwrap();
        let err = read_archive_member_checked(&path, &[], |name, size| {
            assert_eq!((name, size), ("game.rom", 8));
            Err(io::Error::other("host limit"))
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "host limit");
        assert!(prepare(&path, &core()).is_err());
    }

    #[test]
    fn seven_zip_preserves_destination_errors() {
        let dir = TempDir::new().unwrap();
        let path = seven_zip(&dir, &["game.rom"]);
        let error = with_member(
            &path,
            Pick::First,
            |_| true,
            |_, _| Ok(0),
            |_, _, _| Err::<(), _>(io::Error::from(io::ErrorKind::PermissionDenied)),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    fn zstandard(dir: &TempDir, name: &str, data: &[u8]) -> PathBuf {
        let path = dir.0.join(name);
        let mut encoder = zstd::Encoder::new(File::create(&path).unwrap(), 3).unwrap();
        encoder.include_checksum(true).unwrap();
        encoder
            .set_pledged_src_size(Some(data.len() as u64))
            .unwrap();
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap();
        path
    }

    #[test]
    fn zstandard_loads_the_original_file_in_memory_and_on_disk() {
        let dir = TempDir::new().unwrap();
        let path = zstandard(&dir, "Game (v1.1).RoM.ZST", b"cartridge");
        let memory = prepare(&path, &core()).unwrap();
        assert_eq!(memory.data.as_deref(), Some(b"cartridge".as_slice()));
        assert_eq!(
            memory.path.to_str().unwrap(),
            format!("{}#Game (v1.1).RoM", path.display())
        );
        assert_eq!(memory.name.as_c_str(), c"Game (v1.1).RoM");
        assert_eq!(memory.ext.as_c_str(), c"rom");
        assert!(memory.extended().file_in_archive);
        assert_eq!(
            read_archive_member(&path, &[]).unwrap(),
            ("Game (v1.1).RoM".into(), b"cartridge".to_vec())
        );

        let info = SystemInfo {
            need_fullpath: true,
            ..core()
        };
        let direct = prepare(&path, &info).unwrap();
        let output = PathBuf::from(direct.path.to_str().unwrap());
        assert_eq!(output.file_name().unwrap(), "Game (v1.1).RoM");
        assert_eq!(direct.name.as_c_str(), c"Game (v1.1)");
        assert_eq!(fs::read(&output).unwrap(), b"cartridge");
        drop(direct);
        assert!(!output.exists());
    }

    #[test]
    fn zstandard_requires_a_supported_original_extension() {
        let dir = TempDir::new().unwrap();
        for name in ["game.zst", "game.txt.zst"] {
            fails(&zstandard(&dir, name, b"game"), "original extension");
        }
    }

    #[test]
    fn zstandard_rejects_damaged_oversized_and_unsized_input() {
        let dir = TempDir::new().unwrap();
        let path = zstandard(&dir, "game.rom.zst", b"cartridge");
        let bytes = fs::read(&path).unwrap();

        // The frame ends with its content checksum.
        let mut damaged = bytes.clone();
        *damaged.last_mut().unwrap() ^= 1;
        let truncated = bytes[..bytes.len() - 1].to_vec();
        let concatenated = [bytes.as_slice(), &bytes].concat();
        for bad in [damaged, truncated, concatenated, b"cartridge".to_vec()] {
            fs::write(&path, bad).unwrap();
            assert!(prepare(&path, &core()).is_err());
        }

        let mut encoder = zstd::Encoder::new(Vec::new(), 3).unwrap();
        encoder.include_contentsize(false).unwrap();
        encoder.write_all(b"cartridge").unwrap();
        fs::write(&path, encoder.finish().unwrap()).unwrap();
        fails(&path, "decoded size");

        // Magic, single-segment descriptor with an 8-byte size, then the size.
        let mut oversized = vec![0x28, 0xb5, 0x2f, 0xfd, 0xe0];
        oversized.extend(u64::MAX.wrapping_sub(2).to_le_bytes());
        fs::write(&path, oversized).unwrap();
        fails(&path, "not enough memory");
    }

    #[test]
    fn zstandard_checks_host_limits_before_decoding() {
        let dir = TempDir::new().unwrap();
        let path = zstandard(&dir, "game.rom.zst", b"cartridge");
        let error = read_archive_member_checked(&path, &[], |name, size| {
            assert_eq!((name, size), ("game.rom", 9));
            Err(io::Error::other("host limit"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "host limit");
    }

    #[test]
    fn several_matches_load_the_first_by_path_ignoring_case() {
        let dir = TempDir::new().unwrap();
        for (names, first) in [
            (&["b.rom", "0.txt", "A.rom"][..], "A.rom"),
            // Directories count, as in RetroArch.
            (&["z/a.rom", "b.rom"], "b.rom"),
            // Archive order breaks ties.
            (&["Same.rom", "same.rom"], "Same.rom"),
        ] {
            for path in [archive(&dir, names), seven_zip(&dir, names)] {
                let content = prepare(&path, &core()).unwrap();
                assert_eq!(content.data.as_deref(), Some(first.as_bytes()));
                let (name, _) = read_archive_member(&path, &core().extensions).unwrap();
                assert_eq!(name, first);
                // Without extensions, the first file could be a readme.
                let error = read_archive_member(&path, &[]).unwrap_err();
                assert!(error.to_string().contains("multiple"), "{error}");
            }
        }
    }

    // Larger than the 256 MiB that earlier versions allowed.
    const LARGE: u64 = 257 * 1024 * 1024;

    #[test]
    fn extracts_large_members_to_disk() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("Disc.rom.zst");
        let mut encoder = zstd::Encoder::new(File::create(&path).unwrap(), 1).unwrap();
        encoder.set_pledged_src_size(Some(LARGE)).unwrap();
        io::copy(&mut io::repeat(0).take(LARGE), &mut encoder).unwrap();
        encoder.finish().unwrap();
        let info = SystemInfo {
            need_fullpath: true,
            ..core()
        };
        let content = prepare(&path, &info).unwrap();
        let output = Path::new(content.path.to_str().unwrap());
        assert_eq!(output.metadata().unwrap().len(), LARGE);
    }

    #[test]
    fn a_small_game_loads_from_a_large_solid_7z_block() {
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod, SourceReader};
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("fixture.7z");
        let mut writer = ArchiveWriter::new(File::create(&path).unwrap()).unwrap();
        writer.set_content_methods(vec![EncoderMethod::COPY.into()]);
        let sources: [Box<dyn Read>; 2] = [
            Box::new(io::repeat(0).take(LARGE)),
            Box::new(b"game".as_slice()),
        ];
        writer
            .push_archive_entries(
                ["other.txt", "game.rom"].map(ArchiveEntry::new_file).into(),
                sources.map(SourceReader::new).into(),
            )
            .unwrap();
        writer.finish().unwrap();
        let content = prepare(&path, &core()).unwrap();
        assert_eq!(content.data.as_deref(), Some(b"game".as_slice()));
    }

    #[test]
    #[cfg(unix)]
    fn windows_separators_and_colons_are_ordinary_names() {
        let dir = TempDir::new().unwrap();
        let disk = SystemInfo {
            need_fullpath: true,
            ..core()
        };
        for name in ["disc\\a.rom", "Game: Two.rom"] {
            for path in [archive(&dir, &[name]), seven_zip(&dir, &[name])] {
                let content = prepare(&path, &core()).unwrap();
                assert_eq!(content.data.as_deref(), Some(name.as_bytes()));
                let content = prepare(&path, &disk).unwrap();
                let output = Path::new(content.path.to_str().unwrap());
                assert_eq!(output.file_name().unwrap(), name);
                assert_eq!(fs::read(output).unwrap(), name.as_bytes());
            }
        }
    }

    #[test]
    fn cores_without_extensions_get_the_first_member() {
        let dir = TempDir::new().unwrap();
        let info = SystemInfo {
            extensions: Vec::new(),
            ..core()
        };
        let disk = SystemInfo {
            need_fullpath: true,
            ..info.clone()
        };
        for path in [
            archive(&dir, &["b.bin", "a"]),
            seven_zip(&dir, &["b.bin", "a"]),
        ] {
            let content = prepare(&path, &info).unwrap();
            assert_eq!(content.data.as_deref(), Some(b"a".as_slice()));
            let content = prepare(&path, &disk).unwrap();
            assert_eq!(fs::read(content.path.to_str().unwrap()).unwrap(), b"a");
        }
    }

    #[test]
    fn zip_members_may_use_the_methods_that_retroarch_reads() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("fixture.zip");
        let data = [7; 4096];
        let write = |method, game: &[u8]| {
            let options = SimpleFileOptions::default();
            let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
            writer
                .start_file("game.rom", options.compression_method(method))
                .unwrap();
            writer.write_all(game).unwrap();
            writer
                .start_file(
                    "note.txt",
                    options.compression_method(CompressionMethod::Stored),
                )
                .unwrap();
            writer.write_all(&data).unwrap();
            writer.finish().unwrap().into_inner()
        };
        let window = |method, bytes: &[u8]| {
            let mut zip = ZipArchive::new(io::Cursor::new(bytes)).unwrap();
            let mut header = Vec::new();
            let member = zip.by_index_raw(0).unwrap();
            member.take(9).read_to_end(&mut header).unwrap();
            window_size(method, &header, u64::MAX)
        };
        let loads = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            let content = prepare(&path, &core()).unwrap();
            assert_eq!(content.data.as_deref(), Some(data.as_slice()));
        };
        for method in [CompressionMethod::BZIP2, CompressionMethod::ZSTD] {
            loads(&write(method, &data));
        }

        // The ZIP library can't write the others. Deflate64's uncompressed blocks
        // are simple: a final-block flag, the length and its complement, then the
        // data. The LZMA stream is from Python's zipfile.
        let mut deflate64 = vec![1];
        deflate64.extend(4096u16.to_le_bytes());
        deflate64.extend((!4096u16).to_le_bytes());
        deflate64.extend(data);
        let lzma = [
            0x09, 0x04, 0x05, 0x00, 0x5d, 0x00, 0x00, 0x80, 0x00, 0x00, 0x03, 0xef, 0xfb, 0xbf,
            0xfe, 0xa3, 0xb1, 0x5e, 0xe5, 0xf8, 0x3f, 0xb2, 0xaa, 0x26, 0x55, 0xf8, 0x68, 0x70,
            0x41, 0x70, 0x15, 0x0e, 0xe4, 0x09, 0x30, 0xff, 0xff, 0xb5, 0x2c, 0x00, 0x00,
        ];
        for (method, stream) in [(9u16, deflate64.as_slice()), (14, &lzma)] {
            let mut bytes = write(CompressionMethod::Stored, stream);
            let game = directory_start(&bytes);
            let note = game + 46 + "game.rom".len() + usize::from(le16(&bytes, game + 30));
            bytes[game + 10..game + 12].copy_from_slice(&method.to_le_bytes());
            bytes.copy_within(note + 16..note + 20, game + 16); // CRC
            bytes.copy_within(note + 24..note + 28, game + 24); // size
            loads(&bytes);
            if method == 14 {
                assert_eq!(window(CompressionMethod::LZMA, &bytes), 8 << 20);
            }
        }
        let bytes = write(CompressionMethod::ZSTD, &data);
        assert!((1024..=128 << 20).contains(&window(CompressionMethod::ZSTD, &bytes)));
    }

    #[test]
    fn zip_windows_come_from_the_compressed_data() {
        let lzma = [9, 4, 5, 0, 0x5d, 0, 0, 0, 0xe0];
        // Exponent 13 and mantissa 4: 8 MiB and four eighths more.
        let zstd = [0x28, 0xb5, 0x2f, 0xfd, 0, 13 << 3 | 4, 0, 0, 0];
        let segment = [0x28, 0xb5, 0x2f, 0xfd, 0x20, 0, 0, 0, 0];
        for (method, header, size, window) in [
            (CompressionMethod::LZMA, lzma, u64::MAX, 0xe000_0000),
            (CompressionMethod::LZMA, lzma, 700, 700),
            (CompressionMethod::ZSTD, zstd, u64::MAX, 12 << 20),
            (CompressionMethod::ZSTD, segment, 700, 700),
            (CompressionMethod::DEFLATE, lzma, u64::MAX, 0),
        ] {
            assert_eq!(window_size(method, &header, size), window, "{method:?}");
        }
        assert_eq!(window_size(CompressionMethod::LZMA, &[], 700), 0);
    }

    #[test]
    fn seven_zip_members_may_use_ppmd_and_bzip2() {
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod};
        let dir = TempDir::new().unwrap();
        for method in [EncoderMethod::PPMD, EncoderMethod::BZIP2] {
            let path = dir.0.join("fixture.7z");
            let mut writer = ArchiveWriter::new(File::create(&path).unwrap()).unwrap();
            writer.set_content_methods(vec![method.into()]);
            writer
                .push_archive_entry(
                    ArchiveEntry::new_file("game.rom"),
                    Some([7; 4096].as_slice()),
                )
                .unwrap();
            writer.finish().unwrap();
            let content = prepare(&path, &core()).unwrap();
            assert_eq!(content.data.unwrap(), [7; 4096]);
        }
    }

    #[test]
    fn mac_metadata_in_a_zip_is_not_the_game() {
        let dir = TempDir::new().unwrap();
        for metadata in [
            "__MACOSX/._game.rom",
            "__MACOSX/a.rom",
            "._game.rom",
            "a/._b.rom",
        ] {
            let content = prepare(&archive(&dir, &[metadata, "game.rom"]), &core()).unwrap();
            assert_eq!(content.data.as_deref(), Some(b"game.rom".as_slice()));
            fails(&archive(&dir, &[metadata]), "no matching");
        }
        let similar = archive(&dir, &["__MACOSX2/.game.rom"]);
        assert!(prepare(&similar, &core()).is_ok());
    }

    #[test]
    fn bad_entries_beside_the_game_are_skipped() {
        let dir = TempDir::new().unwrap();
        for bad in ["../a.rom", "/a.rom", "\\a.rom", "a\\..\\b.rom"] {
            for path in [
                archive(&dir, &[bad, "game.rom"]),
                seven_zip(&dir, &[bad, "game.rom"]),
            ] {
                let content = prepare(&path, &core()).unwrap();
                assert_eq!(content.data.as_deref(), Some(b"game.rom".as_slice()));
            }
        }
        let path = seven_zip(&dir, &["a.txt", "a.txt", "game.rom"]);
        assert!(prepare(&path, &core()).is_ok());

        let path = dir.0.join("fixture.zip");
        let options = SimpleFileOptions::default();
        let mut writer = ZipWriter::new(File::create(&path).unwrap());
        writer.add_symlink("a.rom", "game.rom", options).unwrap();
        writer.start_file("game.rom", options).unwrap();
        writer.write_all(b"game").unwrap();
        writer.finish().unwrap();
        let content = prepare(&path, &core()).unwrap();
        assert_eq!(content.data.as_deref(), Some(b"game".as_slice()));
    }

    // Move the counts and offsets of a ZIP32 footer into ZIP64 records.
    fn zip64(mut bytes: Vec<u8>) -> Vec<u8> {
        let mut footer = bytes.split_off(bytes.len() - 22);
        let end = bytes.len() as u64;
        let entries = u64::from(le16(&footer, 8));
        bytes.extend(b"PK\x06\x06");
        bytes.extend(44u64.to_le_bytes());
        bytes.extend([45, 0, 45, 0]);
        bytes.extend([0; 8]);
        for value in [
            entries,
            entries,
            le32(&footer, 12).into(),
            le32(&footer, 16).into(),
        ] {
            bytes.extend(u64::to_le_bytes(value));
        }
        bytes.extend(b"PK\x06\x07\0\0\0\0");
        bytes.extend(end.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        footer[8..20].fill(0xff);
        bytes.extend(footer);
        bytes
    }

    #[test]
    fn zip64_directories_load_and_are_checked() {
        let dir = TempDir::new().unwrap();
        let path = archive(&dir, &["game.rom", "note.txt"]);
        let bytes = zip64(fs::read(&path).unwrap());
        fs::write(&path, &bytes).unwrap();
        let content = prepare(&path, &core()).unwrap();
        assert_eq!(content.data.as_deref(), Some(b"game.rom".as_slice()));

        let record = bytes.len() - 22 - 20 - 56;
        for offset in [
            record + 4,       // record size
            record + 16,      // disk
            record + 24,      // entries on this disk
            record + 40,      // directory size
            record + 48,      // directory offset
            record + 56 + 8,  // record offset
            record + 56 + 16, // disks
        ] {
            let mut malformed = bytes.clone();
            malformed[offset] += 1;
            fs::write(&path, malformed).unwrap();
            fails(&path, "ZIP directory");
        }
    }

    #[test]
    fn only_block_extract_prevents_extraction() {
        let dir = TempDir::new().unwrap();
        for (format, path, bytes) in [
            ("zip", archive(&dir, &["game.rom"]), b"game.rom".as_slice()),
            ("7z", seven_zip(&dir, &["game.rom"]), b"game.rom"),
            (
                "zst",
                zstandard(&dir, "game.rom.zst", b"cartridge"),
                b"cartridge",
            ),
        ] {
            let listed = |extensions: &[&str], block_extract| SystemInfo {
                extensions: extensions.iter().map(|&ext| ext.into()).collect(),
                block_extract,
                ..core()
            };
            // Listing the archive's extension is not a request for the archive.
            let content = prepare(&path, &listed(&["rom", format], false)).unwrap();
            assert_eq!(content.data.as_deref(), Some(bytes), "{format}");
            assert!(
                prepare(&path, &listed(&[format], false)).is_err(),
                "{format}"
            );
            let content = prepare(&path, &listed(&["rom", format], true)).unwrap();
            assert_eq!(content.data, Some(fs::read(&path).unwrap()), "{format}");
        }
    }

    #[test]
    fn invalid_seven_zip_loads_only_with_block_extract() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("game.7Z");
        fs::write(&path, b"opaque").unwrap();
        for need_fullpath in [false, true] {
            let mut info = SystemInfo {
                need_fullpath,
                ..core()
            };
            assert!(
                matches!(prepare(&path, &info), Err(CoreError::Content(e)) if e.contains("extract .7z"))
            );
            info.extensions.push("7z".into());
            assert!(prepare(&path, &info).is_err());
            info.block_extract = true;
            let content = prepare(&path, &info).unwrap();
            assert_eq!(
                content.data.as_deref(),
                (!need_fullpath).then_some(b"opaque".as_slice())
            );
        }
    }

    #[test]
    fn block_extract_bypasses_archive_parsing_in_both_modes() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("opaque.ZIP");
        fs::write(&path, b"opaque").unwrap();
        assert!(prepare(&path, &core()).is_err());
        let mut info = SystemInfo {
            block_extract: true,
            ..core()
        };
        let memory = prepare(&path, &info).unwrap();
        assert_eq!(memory.data.unwrap(), b"opaque");
        info.need_fullpath = true;
        let direct = prepare(&path, &info).unwrap();
        assert_eq!(direct.path.to_str().unwrap(), path.to_str().unwrap());
        assert!(direct.game_info().data.is_null());
    }

    #[test]
    fn selects_one_nested_member_and_keeps_extraction_until_drop() {
        let dir = TempDir::new().unwrap();
        for path in [
            archive(&dir, &["note.txt", "nested/game.RoM"]),
            seven_zip(&dir, &["note.txt", "nested/game.RoM"]),
        ] {
            check_nested_member(&path);
        }
    }

    fn check_nested_member(path: &Path) {
        let memory = prepare(path, &core()).unwrap();
        assert_eq!(memory.data.unwrap(), b"nested/game.RoM");
        assert_eq!(
            read_archive_member(path, &core().extensions).unwrap(),
            ("nested/game.RoM".into(), b"nested/game.RoM".to_vec())
        );
        assert_eq!(
            memory.path.to_str().unwrap(),
            format!("{}#nested/game.RoM", path.display())
        );

        let info = SystemInfo {
            need_fullpath: true,
            ..core()
        };
        let direct = prepare(path, &info).unwrap();
        let output = PathBuf::from(direct.path.to_str().unwrap());
        assert!(direct.game_info().data.is_null());
        assert_eq!(fs::read(&output).unwrap(), b"nested/game.RoM");
        assert_eq!(output.file_name().unwrap(), "game.RoM");
        // Equal names from two archives must not collide.
        let other = prepare(path, &info).unwrap();
        assert_ne!(other.path, direct.path);
        drop(direct);
        assert!(!output.parent().unwrap().exists());
        assert!(path.exists());
    }

    #[test]
    fn overrides_follow_the_selected_member_not_the_container() {
        let dir = TempDir::new().unwrap();
        let path = archive(&dir, &["other.txt", "nested/game.RoM"]);
        let mut info = SystemInfo {
            need_fullpath: true,
            ..core()
        };
        let mut overrides = ContentOverrides::default();
        overrides.register("zip|txt", true, false);
        overrides.register("ROM", false, true);
        let memory = Content::prepare(&path, &info, &overrides).unwrap();
        let ext = memory.extended();
        let moved = Box::new(memory);
        let (archive, member) = moved.archive.as_ref().unwrap();
        assert!(ext.file_in_archive && ext.persistent_data);
        assert_eq!(ext.full_path, moved.game_info().path);
        assert_eq!(ext.archive_path, archive.as_ptr());
        assert_eq!(archive.to_str().unwrap(), path.to_str().unwrap());
        assert_eq!(ext.archive_file, member.as_ptr());
        assert_eq!(member.as_c_str(), c"nested/game.RoM");
        assert_eq!(moved.dir.to_str().unwrap(), dir.0.to_str().unwrap());
        assert_eq!(moved.name.as_c_str(), c"fixture");
        assert_eq!(moved.ext.as_c_str(), c"rom");
        assert_eq!(ext.data, moved.game_info().data);
        assert_eq!(ext.size, b"nested/game.RoM".len());

        info.need_fullpath = false;
        let mut overrides = ContentOverrides::default();
        overrides.register("rom", true, true);
        let disk = Content::prepare(&path, &info, &overrides).unwrap();
        let ext = disk.extended();
        assert_eq!(ext.full_path, disk.game_info().path);
        assert!(ext.data.is_null() && !ext.persistent_data && !ext.file_in_archive);
        assert!(ext.archive_path.is_null() && ext.archive_file.is_null());
        assert_eq!(disk.name.as_c_str(), c"game");
        assert_eq!(disk.ext.as_c_str(), c"rom");
        let output = Path::new(disk.dir.to_str().unwrap()).join("game.RoM");
        assert_eq!(fs::read(output).unwrap(), b"nested/game.RoM");
    }

    #[test]
    fn rejects_missing_and_unsafe_members() {
        let dir = TempDir::new().unwrap();
        fails(&archive(&dir, &["note.txt"]), "no matching");
        for bad in ["../a.rom", "a/../b.rom", "/absolute.rom", "..\\a.rom"] {
            fails(&archive(&dir, &["note.txt", bad]), "unsafe");
        }
        // The writer refuses repeated names, so rename an entry afterwards.
        let path = archive(&dir, &["a.rom", "b.rom", "c.rom"]);
        let bytes = fs::read(&path).unwrap();
        let rename = |from: &[u8], to: &[u8]| {
            let mut bytes = bytes.clone();
            let start = directory_start(&bytes);
            let at = bytes[start..]
                .windows(from.len())
                .position(|name| name == from)
                .unwrap();
            bytes[start + at..][..to.len()].copy_from_slice(to);
            fs::write(&path, bytes).unwrap();
        };
        rename(b"b.rom", b"a.rom");
        fails(&path, "repeated");
        rename(b"c.rom", b"b.rom");
        assert!(prepare(&path, &core()).is_ok());
    }

    #[test]
    fn repeated_zip_names_include_unicode_paths() {
        let dir = TempDir::new().unwrap();
        // The field is written as a placeholder ID, which the writer allows.
        let load = |entries: [(&str, &str); 2]| {
            let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
            for (index, (raw, unicode)) in entries.iter().enumerate() {
                let mut options = zip::write::FullFileOptions::default();
                let mut field = vec![1, 0, 0, 0, 0];
                field.extend(unicode.as_bytes());
                options.add_extra_field(0x7777, field, true).unwrap();
                writer.start_file(format!("{index}.rom"), options).unwrap();
                writer.write_all(raw.as_bytes()).unwrap();
            }
            let mut bytes = writer.finish().unwrap().into_inner();
            let mut at = directory_start(&bytes);
            for (raw, _) in entries {
                bytes[at + 46..at + 51].copy_from_slice(raw.as_bytes());
                let extra = usize::from(le16(&bytes, at + 30));
                let field = at + 51;
                assert_eq!(le16(&bytes, field), 0x7777);
                bytes[field..field + 2].copy_from_slice(&0x7075u16.to_le_bytes());
                // The field needs the CRC of the plain name, which is the content.
                bytes.copy_within(at + 16..at + 20, field + 5);
                at = field + extra;
            }
            let path = dir.0.join("unicode.zip");
            fs::write(&path, bytes).unwrap();
            prepare(&path, &core())
        };
        // Tools replace characters that the plain name can't hold.
        assert!(load([("_.rom", "é.rom"), ("_.rom", "ü.rom")]).is_ok());
        assert!(load([("a.rom", "a.rom"), ("b.rom", "b.rom")]).is_ok());
        let error = load([("a.rom", "game.rom"), ("b.rom", "game.rom")])
            .err()
            .unwrap();
        assert!(error.to_string().contains("repeated"), "{error}");
    }

    #[test]
    fn rejects_symlinks_and_excessive_entry_counts() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("fixture.zip");
        let options = SimpleFileOptions::default();
        let mut writer = ZipWriter::new(File::create(&path).unwrap());
        writer
            .add_symlink("game.rom", "other.rom", options)
            .unwrap();
        writer.finish().unwrap();
        fails(&path, "unsafe");

        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        for index in 0..=MAX_ENTRIES {
            writer.add_directory(index.to_string(), options).unwrap();
        }
        let mut bytes = writer.finish().unwrap().into_inner();
        fs::write(&path, &bytes).unwrap();
        fails(&path, "too many");

        // The count must fail before even the first directory entry is parsed.
        let start = directory_start(&bytes);
        bytes[start] = 0;
        fs::write(&path, bytes).unwrap();
        fails(&path, "too many");
    }

    // Fixtures without archive comments end in the 22-byte ZIP32 footer.
    fn directory_start(bytes: &[u8]) -> usize {
        let footer = &bytes[bytes.len() - 22..];
        u32::from_le_bytes(footer[16..20].try_into().unwrap()) as usize
    }

    #[test]
    fn accepts_entry_limit_long_comment_and_zip64_member() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("fixture.zip");
        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        for index in 1..MAX_ENTRIES {
            writer.add_directory(index.to_string(), options).unwrap();
        }
        writer.set_comment("x".repeat(u16::MAX as usize)).unwrap();
        writer
            .start_file("game.rom", options.large_file(true))
            .unwrap();
        writer.write_all(b"game").unwrap();
        fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();
        assert_eq!(prepare(&path, &core()).unwrap().data.unwrap(), b"game");
    }

    #[test]
    fn rejects_undercounted_directory() {
        let dir = TempDir::new().unwrap();
        let path = archive(&dir, &["game.rom", "notes.txt"]);
        let mut bytes = fs::read(&path).unwrap();
        let end = bytes.len() - 22;
        // Both counts agree but omit the last directory entry.
        bytes[end + 8..end + 12].copy_from_slice(&[1, 0, 1, 0]);
        fs::write(&path, bytes).unwrap();
        fails(&path, "ZIP directory");
    }

    #[test]
    fn rejects_inconsistent_or_truncated_zip_metadata() {
        let dir = TempDir::new().unwrap();
        let path = archive(&dir, &["game.rom"]);
        let bytes = fs::read(&path).unwrap();
        let end = bytes.len() - 22;
        let start = directory_start(&bytes);
        for offset in [
            end + 4,    // nonzero disk
            end + 8,    // mismatched entry counts
            end + 16,   // shifted directory
            end + 20,   // missing archive comment
            start + 28, // name extends past directory
        ] {
            let mut malformed = bytes.clone();
            malformed[offset] += 1;
            fs::write(&path, malformed).unwrap();
            fails(&path, "ZIP directory");
        }
        fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        fails(&path, "ZIP directory");
    }

    #[test]
    fn does_not_fall_back_to_earlier_footer() {
        let dir = TempDir::new().unwrap();
        let path = archive(&dir, &["game.rom"]);
        let mut bytes = fs::read(&path).unwrap();
        let mut footer = bytes[bytes.len() - 22..].to_vec();
        // A second, abutting directory with a missing first header. zip would
        // skip this footer and open the earlier archive instead.
        footer[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        let size = u32::from_le_bytes(footer[12..16].try_into().unwrap());
        bytes.resize(bytes.len() + size as usize, 0);
        bytes.extend_from_slice(&footer);
        fs::write(&path, bytes).unwrap();
        fails(&path, "ZIP directory");
    }

    #[test]
    fn rejects_oversized_directory_and_empty_member_before_decoding() {
        let dir = TempDir::new().unwrap();
        let path = archive(&dir, &["game.rom"]);
        let mut bytes = fs::read(&path).unwrap();
        let start = directory_start(&bytes);
        bytes[start + 24..start + 28].copy_from_slice(&[0; 4]);
        fs::write(&path, &bytes).unwrap();
        fails(&path, "empty");

        let mut footer = bytes.split_off(bytes.len() - 22);
        let size = MAX_DIRECTORY_BYTES + 1;
        footer[12..16].copy_from_slice(&(size as u32).to_le_bytes());
        bytes.resize(start + size as usize, 0);
        bytes.extend_from_slice(&footer);
        fs::write(&path, bytes).unwrap();
        fails(&path, "ZIP directory too large");
    }

    #[test]
    fn rejects_bad_member_crc_in_memory_and_on_disk() {
        let dir = TempDir::new().unwrap();
        let path = archive(&dir, &["game.rom"]);
        let mut bytes = fs::read(&path).unwrap();
        let start = directory_start(&bytes);
        bytes[start + 16] ^= 1;
        fs::write(&path, bytes).unwrap();
        for need_fullpath in [false, true] {
            let info = SystemInfo {
                need_fullpath,
                ..core()
            };
            let Err(CoreError::Content(message)) = prepare(&path, &info) else {
                panic!("expected CRC failure");
            };
            assert!(message.contains("checksum"), "{message}");
        }
    }

    #[test]
    fn a_declared_full_path_game_marker_can_be_empty() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("launcher.game");
        File::create(&path).unwrap();
        let mut info = SystemInfo {
            need_fullpath: true,
            ..core()
        };
        assert!(prepare(&path, &info).is_err());
        info.extensions = vec!["game".into()];
        let content = prepare(&path, &info).unwrap();
        assert_eq!(content.path.to_str().unwrap(), path.to_str().unwrap());
        assert!(content.game_info().data.is_null());
        info.need_fullpath = false;
        assert!(prepare(&path, &info).is_err());

        let mut overrides = ContentOverrides::default();
        overrides.register("GAME", true, false);
        assert!(Content::prepare(&path, &info, &overrides).is_ok());
        info.extensions.clear();
        assert!(Content::prepare(&path, &info, &overrides).is_err());
    }

    #[test]
    fn rejects_missing_non_file_and_empty_inputs() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("sample.rom");
        assert!(prepare(&path, &core()).is_err());
        fails(&dir.0, "regular file");
        File::create(&path).unwrap();
        fails(&path, "nonempty");
    }

    #[test]
    fn bounds_actual_reads_even_when_declared_size_is_wrong() {
        assert!(copy_checked(io::empty(), 1, io::sink()).is_err());
        let mut bytes = Vec::new();
        assert!(copy_checked(io::repeat(42), 4, &mut bytes).is_err());
        assert_eq!(bytes, [42; 5]);
    }
}
