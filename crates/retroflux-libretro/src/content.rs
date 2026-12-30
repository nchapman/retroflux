//! Trusted local files only. The frontend never extracts a directory tree.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};

use retroflux_archive::{copy_checked, is_archive_extension, read_checked, with_first_member};
use retroflux_libretro_sys::{retro_game_info, retro_game_info_ext};

use crate::{CoreError, SystemInfo};

/// Content bytes, from memory or a file.
pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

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
            return with_first_member(
                &path,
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
        let data = read_checked(reader, size)?;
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
    use crate::{read_archive_member, read_archive_member_checked};
    use std::io::Write;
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
        let error = with_first_member(
            &path,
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
            // RetroArch 4e439082 compares extensions too, not just stems.
            (&["game.rom", "GAME.BIN"], "GAME.BIN"),
            // Archive order breaks ties.
            (&["Same.rom", "same.rom"], "Same.rom"),
            (&["same.rom", "Same.rom"], "same.rom"),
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

    // Fixtures without archive comments end in the 22-byte ZIP32 footer.
    fn directory_start(bytes: &[u8]) -> usize {
        let footer = &bytes[bytes.len() - 22..];
        u32::from_le_bytes(footer[16..20].try_into().unwrap()) as usize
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
}
