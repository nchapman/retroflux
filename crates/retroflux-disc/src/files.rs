//! File capabilities for local sets. A playlist cannot turn a track name into
//! an arbitrary filesystem read or regain authority over a parent directory.
use crate::invalid;
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

/// Lowercase ASCII alphanumeric extension, without a dot, for format dispatch.
/// Does not read, seek, or verify the file. A hint never authorizes sibling
/// access: use [`RelativeFile::from_file`] for that. Self-contained images need
/// not have a recoverable name or extension.
///
/// On Apple platforms, Linux and Android, returns `NotFound` for a missing
/// or unusable extension, or propagates the handle lookup error kind. Other
/// hosts return `Unsupported`.
pub fn extension_hint(file: &File) -> io::Result<String> {
    handle_path(file)
        .map_err(|err| io::Error::from(err.kind()))?
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no usable disc extension"))
}

/// An open image with its containing directory pinned for nested CUE lookups.
#[derive(Debug)]
pub struct RelativeFile {
    #[cfg(unix)]
    directory: File,
    pub file: File,
    /// File name only. Never use it as a working-directory-relative path.
    pub name: PathBuf,
}

impl RelativeFile {
    /// Recover and verify the location of an SDK-provided handle. Unsupported
    /// platforms may use the parsers with a host-provided file resolver instead.
    pub fn from_file(file: File) -> io::Result<Self> {
        let path = handle_path(&file)?;
        Self::verify(file, &path)
    }

    /// Read bounded UTF-8 text. The BOM, if present, is retained for hashing.
    pub fn text(&mut self, limit: u64) -> io::Result<String> {
        let size = self.file.metadata()?.len();
        if size > limit.min(1 << 20) {
            return Err(invalid("oversize disc descriptor"));
        }
        self.file.rewind()?;
        let mut text = String::new();
        self.file
            .by_ref()
            .take(size + 1)
            .read_to_string(&mut text)?;
        if text.len() as u64 != size || text.contains('\0') {
            return Err(invalid("invalid or changing disc descriptor"));
        }
        Ok(text)
    }
}

#[cfg(target_vendor = "apple")]
fn handle_path(file: &File) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Ok(std::ffi::OsString::from_vec(rustix::fs::getpath(file)?.into_bytes()).into())
}
#[cfg(any(target_os = "linux", target_os = "android"))]
fn handle_path(file: &File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(Path::new("/proc/self/fd").join(file.as_raw_fd().to_string()))
}
#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
fn handle_path(_: &File) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

fn check_name(name: &str) -> io::Result<()> {
    if name.len() > 2048
        || name.contains([':', '\\', '"'])
        || name.chars().any(char::is_control)
        || name.split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return Err(invalid("expected a local disc path without traversal"));
    }
    Ok(())
}

#[cfg(unix)]
mod local {
    use super::*;
    use rustix::fs::{self, AtFlags, Mode, OFlags};
    const DIR: OFlags = OFlags::RDONLY
        .union(OFlags::CLOEXEC)
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW);

    fn key(s: fs::Stat) -> io::Result<impl PartialEq> {
        if s.st_nlink != 1 || !fs::FileType::from_raw_mode(s.st_mode).is_file() {
            return Err(invalid("expected a regular file without links"));
        }
        Ok((s.st_dev, s.st_ino))
    }

    impl RelativeFile {
        /// Check that an absolute path actually names the supplied regular file.
        pub fn verify(file: File, path: &Path) -> io::Result<Self> {
            let parent = path
                .parent()
                .filter(|p| p.is_absolute())
                .ok_or_else(|| invalid("expected absolute descriptor path"))?;
            let directory = File::from(fs::open(parent, DIR, Mode::empty())?);
            let name = path
                .file_name()
                .ok_or_else(|| invalid("missing descriptor name"))?;
            let entry = fs::statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if key(entry)? != key(fs::fstat(&file)?)? {
                return Err(invalid("descriptor handle mismatch"));
            }
            Ok(Self {
                directory,
                file,
                name: name.into(),
            })
        }

        /// Resolve a local entry, rejecting special files, hard links, symlinks
        /// (including intermediate components), and traversal. No process cwd.
        pub fn relative(&self, path: &str) -> io::Result<Self> {
            check_name(path)?;
            let mut directory = self.directory.try_clone()?;
            let mut parts = path.split('/');
            let name = parts.next_back().unwrap();
            for dir in parts {
                directory = fs::openat(directory, dir, DIR, Mode::empty())?.into();
            }
            let before = key(fs::statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW)?)?;
            let flags = OFlags::RDONLY
                | OFlags::CLOEXEC
                | OFlags::NONBLOCK
                | OFlags::NOFOLLOW
                | OFlags::NOCTTY;
            let file = File::from(fs::openat(&directory, name, flags, Mode::empty())?);
            if before != key(fs::fstat(&file)?)? {
                return Err(invalid("disc file changed during open"));
            }
            Ok(Self {
                directory,
                file,
                name: name.into(),
            })
        }
    }
}

#[cfg(not(unix))]
impl RelativeFile {
    pub fn verify(_: File, _: &Path) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn relative(&self, _: &str) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Ordered, non-recursive M3U entries. The core chooses its own disc count and
/// supported extensions. A single leading slash denotes the playlist directory.
#[derive(Debug)]
pub struct Playlist {
    pub entries: Vec<String>,
}

impl Playlist {
    pub fn parse(text: &str, limit: usize) -> io::Result<Self> {
        if text.len() > 128 * 1024 || text.contains('\0') {
            return Err(invalid("invalid or oversize M3U"));
        }
        let mut entries = Vec::new();
        for (line, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let entry = raw.trim();
            if entry.is_empty() || entry.starts_with('#') {
                continue;
            }
            let name = entry.strip_prefix('/').unwrap_or(entry);
            if entries.len() >= limit.min(99)
                || check_name(name).is_err()
                || Path::new(name).extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("m3u") || ext.eq_ignore_ascii_case("m3u8")
                })
            {
                return Err(invalid(format!(
                    "invalid or excess M3U entry on line {}",
                    line + 1
                )));
            }
            entries.push(name.to_owned());
        }
        if entries.is_empty() {
            return Err(invalid("empty M3U"));
        }
        Ok(Self { entries })
    }

    /// Eagerly open all entries, in playlist order, or fail the entire set.
    pub fn open(mut list: RelativeFile, limit: usize) -> io::Result<Vec<RelativeFile>> {
        let parsed = Self::parse(&list.text(128 * 1024)?, limit)?;
        parsed
            .entries
            .iter()
            .enumerate()
            .map(|(i, path)| {
                list.relative(path)
                    .map_err(|err| io::Error::new(err.kind(), format!("M3U disc {}: {err}", i + 1)))
            })
            .collect()
    }
}
