//! Trusted local files only. The frontend never extracts a directory tree.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};

use retroflux_libretro_sys::{retro_game_info, retro_game_info_ext};
use zip::ZipArchive;

use crate::{CoreError, SystemInfo};

// Bound both the input archive and the one member we actually decode. Files
// handed directly to a full-path core need not fit in frontend memory.
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_DIRECTORY_BYTES: u32 = 8 * 1024 * 1024;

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
                |member| supports(info, extension(member)),
                |_, _| Ok(()),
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
                    let extension = extension(member);
                    if extension.is_empty() || !extension.bytes().all(|b| b.is_ascii_alphanumeric())
                    {
                        return Err(io::Error::other("unsafe archive member extension"));
                    }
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
        let mut data = Vec::new();
        copy_checked(reader, size, &mut data)?;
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
    pub(super) fn reader(&self) -> io::Result<Box<dyn Read + '_>> {
        match &self.data {
            Some(bytes) => Ok(Box::new(bytes.as_slice())),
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

// zip 9.9 allocates metadata before returning ZipArchive and can retry earlier
// end records. Require its last candidate to be a conventional single-disk
// ZIP32 footer, with a real first header and a directory ending exactly there.
// With these invariants zip won't search for another directory on parse errors.
fn open_archive(file: File) -> io::Result<ZipArchive<BufReader<File>>> {
    const FOOTER: usize = 22;
    let invalid = || io::Error::other("invalid or unsupported ZIP directory");
    let length = file.metadata()?.len();
    check_size(length)?;
    let mut reader = BufReader::new(file);
    let mut tail = vec![0; (length as usize).min(FOOTER + u16::MAX as usize)];
    let base = length - tail.len() as u64;
    reader.seek(SeekFrom::Start(base))?;
    reader.read_exact(&mut tail)?;
    let index = tail
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or_else(invalid)?;
    let end = &tail[index..];
    if end.len() < FOOTER
        || end.len() != FOOTER + usize::from(le16(end, 20))
        || end[4..8] != [0; 4]
        || le16(end, 8) != le16(end, 10)
    {
        return Err(invalid());
    }
    let count = usize::from(le16(end, 10));
    if count > MAX_ENTRIES {
        return Err(io::Error::other("too many ZIP entries"));
    }
    let size = le32(end, 12);
    let start = le32(end, 16);
    if size > MAX_DIRECTORY_BYTES {
        return Err(io::Error::other("ZIP directory too large"));
    }
    if u64::from(start) + u64::from(size) != base + index as u64 {
        return Err(invalid());
    }

    // Count physical headers (including duplicates) without allocating names,
    // extras or comments. Reject both undercounts and out-of-bounds fields.
    reader.seek(SeekFrom::Start(u64::from(start)))?;
    let mut remaining = size;
    for _ in 0..count {
        let mut header = [0; 46];
        remaining = remaining
            .checked_sub(header.len() as u32)
            .ok_or_else(invalid)?;
        reader.read_exact(&mut header)?;
        if &header[..4] != b"PK\x01\x02" || le16(&header, 34) != 0 {
            return Err(invalid());
        }
        let variable = u32::from(le16(&header, 28))
            + u32::from(le16(&header, 30))
            + u32::from(le16(&header, 32));
        remaining = remaining.checked_sub(variable).ok_or_else(invalid)?;
        reader.seek_relative(i64::from(variable))?;
    }
    if remaining != 0 {
        return Err(invalid());
    }
    Ok(ZipArchive::new(reader)?)
}

fn le16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn le32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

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
    check: impl FnOnce(&str, u64) -> io::Result<()>,
    consume: impl FnMut(&str, u64, &mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    let source = File::open(path)?;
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
    check: impl FnOnce(&str, u64) -> io::Result<()>,
    consume: impl FnOnce(&str, u64, &mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    let mut archive = open_archive(source)?;
    let index = select_member(&archive, pick, matches)?;
    let mut file = archive.by_index(index)?;
    let name = file.name()?.into_owned();
    check(&name, file.size())?;
    consume(&name, file.size(), &mut file)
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
        check,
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
    let mut data = Vec::new();
    copy_checked(reader, size, &mut data)?;
    Ok((name.to_owned(), data))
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
        check,
        read_member,
    )
}

fn select_member<R: Read + Seek>(
    archive: &ZipArchive<R>,
    pick: Pick,
    matches: impl Fn(&Path) -> bool,
) -> io::Result<usize> {
    if archive.len() > MAX_ENTRIES || archive.has_duplicate_names() {
        return Err(io::Error::other("too many or duplicate ZIP entries"));
    }
    let mut selected = None;
    for index in 0..archive.len() {
        let entry = archive.by_index_data(index)?;
        let name = entry.name()?;
        if entry.is_symlink()
            || name.starts_with('/')
            || name.contains(['\\', ':'])
            || name.split('/').any(|part| part == "..")
        {
            return Err(io::Error::other("unsafe ZIP entry"));
        }
        let path = entry
            .enclosed_name()
            .ok_or_else(|| io::Error::other("unsafe ZIP path"))?;
        if !entry.is_file() || !matches(&path) {
            continue;
        }
        pick.consider(&mut selected, index, &name)?;
    }
    selected
        .map(|(index, _)| index)
        .ok_or_else(|| io::Error::other("no matching ZIP member"))
}

fn check_size(size: u64) -> io::Result<()> {
    if !(1..=MAX_BYTES).contains(&size) {
        return Err(io::Error::other(format!(
            "expected 1..={MAX_BYTES} bytes, got {size}"
        )));
    }
    Ok(())
}

fn copy_checked(reader: impl Read, size: u64, mut output: impl Write) -> io::Result<()> {
    check_size(size)?;
    // Read through EOF for CRC validation, but don't trust a declared length.
    if io::copy(&mut reader.take(size + 1), &mut output)? != size {
        return Err(io::Error::other("content size differs from declared size"));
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
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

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
        fails(&seven_zip(&dir, &["../note.txt", "a.bin"]), "unsafe");
        fails(&seven_zip(&dir, &["a.bin", "a.bin"]), "duplicate");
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
            |_, _| Ok(()),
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

        fs::write(&path, zstd::encode_all(b"cartridge".as_slice(), 3).unwrap()).unwrap();
        fails(&path, "decoded size");

        // Magic, single-segment descriptor with an 8-byte size, then the size.
        let mut oversized = vec![0x28, 0xb5, 0x2f, 0xfd, 0xe0];
        oversized.extend((MAX_BYTES + 1).to_le_bytes());
        fs::write(&path, oversized).unwrap();
        fails(&path, "expected 1..=");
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
        for bad in [
            "../a.txt",
            "a/../b.txt",
            "/absolute.txt",
            "..\\a.txt",
            "C:/a.txt",
        ] {
            fails(&archive(&dir, &["valid.rom", bad]), "unsafe ZIP");
        }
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
        fails(&path, "unsafe ZIP");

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
    fn rejects_oversized_directory_and_member_before_decoding() {
        let dir = TempDir::new().unwrap();
        let path = archive(&dir, &["game.rom"]);
        let mut bytes = fs::read(&path).unwrap();
        let start = directory_start(&bytes);
        bytes[start + 24..start + 28].copy_from_slice(&((MAX_BYTES + 1) as u32).to_le_bytes());
        fs::write(&path, &bytes).unwrap();
        fails(&path, "bytes");

        let mut footer = bytes.split_off(bytes.len() - 22);
        let size = MAX_DIRECTORY_BYTES + 1;
        footer[12..16].copy_from_slice(&size.to_le_bytes());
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
    fn rejects_missing_non_file_empty_and_oversized_inputs() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("sample.rom");
        assert!(prepare(&path, &core()).is_err());
        fails(&dir.0, "regular file");
        let file = File::create(&path).unwrap();
        fails(&path, "nonempty");
        file.set_len(MAX_BYTES + 1).unwrap();
        fails(&path, "bytes");
        let info = SystemInfo {
            need_fullpath: true,
            ..core()
        };
        let mut overrides = ContentOverrides::default();
        overrides.register("rom", false, true);
        assert!(Content::prepare(&path, &info, &overrides).is_err());
        let zip = dir.0.join("large.zip");
        fs::rename(path, &zip).unwrap();
        fails(&zip, "bytes");
    }

    #[test]
    fn bounds_actual_reads_even_when_declared_size_is_wrong() {
        assert!(check_size(MAX_BYTES).is_ok());
        assert!(copy_checked(io::empty(), MAX_BYTES + 1, io::sink()).is_err());
        assert!(copy_checked(io::empty(), 1, io::sink()).is_err());
        let mut bytes = Vec::new();
        assert!(copy_checked(io::repeat(42), 4, &mut bytes).is_err());
        assert_eq!(bytes, [42; 5]);
    }
}
