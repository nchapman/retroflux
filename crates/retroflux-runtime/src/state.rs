//! Versioned save states. Checksums detect damage, not malicious input; only
//! load trusted files since the core interprets the opaque payload.

use std::env::consts::{ARCH, OS};
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use blake3::{Hash, Hasher};
use retroflux_core::MAX_STATE_BYTES;

use crate::files::with_suffix;
use crate::{BatteryId, ContentId, storage};

// Magic/version, compatibility digest, battery digest (zero unless resuming),
// little-endian u32 preview length (zero for none), preview checksum, state
// checksum, preview, then the state up to EOF. Each checksum covers the fields
// before it. Neither length is trusted for an allocation until it's in range.
const MAGIC: &[u8; 8] = b"RFXSTAT\x03";
const HEADER: usize = MAGIC.len() + 4 + 4 * blake3::OUT_LEN;
const MAX_PREVIEW_BYTES: usize = 256 * 1024;
const MAX_FILE: u64 = (HEADER + MAX_PREVIEW_BYTES + MAX_STATE_BYTES) as u64;

struct StateFile {
    file: File,
    state_len: usize,
    header: Header,
    preview: Option<Vec<u8>>,
}

struct Header {
    compatibility: [u8; blake3::OUT_LEN],
    battery: [u8; blake3::OUT_LEN],
    preview_len: u32,
    preview: [u8; blake3::OUT_LEN],
    state: [u8; blake3::OUT_LEN],
}

/// A state file replaced by a save, so that the save can be undone.
pub struct Overwritten {
    slot: u8,
    bytes: Vec<u8>,
}

impl Overwritten {
    pub fn slot(&self) -> u8 {
        self.slot
    }
}

/// State slots for one core and game. Slot selection is frontend policy.
#[derive(Clone)]
pub struct StateSlots {
    stem: PathBuf,
    record: PathBuf,
    compatibility: Hash,
    previous: [Option<Hash>; 2],
}

impl StateSlots {
    /// Reserved for resuming the last clean exit, outside the manual slots.
    pub const RESUME: u8 = u8::MAX;

    /// Slots are named after `stem`, and their locks after `record`. As with
    /// battery saves, create the folder before play rather than when saving.
    pub(crate) fn open(
        stem: PathBuf,
        record: PathBuf,
        core: &str,
        content: ContentId,
    ) -> io::Result<Self> {
        for path in [&stem, &record] {
            std::fs::create_dir_all(path.parent().expect("state path has a directory"))?;
        }
        // Not the core's version: most updates keep reading earlier states, and
        // the core rejects one that it can't. Like RetroArch 69a4f0e, let it.
        let mut compatibility = Hasher::new();
        for field in [core, OS, ARCH] {
            compatibility.update(&(field.len() as u64).to_le_bytes());
            compatibility.update(field.as_bytes());
        }
        let for_content = |id: Hash| {
            let mut key = compatibility.clone();
            key.update(id.as_bytes());
            key.update(&[usize::BITS as u8, u8::from(cfg!(target_endian = "little"))]);
            key.finalize()
        };
        Ok(Self {
            stem,
            record,
            compatibility: for_content(content.current),
            previous: content.previous.map(|old| old.map(for_content)),
        })
    }

    /// The same names as RetroArch, although its states aren't interchangeable.
    pub(crate) fn extension(slot: u8) -> String {
        match slot {
            0 => "state".into(),
            Self::RESUME => "state.auto".into(),
            slot => format!("state{slot}"),
        }
    }

    /// The core, content and platform affect compatibility, not discovery.
    pub fn path(&self, slot: u8) -> PathBuf {
        with_suffix(&self.stem, &Self::extension(slot))
    }

    /// Return only a complete, compatible and verified payload.
    pub fn load(&self, slot: u8) -> io::Result<Vec<u8>> {
        self.read_payload(&mut self.read_header(slot)?)
    }

    /// Skip a missing resume state, or one saved with other battery files.
    /// Validate even an outdated state so damage is never mistaken for absence.
    pub fn resume(&self, battery: BatteryId) -> io::Result<Option<Vec<u8>>> {
        let mut state = match self.read_header(Self::RESUME) {
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let bytes = self.read_payload(&mut state)?;
        Ok((&state.header.battery == battery.as_bytes()).then_some(bytes))
    }

    /// Replace the resume state, tying it to battery files already on disk.
    pub fn save_resume(&self, bytes: &[u8], battery: BatteryId) -> io::Result<()> {
        self.publish(Self::RESUME, bytes, None, *battery.as_bytes())
    }

    /// Keep a resume state that couldn't be used, making room for a new one.
    pub fn set_aside_resume(&self) -> io::Result<()> {
        let path = self.path(Self::RESUME);
        let _lock = self.lock(Self::RESUME)?;
        std::fs::rename(&path, with_suffix(&path, "prev"))
    }

    fn read_payload(&self, state: &mut StateFile) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; state.state_len];
        state.file.read_exact(&mut bytes)?;
        if state.file.read(&mut [0])? != 0
            || state.header.state_checksum(&bytes).as_bytes() != &state.header.state
        {
            return Err(invalid("save state checksum mismatch"));
        }
        Ok(bytes)
    }

    /// Verify the preview, if any, without reading the state payload. Only
    /// `load` verifies the payload itself.
    pub fn preview(&self, slot: u8) -> io::Result<Option<Vec<u8>>> {
        Ok(self.read_header(slot)?.preview)
    }

    fn read_header(&self, slot: u8) -> io::Result<StateFile> {
        let (mut file, len) = open(&self.path(slot))?;
        let (header, state_len) = read_layout(&mut file, len)?;
        if &header.compatibility != self.compatibility.as_bytes()
            && !self.previous.contains(&Some(header.compatibility.into()))
        {
            return Err(invalid(
                "incompatible save state: core, content or platform differs",
            ));
        }
        let mut preview = vec![0; header.preview_len as usize];
        file.read_exact(&mut preview)?;
        if header.preview_checksum(&preview).as_bytes() != &header.preview {
            return Err(invalid("save state preview checksum mismatch"));
        }
        Ok(StateFile {
            file,
            state_len,
            preview: (!preview.is_empty()).then_some(preview),
            header,
        })
    }

    /// Serialize writers per slot and publish only after the entire file is synced.
    pub fn save(&self, slot: u8, bytes: &[u8]) -> io::Result<()> {
        self.publish(slot, bytes, None, NO_BATTERY)
    }

    /// Atomically replace both the state and its opaque 1 byte to 256 KiB preview.
    pub fn save_with_preview(&self, slot: u8, bytes: &[u8], preview: &[u8]) -> io::Result<()> {
        if !(1..=MAX_PREVIEW_BYTES).contains(&preview.len()) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "expected 1 byte to 256 KiB of preview",
            ));
        }
        self.publish(slot, bytes, Some(preview), NO_BATTERY)
    }

    /// Copy a slot before saving over it. An empty slot has nothing to undo.
    pub fn before_save(&self, slot: u8) -> io::Result<Option<Overwritten>> {
        let (file, len) = match open(&self.path(slot)) {
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let mut bytes = Vec::new();
        file.take(len + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != len {
            return Err(invalid("save state changed while reading"));
        }
        Ok(Some(Overwritten { slot, bytes }))
    }

    pub fn undo_save(&self, overwritten: &Overwritten) -> io::Result<()> {
        self.replace(overwritten.slot, &[&overwritten.bytes])
    }

    fn publish(
        &self,
        slot: u8,
        bytes: &[u8],
        preview: Option<&[u8]>,
        battery: [u8; blake3::OUT_LEN],
    ) -> io::Result<()> {
        if !(1..=MAX_STATE_BYTES).contains(&bytes.len()) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "expected 1 byte to 256 MiB of state",
            ));
        }
        let preview = preview.unwrap_or_default();
        let mut header = Header {
            compatibility: *self.compatibility.as_bytes(),
            battery,
            preview_len: preview.len() as u32,
            preview: Default::default(),
            state: Default::default(),
        };
        header.preview = *header.preview_checksum(preview).as_bytes();
        header.state = *header.state_checksum(bytes).as_bytes();
        self.replace(slot, &[&header.to_bytes(), preview, bytes])
    }

    fn lock(&self, slot: u8) -> io::Result<storage::Lock> {
        let record = with_suffix(&self.record, &Self::extension(slot));
        storage::lock_with(&record, &self.path(slot))
    }

    fn replace(&self, slot: u8, parts: &[&[u8]]) -> io::Result<()> {
        let path = self.path(slot);
        let _lock = self.lock(slot)?;
        let original = existing_digest(&path)?;
        storage::publish(&path, parts, || {
            if existing_digest(&path)? != original {
                return Err(io::Error::other(
                    "state changed during save; refusing to overwrite",
                ));
            }
            Ok(())
        })
    }
}

/// Manual slots load whatever the battery files hold.
const NO_BATTERY: [u8; blake3::OUT_LEN] = [0; blake3::OUT_LEN];

impl Header {
    fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HEADER);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&self.compatibility);
        bytes.extend_from_slice(&self.battery);
        bytes.extend_from_slice(&self.preview_len.to_le_bytes());
        bytes.extend_from_slice(&self.preview);
        bytes.extend_from_slice(&self.state);
        bytes
    }

    fn read(file: &mut File) -> io::Result<Self> {
        fn field<const N: usize>(file: &mut File) -> io::Result<[u8; N]> {
            let mut bytes = [0; N];
            file.read_exact(&mut bytes)?;
            Ok(bytes)
        }
        if &field(file)? != MAGIC {
            return Err(invalid("unknown save state format or version"));
        }
        Ok(Self {
            compatibility: field(file)?,
            battery: field(file)?,
            preview_len: u32::from_le_bytes(field(file)?),
            preview: field(file)?,
            state: field(file)?,
        })
    }

    fn preview_checksum(&self, preview: &[u8]) -> Hash {
        self.common().update(preview).finalize()
    }

    fn state_checksum(&self, bytes: &[u8]) -> Hash {
        self.common().update(&self.preview).update(bytes).finalize()
    }

    fn common(&self) -> Hasher {
        let mut hasher = Hasher::new();
        hasher
            .update(MAGIC)
            .update(&self.compatibility)
            .update(&self.battery)
            .update(&self.preview_len.to_le_bytes());
        hasher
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
        return Err(invalid("save state exceeds 256 MiB"));
    }
    Ok((file, len))
}

/// Read the header and infer the state's length from the file's.
fn read_layout(file: &mut File, len: u64) -> io::Result<(Header, usize)> {
    let Some(rest) = (len as usize).checked_sub(HEADER) else {
        return Err(invalid("truncated or empty save state"));
    };
    let header = Header::read(file)?;
    let preview_len = header.preview_len as usize;
    if preview_len > MAX_PREVIEW_BYTES {
        return Err(invalid("invalid save state preview length"));
    }
    let state_len = rest.saturating_sub(preview_len);
    if !(1..=MAX_STATE_BYTES).contains(&state_len) {
        return Err(invalid("invalid save state payload length"));
    }
    Ok((header, state_len))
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
