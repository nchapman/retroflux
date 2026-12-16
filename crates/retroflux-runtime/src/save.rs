//! Save RAM policy for file-backed frontends. No I/O during stepping.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use retroflux_core::{Host, SaveRam};
use tempfile::NamedTempFile;

/// Exclusive access to one raw save. Hold the sibling lock across load, play
/// and atomic replacement: locking the replaced file would lose the lock.
pub struct SaveFile {
    path: PathBuf,
    _lock: File,
    original: Option<Vec<u8>>,
    size: usize,
}

/// Owned snapshot, independent of the core. Drop it on teardown failure.
pub struct PendingSave {
    file: SaveFile,
    bytes: Vec<u8>,
}

impl SaveFile {
    /// The directory must already exist. Identify the selected content by
    /// bytes, not paths, so moves, renames and ZIP extraction preserve saves.
    pub fn open(directory: &Path, core: &str, content: impl Read, size: usize) -> io::Result<Self> {
        if !(1..=16 * 1024 * 1024).contains(&size) {
            return Err(io::Error::other("expected 1 byte to 16 MiB of save RAM"));
        }
        let mut key = blake3::Hasher::new();
        key.update(&(core.len() as u64).to_le_bytes());
        key.update(core.as_bytes());
        key.update_reader(content)?;
        let path = directory
            .canonicalize()?
            .join(format!("{}.srm", key.finalize().to_hex()));
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("srm.lock"))?;
        lock.try_lock()
            .map_err(|err| io::Error::other(format!("cannot lock {}: {err}", path.display())))?;
        let original = read_existing(&path, size)?;
        Ok(Self {
            path,
            _lock: lock,
            original,
            size,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Leave the core's own initialization intact when there is no save.
    pub fn restore<S: SaveRam>(
        &self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<(), S::Error> {
        if let Some(bytes) = &self.original {
            session.restore_save_ram(host, bytes)?;
        }
        Ok(())
    }

    /// Copy before unloading; a changed region size must fail the transfer.
    pub fn capture<S: SaveRam>(
        self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<PendingSave, S::Error> {
        let mut bytes = vec![0; self.size];
        session.read_save_ram(host, &mut bytes)?;
        Ok(PendingSave { file: self, bytes })
    }
}

impl PendingSave {
    /// Publish only after successful teardown. Never truncate an existing save.
    pub fn commit(self) -> io::Result<()> {
        let path = &self.file.path;
        self.replace()
            .map_err(|err| io::Error::new(err.kind(), format!("saving {}: {err}", path.display())))
    }

    fn replace(&self) -> io::Result<()> {
        let file = &self.file;
        if file.original.as_ref() == Some(&self.bytes) {
            return Ok(());
        }
        let directory = file.path.parent().expect("save path has a directory");
        let mut temp = NamedTempFile::new_in(directory)?;
        temp.write_all(&self.bytes)?;
        temp.as_file().sync_all()?;
        // The lock serializes Retroflux writers. Also catch external changes
        // made while playing, including deletion or a newly imported save.
        if read_existing(&file.path, file.size)? != file.original {
            return Err(io::Error::other(
                "save changed during play; refusing to overwrite",
            ));
        }
        temp.persist(&file.path).map_err(|e| e.error)?;
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    }
}

fn read_existing(path: &Path, size: usize) -> io::Result<Option<Vec<u8>>> {
    let meta = match path.symlink_metadata() {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    if !meta.is_file() || meta.len() != size as u64 {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("expected a regular {size}-byte save at {}", path.display()),
        ));
    }
    let mut file = File::open(path)?;
    let mut bytes = vec![0; size];
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err(io::Error::other("save grew while reading"));
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests;
