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
    _lock: storage::Lock,
    // The restore image may come from the previous generation while the
    // primary remains empty until the first successful publication.
    original: Option<Vec<u8>>,
    staged: Option<Vec<u8>>,
    empty: bool,
    previous: Previous,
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
        let mut key = blake3::Hasher::new();
        key.update(&(core.len() as u64).to_le_bytes());
        key.update(core.as_bytes());
        key.update_reader(content)?;
        let path = directory
            .canonicalize()?
            .join(format!("{}.{extension}", key.finalize().to_hex()));
        Self::open_path(path, size)
    }

    pub(crate) fn open_path(path: PathBuf, size: usize) -> io::Result<Self> {
        if !(1..=16 * 1024 * 1024).contains(&size) {
            return Err(io::Error::other(
                "expected 1 byte to 16 MiB of battery data",
            ));
        }
        let lock = storage::lock(&path)?;
        let mut original = read_existing(&path, size)?;
        let empty = original.as_deref() == Some(&[]);
        let previous = match read_previous(&path, size) {
            Ok((previous, image)) => {
                if empty {
                    original = image;
                }
                previous
            }
            // Don't block a usable primary or overwrite an unreadable backup.
            Err(_) if !empty => Previous::Unavailable,
            Err(err) => return Err(err),
        };
        Ok(Self {
            path,
            _lock: lock,
            original,
            staged: None,
            empty,
            previous,
            size,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Show this warning at startup, identifying the affected region.
    pub fn warning(&self) -> Option<&'static str> {
        if self.empty {
            return Some(if self.has_snapshot() {
                "Empty save; using the previous checkpoint"
            } else {
                "Empty save; starting fresh with core defaults"
            });
        }
        matches!(self.previous, Previous::Unavailable)
            .then_some("Previous checkpoint unavailable; backup updates disabled")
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

    pub fn restore_with<E>(&self, restore: impl FnOnce(&[u8]) -> Result<(), E>) -> Result<(), E> {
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

    /// Copy one region on the core thread before handing off this locked file.
    /// Supersedes any prior staged image, even if the new read fails.
    pub fn stage<E>(&mut self, read: impl FnOnce(&mut [u8]) -> Result<(), E>) -> Result<(), E> {
        self.staged = None;
        self.staged = Some(self.snapshot(read)?);
        Ok(())
    }

    /// Consume the staged image, retaining the lock and comparison baseline.
    pub fn publish_staged(&mut self) -> io::Result<()> {
        if let Some(bytes) = self.staged.take() {
            self.publish(bytes)?;
        }
        Ok(())
    }

    /// Checkpoint one region between steps without releasing its lock. The
    /// caller must stop on error: a core read may have failed, or publication
    /// may have reached rename but failed to sync the directory.
    pub fn autosave<E>(
        &mut self,
        read: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<(), AutosaveError<E>> {
        self.stage(read).map_err(AutosaveError::Capture)?;
        self.publish_staged().map_err(AutosaveError::Publish)
    }

    fn publish(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        if !self.empty && self.original.as_ref() == Some(&bytes) {
            return Ok(());
        }
        self.replace(&bytes).map_err(|err| {
            io::Error::new(err.kind(), format!("saving {}: {err}", self.path.display()))
        })?;
        self.empty = false;
        // The next checkpoint or final commit must compare against our last write.
        self.original = Some(bytes);
        Ok(())
    }

    fn replace(&mut self, bytes: &[u8]) -> io::Result<()> {
        // Make the old image durable before replacing it. Never rotate a
        // zero-byte primary over the very checkpoint used for recovery.
        if !self.empty
            && self.previous != Previous::Unavailable
            && let Some(old) = &self.original
        {
            let hash = checksum(&self.path, old);
            if self.previous != Previous::Saved(hash) {
                storage::publish(&previous_path(&self.path), &[old, hash.as_bytes()], || {
                    self.check_primary()?;
                    self.check_previous()
                })?;
                self.previous = Previous::Saved(hash);
            }
        }
        storage::publish(&self.path, &[bytes], || {
            self.check_previous()?;
            // Check the destination last, immediately before its rename.
            self.check_primary()
        })
    }

    fn check_primary(&self) -> io::Result<()> {
        let expected = if self.empty {
            Some([].as_slice())
        } else {
            self.original.as_deref()
        };
        if read_existing(&self.path, self.size)?.as_deref() != expected {
            return Err(io::Error::other(
                "save changed during play; refusing to overwrite",
            ));
        }
        Ok(())
    }

    fn check_previous(&self) -> io::Result<()> {
        if self.previous != Previous::Unavailable
            && read_previous(&self.path, self.size)?.0 != self.previous
        {
            return Err(io::Error::other(
                "previous checkpoint changed during play; refusing to overwrite",
            ));
        }
        Ok(())
    }
}

impl PendingSave {
    /// Publish only after successful teardown. Never truncate an existing save.
    pub fn commit(mut self) -> io::Result<()> {
        self.file.publish(self.bytes)
    }
}

#[derive(PartialEq, Eq)]
enum Previous {
    Missing,
    Saved(blake3::Hash),
    Unavailable,
}

fn previous_path(path: &Path) -> PathBuf {
    let mut previous = path.to_owned();
    previous.add_extension("prev");
    previous
}

// Bind the checkpoint to both content identity and region, not the directory.
fn checksum(path: &Path, image: &[u8]) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(path.file_name().unwrap().as_encoded_bytes());
    hasher.update(image);
    hasher.finalize()
}

fn read_previous(path: &Path, size: usize) -> io::Result<(Previous, Option<Vec<u8>>)> {
    let previous = previous_path(path);
    let Some(mut bytes) = read_existing(&previous, size + blake3::OUT_LEN)? else {
        return Ok((Previous::Missing, None));
    };
    let invalid = || {
        io::Error::new(
            ErrorKind::InvalidData,
            format!("invalid previous checkpoint at {}", previous.display()),
        )
    };
    let (image, stored) = bytes.split_at_checked(size).ok_or_else(invalid)?;
    let hash = checksum(path, image);
    if stored != hash.as_bytes() {
        return Err(invalid());
    }
    bytes.truncate(size);
    Ok((Previous::Saved(hash), Some(bytes)))
}

fn read_existing(path: &Path, size: usize) -> io::Result<Option<Vec<u8>>> {
    let meta = match path.symlink_metadata() {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    if !meta.is_file() || (meta.len() != 0 && meta.len() != size as u64) {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("expected a regular {size}-byte save at {}", path.display()),
        ));
    }
    let mut file = File::open(path)?;
    let mut bytes = vec![0; meta.len() as usize];
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err(io::Error::other("save grew while reading"));
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests;
