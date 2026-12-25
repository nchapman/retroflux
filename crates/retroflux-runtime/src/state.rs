//! Versioned save states. Checksums detect damage, not malicious input; only
//! load trusted files since the core interprets the opaque payload.

use std::env::consts::{ARCH, OS};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek};
use std::path::{Path, PathBuf};

use blake3::{Hash, Hasher};
use retroflux_core::MAX_STATE_BYTES;

use crate::{SaveFile, storage};

// V1: magic/version, compatibility digest, checksum of those fields and the
// payload, then the payload up to EOF. No untrusted length field to allocate from.
const MAGIC: &[u8; 8] = b"RFXSTAT\x01";
const HEADER: usize = MAGIC.len() + 2 * blake3::OUT_LEN;
const MAX_FILE: u64 = (HEADER + MAX_STATE_BYTES) as u64;

// V2 extends the common header with a little-endian u32 preview length,
// preview checksum and preview, before the state. The checksum binds the
// preview to the state digest and inferred state length without reading it.
const MAGIC_V2: &[u8; 8] = b"RFXSTAT\x02";
const HEADER_V2: usize = HEADER + 4 + blake3::OUT_LEN;
const MAX_PREVIEW_BYTES: usize = 256 * 1024;

struct StateFile {
    file: File,
    state_len: usize,
    checksum: [u8; blake3::OUT_LEN],
    preview: Option<Vec<u8>>,
}

/// State slots for one core and game. Slot selection is frontend policy.
#[derive(Clone)]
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
        let mut key = Hasher::new();
        key.update(&(core.len() as u64).to_le_bytes());
        key.update(core.as_bytes());
        key.update(&[u8::from(content.is_some())]);
        if let Some(reader) = content {
            key.update_reader(reader)?;
        }
        Self::from_key(directory, version, key.finalize())
    }

    pub fn for_subsystem(
        directory: &Path,
        core: &str,
        version: &str,
        identity: crate::SubsystemIdentity,
    ) -> io::Result<Self> {
        Self::from_key(directory, version, identity.save_key(core))
    }

    fn from_key(directory: &Path, version: &str, key: Hash) -> io::Result<Self> {
        let directory = directory.canonicalize()?;
        if !directory.metadata()?.is_dir() {
            return Err(io::Error::new(
                ErrorKind::NotADirectory,
                "expected a save directory",
            ));
        }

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
        self.read_payload(&mut self.read_header(slot)?)
    }

    /// Skip missing states and states older than any supplied battery file.
    /// Validate even stale states so damage is never mistaken for absence.
    pub fn load_if_current<'a>(
        &self,
        slot: u8,
        battery: impl IntoIterator<Item = &'a SaveFile>,
    ) -> io::Result<Option<Vec<u8>>> {
        let mut state = match self.read_header(slot) {
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let bytes = self.read_payload(&mut state)?;
        // A concurrent publish may have replaced the path since we opened it.
        let modified = state.file.metadata()?.modified()?;
        for file in battery {
            let meta = match file.path().metadata() {
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                other => other?,
            };
            if meta.modified()? > modified {
                return Ok(None);
            }
        }
        Ok(Some(bytes))
    }

    fn read_payload(&self, state: &mut StateFile) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; state.state_len];
        state.file.read_exact(&mut bytes)?;
        let magic = if state.preview.is_some() {
            MAGIC_V2
        } else {
            MAGIC
        };
        if state.file.read(&mut [0])? != 0
            || self.checksum(magic, &bytes).as_bytes() != &state.checksum
        {
            return Err(invalid("save state checksum mismatch"));
        }
        Ok(bytes)
    }

    /// Verify the preview without reading the state payload. Compatible v1
    /// files have no preview; only `load` verifies the payload itself.
    pub fn preview(&self, slot: u8) -> io::Result<Option<Vec<u8>>> {
        Ok(self.read_header(slot)?.preview)
    }

    fn read_header(&self, slot: u8) -> io::Result<StateFile> {
        let (mut file, len) = open(&self.path(slot))?;
        let (header, state_len, preview_len) = read_layout(&mut file, len)?;
        let (compatibility, expected) = header[MAGIC.len()..].split_at(blake3::OUT_LEN);
        if compatibility != self.compatibility.as_bytes() {
            return Err(invalid(
                "incompatible save state: core, version, content or platform differs",
            ));
        }
        let checksum = expected.try_into().unwrap();
        let preview = if preview_len == 0 {
            None
        } else {
            let mut digest = [0; blake3::OUT_LEN];
            file.read_exact(&mut digest)?;
            let mut preview = vec![0; preview_len];
            file.read_exact(&mut preview)?;
            if self
                .preview_checksum(&checksum, state_len, &preview)
                .as_bytes()
                != &digest
            {
                return Err(invalid("save state preview checksum mismatch"));
            }
            Some(preview)
        };
        Ok(StateFile {
            file,
            state_len,
            checksum,
            preview,
        })
    }

    /// Serialize writers per slot and publish only after the entire file is synced.
    pub fn save(&self, slot: u8, bytes: &[u8]) -> io::Result<()> {
        self.publish(slot, bytes, None)
    }

    /// Atomically replace both the state and its opaque 1 byte to 256 KiB preview.
    pub fn save_with_preview(&self, slot: u8, bytes: &[u8], preview: &[u8]) -> io::Result<()> {
        if !(1..=MAX_PREVIEW_BYTES).contains(&preview.len()) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "expected 1 byte to 256 KiB of preview",
            ));
        }
        self.publish(slot, bytes, Some(preview))
    }

    fn publish(&self, slot: u8, bytes: &[u8], preview: Option<&[u8]>) -> io::Result<()> {
        if !(1..=MAX_STATE_BYTES).contains(&bytes.len()) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "expected 1 byte to 64 MiB of state",
            ));
        }
        let path = self.path(slot);
        let _lock = storage::lock(&path)?;
        let original = existing_digest(&path)?;
        let magic = if preview.is_some() { MAGIC_V2 } else { MAGIC };
        let checksum = self.checksum(magic, bytes);
        let mut parts: Vec<&[u8]> = vec![magic, self.compatibility.as_bytes(), checksum.as_bytes()];
        let (length, digest);
        if let Some(preview) = preview {
            length = (preview.len() as u32).to_le_bytes();
            digest = self.preview_checksum(checksum.as_bytes(), bytes.len(), preview);
            parts.extend_from_slice(&[&length, digest.as_bytes(), preview]);
        }
        parts.push(bytes);
        storage::publish(&path, &parts, || {
            if existing_digest(&path)? != original {
                return Err(io::Error::other(
                    "state changed during save; refusing to overwrite",
                ));
            }
            Ok(())
        })
    }

    fn preview_checksum(
        &self,
        checksum: &[u8; blake3::OUT_LEN],
        state_len: usize,
        preview: &[u8],
    ) -> Hash {
        Hasher::new()
            .update(MAGIC_V2)
            .update(self.compatibility.as_bytes())
            .update(checksum)
            .update(&(preview.len() as u32).to_le_bytes())
            .update(&(state_len as u64).to_le_bytes())
            .update(preview)
            .finalize()
    }

    fn checksum(&self, magic: &[u8], bytes: &[u8]) -> Hash {
        Hasher::new()
            .update(magic)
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
    if len > (HEADER_V2 + MAX_PREVIEW_BYTES + MAX_STATE_BYTES) as u64 {
        return Err(invalid("save state exceeds 64 MiB"));
    }
    Ok((file, len))
}

fn read_layout(file: &mut File, len: u64) -> io::Result<([u8; HEADER], usize, usize)> {
    let len = len as usize;
    if len <= HEADER {
        return Err(invalid("truncated or empty save state"));
    }
    let mut header = [0; HEADER];
    file.read_exact(&mut header)?;
    let (offset, preview_len) = match &header[..MAGIC.len()] {
        magic if magic == MAGIC => (HEADER, 0),
        magic if magic == MAGIC_V2 => {
            if len <= HEADER_V2 {
                return Err(invalid("truncated save state preview header"));
            }
            let mut length = [0; 4];
            file.read_exact(&mut length)?;
            let size = u32::from_le_bytes(length) as usize;
            if !(1..=MAX_PREVIEW_BYTES).contains(&size) {
                return Err(invalid("invalid save state preview length"));
            }
            (HEADER_V2 + size, size)
        }
        _ => return Err(invalid("unknown save state format or version")),
    };
    let state_len = len.saturating_sub(offset);
    if !(1..=MAX_STATE_BYTES).contains(&state_len) {
        return Err(invalid("invalid save state payload length"));
    }
    Ok((header, state_len, preview_len))
}

// Detect non-cooperating edits during publication without retaining a second state.
fn existing_digest(path: &Path) -> io::Result<Option<Hash>> {
    let (mut file, len) = match open(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    // Only a v2 preview can justify exceeding the original file limit.
    if len > MAX_FILE {
        read_layout(&mut file, len)?;
        file.rewind()?;
    }
    let mut digest = Hasher::new();
    digest.update_reader(file.take(len + 1))?;
    if digest.count() != len {
        return Err(invalid("save state changed while reading"));
    }
    Ok(Some(digest.finalize()))
}

#[cfg(test)]
mod tests;
