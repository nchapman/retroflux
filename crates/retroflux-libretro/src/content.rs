//! Trusted local files only. The frontend never extracts a directory tree.

use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};

use retroflux_libretro_sys::retro_game_info;
use zip::ZipArchive;

use crate::{CoreError, SystemInfo};

// Bound both the input archive and the one member we actually decode. Files
// handed directly to a full-path core need not fit in frontend memory.
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;

pub(super) struct Content {
    path: CString,
    data: Option<Vec<u8>>,
    _extraction: Option<TempDir>,
}

impl Content {
    pub(super) fn prepare(path: &Path, info: &SystemInfo) -> Result<Self, CoreError> {
        Self::load(path, info)
            .map_err(|error| CoreError::Content(format!("{}: {error}", path.display())))
    }

    fn load(path: &Path, info: &SystemInfo) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let metadata = path.metadata()?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(io::Error::other("expected a nonempty regular file"));
        }
        let extract = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
            && !info.block_extract
            && !supports(info, "zip");
        if extract {
            check_size(metadata.len())?;
            let mut archive = ZipArchive::new(BufReader::new(File::open(&path)?))?;
            let (index, member) = select_member(&archive, info)?;
            let file = archive.by_index(index)?;
            let size = file.size();
            if info.need_fullpath {
                // Never use an archive-supplied path for a filesystem write.
                let extension = member
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                if extension.is_empty() || !extension.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Err(io::Error::other("unsafe ZIP member extension"));
                }
                let dir = TempDir::new()?;
                let output = dir.0.join(format!("content.{extension}"));
                copy_checked(file, size, File::create_new(&output)?)?;
                return Self::new(&output, None, Some(dir));
            }
            // A descriptive, synthetic path preserves the member's extension.
            return Self::in_memory(&path.join(member), file, size);
        }
        if info.need_fullpath {
            Self::new(&path, None, None)
        } else {
            Self::in_memory(&path, File::open(&path)?, metadata.len())
        }
    }

    fn in_memory(path: &Path, reader: impl Read, size: u64) -> io::Result<Self> {
        let mut data = Vec::new();
        copy_checked(reader, size, &mut data)?;
        Self::new(path, Some(data), None)
    }

    fn new(path: &Path, data: Option<Vec<u8>>, extraction: Option<TempDir>) -> io::Result<Self> {
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("path is not UTF-8"))?;
        Ok(Self {
            path: CString::new(path)?,
            data,
            _extraction: extraction,
        })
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

fn select_member<R: Read + io::Seek>(
    archive: &ZipArchive<R>,
    info: &SystemInfo,
) -> io::Result<(usize, PathBuf)> {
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
        let matches = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| supports(info, ext));
        if !entry.is_file() || !matches {
            continue;
        }
        if selected.is_some() {
            return Err(io::Error::other("multiple matching ZIP members"));
        }
        selected = Some((index, path));
    }
    selected.ok_or_else(|| io::Error::other("no matching ZIP member"))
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
        let Err(CoreError::Content(message)) = Content::prepare(path, &core()) else {
            panic!("expected content error for {path:?}");
        };
        assert!(message.contains(expected), "{message}");
    }

    #[test]
    fn ordinary_content_owns_stable_path_and_optional_data() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("sample.rom");
        fs::write(&path, b"sample").unwrap();
        let content = Content::prepare(&path, &core()).unwrap();
        let raw = content.game_info();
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
        let content = Content::prepare(&path, &info).unwrap();
        assert_eq!(content.path, moved.path);
        assert!(content.game_info().data.is_null());
        assert_eq!(content.game_info().size, 0);
    }

    #[test]
    fn block_extract_or_native_zip_bypasses_archive_parsing_in_both_modes() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("opaque.ZIP");
        fs::write(&path, b"opaque").unwrap();
        assert!(Content::prepare(&path, &core()).is_err());
        for mut info in [
            SystemInfo {
                block_extract: true,
                ..core()
            },
            SystemInfo {
                extensions: vec!["Zip".into()],
                ..core()
            },
        ] {
            let memory = Content::prepare(&path, &info).unwrap();
            assert_eq!(memory.data.unwrap(), b"opaque");
            info.need_fullpath = true;
            let direct = Content::prepare(&path, &info).unwrap();
            assert_eq!(direct.path.to_str().unwrap(), path.to_str().unwrap());
            assert!(direct.game_info().data.is_null());
        }
    }

    #[test]
    fn selects_one_nested_member_and_keeps_extraction_until_drop() {
        let dir = TempDir::new().unwrap();
        let path = archive(&dir, &["note.txt", "nested/game.RoM"]);
        let memory = Content::prepare(&path, &core()).unwrap();
        assert_eq!(memory.data.unwrap(), b"nested/game.RoM");
        assert!(Path::new(memory.path.to_str().unwrap()).ends_with("nested/game.RoM"));

        let info = SystemInfo {
            need_fullpath: true,
            ..core()
        };
        let direct = Content::prepare(&path, &info).unwrap();
        let output = PathBuf::from(direct.path.to_str().unwrap());
        assert!(direct.game_info().data.is_null());
        assert_eq!(fs::read(&output).unwrap(), b"nested/game.RoM");
        assert_eq!(output.extension().unwrap(), "RoM");
        drop(direct);
        assert!(!output.parent().unwrap().exists());
        assert!(path.exists());
    }

    #[test]
    fn rejects_missing_ambiguous_and_unsafe_members() {
        let dir = TempDir::new().unwrap();
        fails(&archive(&dir, &["note.txt"]), "no matching");
        fails(&archive(&dir, &["a.rom", "b.bin"]), "multiple matching");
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
        fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();
        fails(&path, "too many");
    }

    #[test]
    fn rejects_missing_non_file_empty_and_oversized_inputs() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("sample.rom");
        assert!(Content::prepare(&path, &core()).is_err());
        fails(&dir.0, "regular file");
        let file = File::create(&path).unwrap();
        fails(&path, "nonempty");
        file.set_len(MAX_BYTES + 1).unwrap();
        fails(&path, "bytes");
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
