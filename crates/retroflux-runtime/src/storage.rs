//! Atomic publication in a trusted local save directory.

use std::collections::BTreeSet;
use std::fs::{File, TryLockError};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use tempfile::NamedTempFile;

#[cfg(all(debug_assertions, feature = "storage-simulation"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PublishStage {
    Staged,
    Replaced,
}

#[cfg(all(debug_assertions, feature = "storage-simulation"))]
type Probe = fn(&Path, PublishStage) -> io::Result<()>;

#[cfg(all(debug_assertions, feature = "storage-simulation"))]
thread_local! {
    /// Test workers can fail one side of the rename without racing the filesystem.
    pub static PUBLISH_PROBE: std::cell::Cell<Probe> = const { std::cell::Cell::new(|_, _| Ok(())) };
}

/// Exclusive use of one save path, released on drop.
#[derive(Debug)]
pub(super) struct Lock {
    _file: File,
    _process: Option<ProcessLock>,
}

/// Lock files held by this process on storage without file locks.
static HELD: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

#[derive(Debug)]
struct ProcessLock(PathBuf);

impl ProcessLock {
    fn new(file: &Path) -> io::Result<Self> {
        // One file can be reached through several Android mount points.
        let file = file.canonicalize()?;
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        if !held.insert(file.clone()) {
            return Err(ErrorKind::WouldBlock.into());
        }
        Ok(Self(file))
    }
}

impl Drop for ProcessLock {
    fn drop(&mut self) {
        HELD.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// Lock a persistent sibling: replacing the destination must not drop the lock.
pub(super) fn lock(path: &Path) -> io::Result<Lock> {
    lock_with(path, path)
}

/// Lock `record` with a `.lock` extension on behalf of `path`. This keeps lock
/// files out of folders that players look through. The folder must exist: if
/// storage was removed during play, saving must not recreate it elsewhere.
pub(super) fn lock_with(record: &Path, path: &Path) -> io::Result<Lock> {
    let mut file = record.to_owned();
    file.add_extension("lock");
    match file.symlink_metadata() {
        Ok(meta) if !meta.is_file() => {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "expected a regular lock file",
            ));
        }
        Err(err) if err.kind() != ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&file)?;
    let failed = |err: io::Error| {
        io::Error::new(err.kind(), format!("cannot lock {}: {err}", path.display()))
    };
    let process = match lock.try_lock() {
        Ok(()) => None,
        // Android's shared storage has no file locks. The app is a single
        // process there, so excluding its other sessions is enough. Elsewhere
        // another process could be writing, so a missing lock is an error.
        Err(TryLockError::Error(err))
            if cfg!(target_os = "android") && err.kind() == ErrorKind::Unsupported =>
        {
            Some(ProcessLock::new(&file).map_err(failed)?)
        }
        Err(TryLockError::Error(err)) => return Err(failed(err)),
        Err(TryLockError::WouldBlock) => return Err(failed(ErrorKind::WouldBlock.into())),
    };
    Ok(Lock {
        _file: lock,
        _process: process,
    })
}

/// While holding the lock, stage the bytes and recheck for outside edits just
/// before rename. A failure syncing the directory can occur after publication.
pub(super) fn publish(
    path: &Path,
    parts: &[&[u8]],
    recheck: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let directory = path.parent().expect("save path has a directory");
    let mut temp = NamedTempFile::new_in(directory)?;
    for part in parts {
        temp.write_all(part)?;
    }
    temp.as_file().sync_all()?;
    #[cfg(all(debug_assertions, feature = "storage-simulation"))]
    PUBLISH_PROBE.get()(path, PublishStage::Staged)?;
    recheck()?;
    temp.persist(path).map_err(|e| e.error)?;
    #[cfg(any(unix, all(debug_assertions, feature = "storage-simulation")))]
    {
        let replaced = |err: io::Error| {
            io::Error::new(
                err.kind(),
                format!("file replaced but directory sync failed: {err}"),
            )
        };
        #[cfg(all(debug_assertions, feature = "storage-simulation"))]
        PUBLISH_PROBE.get()(path, PublishStage::Replaced).map_err(replaced)?;
        #[cfg(unix)]
        File::open(directory)
            .and_then(|dir| dir.sync_all())
            .map_err(replaced)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_has_one_owner_until_it_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("game.srm");
        let owner = lock(&save).unwrap();
        assert_eq!(lock(&save).unwrap_err().kind(), ErrorKind::WouldBlock);
        drop(owner);
        lock(&save).unwrap();
    }

    #[test]
    fn a_process_lock_excludes_other_names_for_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("game.srm.lock");
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(&file, []).unwrap();
        let owner = ProcessLock::new(&file).unwrap();
        let alias = dir.path().join("sub/../game.srm.lock");
        assert_eq!(
            ProcessLock::new(&alias).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        drop(owner);
        ProcessLock::new(&alias).unwrap();
    }
}
