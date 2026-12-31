//! A session handle can disappear before its coordinator finishes a commit.
//! Keep coordinator ownership separate from the shorter catalog critical
//! sections: activity must make progress even while a provider is offline.
use super::*;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{LazyLock, MutexGuard, Weak};

#[derive(Debug, Default)]
pub(super) struct Ownership {
    leased: AtomicBool,
    #[cfg(feature = "sqlite-catalog")]
    pub(super) working: AtomicBool,
    pub(super) writer: Mutex<()>,
    pub(super) generation: AtomicUsize,
}

/// Exclusive process-local coordinator ownership. Dropping the guard allows
/// another coordinator to recover durable intent, even if HTTP is still in flight.
#[derive(Debug)]
#[must_use]
pub struct MetadataLease(Arc<Ownership>);

impl Drop for MetadataLease {
    fn drop(&mut self) {
        self.0.leased.store(false, Ordering::Release);
    }
}

impl Catalog {
    /// Acquire on the coordinator thread before opening private state. Hold
    /// through its last write, never in HTTP workers. Returns `WouldBlock`
    /// rather than waiting for another coordinator; retry while still open.
    pub fn metadata_lease(&self) -> io::Result<MetadataLease> {
        let owner = self.ownership()?;
        if owner.leased.swap(true, Ordering::Acquire) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // Reopening a session on an existing catalog is also a reload boundary.
        #[cfg(feature = "sqlite-catalog")]
        if self.working.is_some() {
            return Ok(MetadataLease(owner.clone()));
        }
        self.invalidate();
        Ok(MetadataLease(owner.clone()))
    }

    pub(super) fn ownership(&self) -> io::Result<&Arc<Ownership>> {
        static LIBRARIES: LazyLock<Mutex<HashMap<PathBuf, Weak<Ownership>>>> =
            LazyLock::new(Mutex::default);
        if let Some(owner) = self.owner.get() {
            return Ok(owner);
        }
        let key = data_key(&self.data)?;
        Ok(self.owner.get_or_init(|| {
            // The registry is only a mapping of independent weak references;
            // an interrupted insertion cannot leave a partial owner.
            let mut libraries = LIBRARIES.lock().unwrap_or_else(|e| e.into_inner());
            libraries.retain(|_, owner| owner.strong_count() != 0);
            if let Some(owner) = libraries.get(&key).and_then(Weak::upgrade) {
                return owner;
            }
            let owner = Arc::default();
            libraries.insert(key, Arc::downgrade(&owner));
            owner
        }))
    }

    pub(super) fn lock_writer(&self) -> io::Result<MutexGuard<'_, ()>> {
        let owner = self.ownership()?;
        let guard = owner
            .writer
            .lock()
            .map_err(|_| io::Error::other("interrupted catalog edit"))?;
        #[cfg(feature = "sqlite-catalog")]
        if self.working.is_none() && owner.working.load(Ordering::Acquire) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(guard)
    }
}

// A fresh library need not have a data directory yet. Resolve the existing
// prefix without creating anything or taking the registry mutex across I/O.
fn data_key(data: &Path) -> io::Result<PathBuf> {
    let data = std::path::absolute(data)?;
    let mut prefix = data.as_path();
    loop {
        match prefix.canonicalize() {
            Ok(path) if prefix == data => return Ok(path),
            Ok(path) => return Ok(path.join(data.strip_prefix(prefix).unwrap())),
            Err(e) if e.kind() == io::ErrorKind::NotFound && prefix.file_name().is_some() => {
                prefix = prefix.parent().unwrap();
            }
            Err(e) => return Err(e),
        }
    }
}
