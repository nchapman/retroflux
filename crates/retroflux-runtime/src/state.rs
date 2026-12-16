//! Versioned save states. Checksums detect damage, not malicious input; only
//! load trusted files since the core interprets the opaque payload.

use std::env::consts::{ARCH, OS};
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use blake3::{Hash, Hasher};
use retroflux_core::MAX_STATE_BYTES;

use crate::storage;

// V1: magic/version, compatibility digest, checksum of those fields and the
// payload, then the payload up to EOF. No untrusted length field to allocate from.
const MAGIC: &[u8; 8] = b"RFXSTAT\x01";
const HEADER: usize = MAGIC.len() + 2 * blake3::OUT_LEN;
const MAX_FILE: u64 = (HEADER + MAX_STATE_BYTES) as u64;

/// State slots for one core and game. Slot selection is frontend policy.
pub struct StateSlots {
    directory: PathBuf,
    key: Hash,
    compatibility: Hash,
}

impl StateSlots {
    /// Stream the selected content once. No content is distinct from an empty game.
    pub fn new(
        directory: &Path,
        core: &str,
        version: &str,
        content: Option<impl Read>,
    ) -> io::Result<Self> {
        let directory = directory.canonicalize()?;
        if !directory.metadata()?.is_dir() {
            return Err(io::Error::new(
                ErrorKind::NotADirectory,
                "expected a save directory",
            ));
        }
        let mut key = Hasher::new();
        key.update(&(core.len() as u64).to_le_bytes());
        key.update(core.as_bytes());
        key.update(&[u8::from(content.is_some())]);
        if let Some(reader) = content {
            key.update_reader(reader)?;
        }
        let key = key.finalize();
        let mut compatibility = Hasher::new();
        compatibility.update(key.as_bytes());
        for field in [version, OS, ARCH] {
            compatibility.update(&(field.len() as u64).to_le_bytes());
            compatibility.update(field.as_bytes());
        }
        compatibility.update(&[usize::BITS as u8, u8::from(cfg!(target_endian = "little"))]);
        Ok(Self {
            directory,
            key,
            compatibility: compatibility.finalize(),
        })
    }

    /// Version and platform affect compatibility, not discovery.
    pub fn path(&self, slot: u8) -> PathBuf {
        self.directory
            .join(format!("{}.state{slot}", self.key.to_hex()))
    }

    /// Return only a complete, compatible and verified payload.
    pub fn load(&self, slot: u8) -> io::Result<Vec<u8>> {
        let (mut file, len) = open(&self.path(slot))?;
        if len <= HEADER as u64 {
            return Err(invalid("truncated or empty save state"));
        }
        let mut header = [0; HEADER];
        file.read_exact(&mut header)?;
        let (magic, hashes) = header.split_at(MAGIC.len());
        let (compatibility, expected) = hashes.split_at(blake3::OUT_LEN);
        if magic != MAGIC {
            return Err(invalid("unknown save state format or version"));
        }
        if compatibility != self.compatibility.as_bytes() {
            return Err(invalid(
                "incompatible save state: core, version, content or platform differs",
            ));
        }
        let mut bytes = vec![0; len as usize - HEADER];
        file.read_exact(&mut bytes)?;
        if file.read(&mut [0])? != 0 || self.checksum(&bytes).as_bytes() != expected {
            return Err(invalid("save state checksum mismatch"));
        }
        Ok(bytes)
    }

    /// Serialize writers per slot and publish only after the entire file is synced.
    pub fn save(&self, slot: u8, bytes: &[u8]) -> io::Result<()> {
        if !(1..=MAX_STATE_BYTES).contains(&bytes.len()) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "expected 1 byte to 64 MiB of state",
            ));
        }
        let path = self.path(slot);
        let _lock = storage::lock(&path)?;
        let original = existing_digest(&path)?;
        let checksum = self.checksum(bytes);
        storage::publish(
            &path,
            &[
                MAGIC,
                self.compatibility.as_bytes(),
                checksum.as_bytes(),
                bytes,
            ],
            || {
                if existing_digest(&path)? != original {
                    return Err(io::Error::other(
                        "state changed during save; refusing to overwrite",
                    ));
                }
                Ok(())
            },
        )
    }

    fn checksum(&self, bytes: &[u8]) -> Hash {
        Hasher::new()
            .update(MAGIC)
            .update(self.compatibility.as_bytes())
            .update(bytes)
            .finalize()
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

fn open(path: &Path) -> io::Result<(File, u64)> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("expected a regular save state file"));
    }
    // A concurrent publish can change the path. Size the read from our open file.
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > MAX_FILE {
        return Err(invalid("save state exceeds 64 MiB"));
    }
    Ok((file, len))
}

// Detect non-cooperating edits during publication without retaining a second state.
fn existing_digest(path: &Path) -> io::Result<Option<Hash>> {
    let (file, len) = match open(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let mut digest = Hasher::new();
    digest.update_reader(file.take(len + 1))?;
    if digest.count() != len {
        return Err(invalid("save state changed while reading"));
    }
    Ok(Some(digest.finalize()))
}

#[cfg(test)]
mod tests;
