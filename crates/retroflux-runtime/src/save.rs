//! Battery RAM and RTC policy for file-backed frontends. No I/O during stepping.

use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use retroflux_core::{Host, Rtc, SaveRam};

use crate::storage;

mod battery;
pub use battery::BatteryRam;

/// Exclusive access to one raw save. Hold a separate lock across load, play
/// and atomic replacement: locking the replaced file would lose the lock.
pub struct SaveFile {
    path: PathBuf,
    _lock: storage::Lock,
    // The restore image may come from the previous generation while the
    // primary remains empty until the first successful publication.
    original: Option<Vec<u8>>,
    staged: Option<Image>,
    empty: bool,
    previous: Previous,
    size: usize,
    shorter: Option<ShorterSaves>,
}

/// A copy of one region. The core changed the size of a resized one, so it
/// doesn't fit the save file. Only publishing it fails: the core and its other
/// regions remain usable.
enum Image {
    Whole(Vec<u8>),
    Resized(Vec<u8>),
}

/// A core can store less than the region it offers at launch, once it knows
/// the size a game uses. Other frontends save that shorter image as is.
#[derive(Clone, Copy)]
pub struct ShorterSaves {
    pub accepts: fn(usize) -> bool,
    /// The core's own value for the rest of the region.
    pub fill: u8,
}

/// Owned snapshot, independent of the core. Drop it on teardown failure.
pub struct PendingSave {
    file: SaveFile,
    image: Image,
}

/// A failed core read forbids further session operations. A storage error
/// still permits independent regions and explicit exit states to be captured.
#[derive(Debug)]
pub enum AutosaveError<E> {
    Capture(E),
    Publish(io::Error),
}

impl SaveFile {
    /// Name the lock separately so it can stay out of the player's folder.
    /// Create folders now: a card removed during play must cause an error,
    /// not a new library at its mount point.
    pub(crate) fn open(
        path: PathBuf,
        record: &Path,
        size: usize,
        shorter: Option<ShorterSaves>,
    ) -> io::Result<Self> {
        if !(1..=16 * 1024 * 1024).contains(&size) {
            return Err(io::Error::other(
                "expected 1 byte to 16 MiB of battery data",
            ));
        }
        std::fs::create_dir_all(path.parent().expect("save path has a directory"))?;
        std::fs::create_dir_all(record.parent().expect("record has a directory"))?;
        let lock = storage::lock_with(record, &path)?;
        let mut original = read_existing(&path, size, shorter)?;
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
            shorter,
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

    /// Copy the clock before unloading, or skip it if the core withdrew it.
    pub fn capture_rtc<S: Rtc>(
        self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<Option<PendingSave>, S::Error> {
        let image = self.image(session.rtc_size(host)?, |b| session.read_rtc(host, b))?;
        Ok(image.map(|image| PendingSave { file: self, image }))
    }

    /// Copy the clock between steps; see [Self::stage].
    pub fn stage_rtc<S: Rtc>(
        &mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<(), S::Error> {
        self.staged = None;
        self.staged = self.image(session.rtc_size(host)?, |b| session.read_rtc(host, b))?;
        Ok(())
    }

    /// Cores can hide a region while there's nothing to save, or resize it.
    /// RetroArch 69a4f0e, save.c:322-335: check the size again for every save
    /// and skip an empty region. A resized one no longer matches this file.
    fn image<E>(
        &self,
        visible: usize,
        read: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<Option<Image>, E> {
        if visible == 0 {
            return Ok(None);
        }
        if visible != self.size {
            let mut bytes = vec![0; visible];
            read(&mut bytes)?;
            return Ok(Some(Image::Resized(bytes)));
        }
        self.snapshot(read).map(|bytes| Some(Image::Whole(bytes)))
    }

    fn publish_image(&mut self, image: &Image) -> io::Result<()> {
        match image {
            Image::Whole(bytes) => self.publish(bytes),
            Image::Resized(bytes) => Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "the core changed its save from {} to {} bytes; keeping {}",
                    self.size,
                    bytes.len(),
                    self.path.display()
                ),
            )),
        }
    }

    /// Like [Self::autosave], let the host fill an exact-size image, but
    /// defer publication until after successful teardown.
    pub fn capture_with<E>(
        self,
        read: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<PendingSave, E> {
        let image = Image::Whole(self.snapshot(read)?);
        Ok(PendingSave { file: self, image })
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
        self.staged = Some(Image::Whole(self.snapshot(read)?));
        Ok(())
    }

    /// Consume the staged image, retaining the lock and comparison baseline.
    pub fn publish_staged(&mut self) -> io::Result<()> {
        if let Some(image) = self.staged.take() {
            self.publish_image(&image)?;
        }
        Ok(())
    }

    /// Checkpoint one region between steps without releasing its lock. The
    /// caller must stop after a failed core read. A storage failure leaves the
    /// last published image as the baseline for a retry.
    pub fn autosave<E>(
        &mut self,
        read: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<(), AutosaveError<E>> {
        self.stage(read).map_err(AutosaveError::Capture)?;
        self.publish_staged().map_err(AutosaveError::Publish)
    }

    fn publish(&mut self, bytes: &[u8]) -> io::Result<()> {
        if !self.empty && self.original.as_deref() == Some(bytes) {
            return Ok(());
        }
        self.replace(bytes).map_err(|err| {
            io::Error::new(err.kind(), format!("saving {}: {err}", self.path.display()))
        })?;
        self.empty = false;
        // The next checkpoint or final commit must compare against our last write.
        self.original = Some(bytes.to_vec());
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
        if read_existing(&self.path, self.size, self.shorter)?.as_deref() != expected {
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
    /// Whether the core changed the region's size. Publishing it will fail but
    /// leaves the files as they were at the last successful save.
    pub fn resized(&self) -> bool {
        matches!(self.image, Image::Resized(_))
    }

    /// Publish only after successful teardown. Never truncate an existing save.
    /// There is no later retry, so on failure write the progress to a new file
    /// and say where it is. RetroArch 69a4f0e, save.c:401-444, does the same.
    pub fn commit(mut self) -> io::Result<()> {
        let Err(err) = self.file.publish_image(&self.image) else {
            return Ok(());
        };
        let (Image::Whole(bytes) | Image::Resized(bytes)) = &self.image;
        let path = &self.file.path;
        // The folder itself may be what failed, such as a full or removed card.
        let elsewhere = std::env::temp_dir().join(path.file_name().expect("save has a name"));
        let rescued = storage::rescue(path, bytes)
            .or_else(|_| storage::rescue(&elsewhere, bytes))
            .map_or_else(
                |lost| format!("this session's progress was lost: {lost}"),
                |copy| format!("this session's progress is in {}", copy.display()),
            );
        Err(io::Error::new(err.kind(), format!("{err}; {rescued}")))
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

// Bind the checkpoint to its region, not its name: a player can rename a game
// and its saves together. The primary never identified its own game either.
fn checksum(path: &Path, image: &[u8]) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(path.extension().unwrap().as_encoded_bytes());
    hasher.update(image);
    hasher.finalize()
}

fn read_previous(path: &Path, size: usize) -> io::Result<(Previous, Option<Vec<u8>>)> {
    let previous = previous_path(path);
    let Some(mut bytes) = read_existing(&previous, size + blake3::OUT_LEN, None)? else {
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

fn read_existing(
    path: &Path,
    size: usize,
    shorter: Option<ShorterSaves>,
) -> io::Result<Option<Vec<u8>>> {
    let meta = match path.symlink_metadata() {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let invalid = |message| Err(io::Error::new(ErrorKind::InvalidData, message));
    if !meta.is_file() {
        return invalid(format!("{} is not a regular file", path.display()));
    }
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    // One more byte than fits shows that the file is too long.
    (&mut file).take(size as u64 + 1).read_to_end(&mut bytes)?;
    let len = bytes.len();
    if len == 0 || len == size {
        return Ok(Some(bytes));
    }
    if bytes.starts_with(b"#RZIPv") {
        return invalid(format!(
            "RetroArch compressed {}; turn off SaveRAM Compression there and save again",
            path.display()
        ));
    }
    if let Some(shorter) = shorter.filter(|s| len < size && (s.accepts)(len)) {
        bytes.resize(size, shorter.fill);
        return Ok(Some(bytes));
    }
    // Another emulator, or another program, can use a different format.
    invalid(format!(
        "This emulator can't use the {}-byte save {}; it needs {size} bytes",
        meta.len(),
        path.display()
    ))
}

#[cfg(test)]
mod tests;
