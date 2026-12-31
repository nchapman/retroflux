//! Pending art is private, not a second portable metadata cache. The file
//! name identifies the physical game; its contents are a checksum and an
//! opaque provider path. Neither supplies a local destination.
use super::*;

const DIRECTORY: &str = "pending-art";
pub(super) const MAX_RECEIPTS: usize = 1024;
const MAX_REMOTE: usize = 2048;

pub(super) struct Receipt {
    path: PathBuf,
    key: blake3::Hash,
}

impl Receipt {
    pub fn new(state: &Path, physical: &Path) -> Self {
        let key = blake3::hash(physical.as_os_str().as_encoded_bytes());
        Self {
            path: state.join(DIRECTORY).join(key.to_hex().as_str()),
            key,
        }
    }

    pub fn exists(&self) -> io::Result<bool> {
        match self.path.symlink_metadata() {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn checksum(&self, fields: blake3::Hash, remote: &[u8]) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        hash.update(self.key.as_bytes());
        hash.update(fields.as_bytes());
        hash.update(remote);
        hash.finalize()
    }

    /// A missing or changed record cannot authenticate an orphan. Remove it
    /// even if normal identification is no longer allowed for this game.
    pub fn recover(&self, fields: Option<blake3::Hash>) -> io::Result<Option<String>> {
        let meta = match self.path.symlink_metadata() {
            Ok(meta) if meta.is_file() => meta,
            Ok(_) => return Err(io::ErrorKind::PermissionDenied.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let limit = (blake3::OUT_LEN + MAX_REMOTE) as u64;
        if let Some(fields) = fields
            && meta.len() <= limit
        {
            let mut bytes = Vec::new();
            fs::File::open(&self.path)?
                .take(limit + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 == meta.len()
                && let Some((sum, remote)) = bytes.split_at_checked(blake3::OUT_LEN)
                && sum == self.checksum(fields, remote).as_bytes()
                && let Ok(remote) = std::str::from_utf8(remote)
                && valid(remote)
            {
                return Ok(Some(remote.to_owned()));
            }
        }
        self.clear()?;
        Ok(None)
    }

    pub fn clear(&self) -> io::Result<()> {
        fs::remove_file(&self.path)?;
        sync_directory(self.path.parent().unwrap());
        Ok(())
    }

    pub fn save(&self, fields: blake3::Hash, remote: &str) -> io::Result<()> {
        if !valid(remote) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Exclusive creation under the writer: a partial write is an invalid
        // orphan, safe to discard. Never rename over another pending request.
        let mut file = fs::File::create_new(&self.path)?;
        let mut record = Vec::with_capacity(blake3::OUT_LEN + remote.len());
        record.extend_from_slice(self.checksum(fields, remote.as_bytes()).as_bytes());
        record.extend_from_slice(remote.as_bytes());
        file.write_all(&record)?;
        file.sync_all()?;
        drop(file);
        if self.recover(Some(fields))?.as_deref() != Some(remote) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "pending artwork did not round-trip",
            ));
        }
        Ok(())
    }
}

pub(super) fn valid(remote: &str) -> bool {
    !remote.is_empty() && remote.len() <= MAX_REMOTE && !remote.contains(char::is_control)
}

/// Validate private storage and report whether receipts can exist.
pub(super) fn check(state: &Path) -> io::Result<bool> {
    if !state.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(checked_directory(state, Path::new(DIRECTORY))?.is_some())
}

pub(super) fn save_all(state: &Path, pending: &[(Receipt, blake3::Hash, &str)]) -> io::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }

    let dir = state.join(DIRECTORY);
    match fs::create_dir(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && directory(&dir)? => (),
        Err(e) => return Err(e),
    }
    // A failed directory sync must also be retried on the next attempt.
    #[cfg(unix)]
    fs::File::open(state)?.sync_all()?;
    let mut total = pending.len();
    for entry in fs::read_dir(&dir)? {
        entry?;
        total += 1;
        if total > MAX_RECEIPTS {
            break;
        }
    }
    if total > MAX_RECEIPTS {
        return Err(io::Error::other("too many pending artwork downloads"));
    }
    for (receipt, fields, remote) in pending {
        receipt.save(*fields, remote)?;
    }
    // Unlike post-commit directory sync, failure here must abort the XML.
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
