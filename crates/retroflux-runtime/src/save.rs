//! Battery RAM and RTC policy for file-backed frontends. No I/O during stepping.

use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use retroflux_core::{Host, Rtc, SaveRam};

use crate::storage;

mod battery;
pub use battery::BatteryRam;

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

/// A failed core read forbids further session operations. A storage error
/// still permits independent regions and explicit exit states to be captured.
#[derive(Debug)]
pub enum AutosaveError<E> {
    Capture(E),
    Publish(io::Error),
}

impl SaveFile {
    /// The directory must already exist. Identify the selected content by
    /// bytes, not paths, so moves, renames and ZIP extraction preserve saves.
    pub fn open(directory: &Path, core: &str, content: impl Read, size: usize) -> io::Result<Self> {
        Self::open_region(directory, core, content, size, "srm")
    }

    /// Use the same identity as save RAM, but a separate file and lock.
    pub fn open_rtc(
        directory: &Path,
        core: &str,
        content: impl Read,
        size: usize,
    ) -> io::Result<Self> {
        Self::open_region(directory, core, content, size, "rtc")
    }

    fn open_region(
        directory: &Path,
        core: &str,
        content: impl Read,
        size: usize,
        extension: &str,
    ) -> io::Result<Self> {
        if !(1..=16 * 1024 * 1024).contains(&size) {
            return Err(io::Error::other(
                "expected 1 byte to 16 MiB of battery data",
            ));
        }
        let mut key = blake3::Hasher::new();
        key.update(&(core.len() as u64).to_le_bytes());
        key.update(core.as_bytes());
        key.update_reader(content)?;
        let path = directory
            .canonicalize()?
            .join(format!("{}.{extension}", key.finalize().to_hex()));
        let lock = storage::lock(&path)?;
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

    /// Whether a previous image was loaded or published during this session.
    pub fn has_snapshot(&self) -> bool {
        self.original.is_some()
    }

    /// Leave the core's own initialization intact when there is no save.
    pub fn restore<S: SaveRam>(
        &self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<(), S::Error> {
        self.restore_with(|bytes| session.restore_save_ram(host, bytes))
    }

    pub fn restore_rtc<S: Rtc>(
        &self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<(), S::Error> {
        self.restore_with(|bytes| session.restore_rtc(host, bytes))
    }

    fn restore_with<E>(&self, restore: impl FnOnce(&[u8]) -> Result<(), E>) -> Result<(), E> {
        if let Some(bytes) = &self.original {
            restore(bytes)?;
        }
        Ok(())
    }

    /// Copy before unloading; a changed region size must fail the transfer.
    pub fn capture<S: SaveRam>(
        self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<PendingSave, S::Error> {
        self.capture_with(|bytes| session.read_save_ram(host, bytes))
    }

    pub fn capture_rtc<S: Rtc>(
        self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<PendingSave, S::Error> {
        self.capture_with(|bytes| session.read_rtc(host, bytes))
    }

    /// Like [Self::autosave], let the host fill an exact-size image, but
    /// defer publication until after successful teardown.
    pub fn capture_with<E>(
        self,
        read: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<PendingSave, E> {
        let bytes = self.snapshot(read)?;
        Ok(PendingSave { file: self, bytes })
    }

    fn snapshot<E>(&self, read: impl FnOnce(&mut [u8]) -> Result<(), E>) -> Result<Vec<u8>, E> {
        let mut bytes = vec![0; self.size];
        read(&mut bytes)?;
        Ok(bytes)
    }

    /// Checkpoint one region between steps without releasing its lock. The
    /// caller must stop on error: a core read may have failed, or publication
    /// may have reached rename but failed to sync the directory.
    pub fn autosave<E>(
        &mut self,
        read: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<(), AutosaveError<E>> {
        let bytes = self.snapshot(read).map_err(AutosaveError::Capture)?;
        self.publish(bytes).map_err(AutosaveError::Publish)
    }

    fn publish(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        if self.original.as_ref() == Some(&bytes) {
            return Ok(());
        }
        let path = &self.path;
        storage::publish(path, &[&bytes], || {
            // Catch external changes made while playing, including deletion or import.
            if read_existing(path, self.size)? != self.original {
                return Err(io::Error::other(
                    "save changed during play; refusing to overwrite",
                ));
            }
            Ok(())
        })
        .map_err(|err| io::Error::new(err.kind(), format!("saving {}: {err}", path.display())))?;
        // The next checkpoint or final commit must compare against our last write.
        self.original = Some(bytes);
        Ok(())
    }
}

impl PendingSave {
    /// Publish only after successful teardown. Never truncate an existing save.
    pub fn commit(mut self) -> io::Result<()> {
        self.file.publish(self.bytes)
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
