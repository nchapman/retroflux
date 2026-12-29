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
        // Android's shared storage and some network folders have no file
        // locks. Exclude this process's other sessions. Rechecking a save just
        // before replacing it still catches another program's changes.
        Err(TryLockError::Error(err)) if err.kind() == ErrorKind::Unsupported => {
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
/// before rename. Once renamed the file is published: callers compare against
/// it from then on, so failing to sync the directory is only a warning.
pub(super) fn publish(
    path: &Path,
    parts: &[&[u8]],
    recheck: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let directory = path.parent().expect("save path has a directory");
    let temp = stage(directory, parts)?;
    #[cfg(all(debug_assertions, feature = "storage-simulation"))]
    PUBLISH_PROBE.get()(path, PublishStage::Staged)?;
    recheck()?;
    temp.persist(path).map_err(|e| e.error)?;
    #[cfg(any(unix, all(debug_assertions, feature = "storage-simulation")))]
    {
        #[cfg(all(debug_assertions, feature = "storage-simulation"))]
        let synced = PUBLISH_PROBE.get()(path, PublishStage::Replaced);
        #[cfg(not(all(debug_assertions, feature = "storage-simulation")))]
        let synced = io::Result::Ok(());
        #[cfg(unix)]
        let synced = synced.and_then(|()| sync(&File::open(directory)?));
        if let Err(err) = synced {
            let folder = directory.display();
            retroflux_core::log!(
                "warning: a power cut could undo the last save in {folder}: {err}"
            );
        }
    }
    Ok(())
}

/// Write bytes that couldn't be saved normally to a new file, never replacing
/// one. Returns its path.
pub(super) fn rescue(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let directory = path.parent().expect("rescue path has a directory");
    let temp = stage(directory, &[bytes])?;
    for attempt in 1..100 {
        let mut target = path.to_owned();
        target.add_extension(match attempt {
            1 => "recovered".into(),
            _ => format!("recovered{attempt}"),
        });
        // An exclusive rename isn't available on Android's shared storage.
        // The save's lock already keeps other sessions away from this name.
        if let Err(err) = target.symlink_metadata()
            && err.kind() == ErrorKind::NotFound
        {
            temp.persist(&target).map_err(|e| e.error)?;
            return Ok(target);
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Write a synced temporary file. Give it ordinary permissions: `tempfile`
/// keeps files private, which can hide saves from other accounts and programs.
fn stage(directory: &Path, parts: &[&[u8]]) -> io::Result<NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    let permissions = std::os::unix::fs::PermissionsExt::from_mode(0o666);
    #[cfg(unix)]
    builder.permissions(permissions);
    let mut temp = builder.tempfile_in(directory)?;
    for part in parts {
        temp.write_all(part)?;
    }
    sync(temp.as_file())?;
    Ok(temp)
}

/// Some storage, such as network folders, can't sync. That must not stop a
/// save which was otherwise written.
fn sync(file: &File) -> io::Result<()> {
    let unsupported =
        |err: &io::Error| matches!(err.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput);
    let result = file.sync_all();
    // Apple's sync_all asks the drive to flush its cache, which few network
    // drives can do. Fall back to handing the data to the drive.
    #[cfg(target_vendor = "apple")]
    let result = result.or_else(|_| rustix::fs::fsync(file).map_err(io::Error::from));
    match result {
        Err(err) if unsupported(&err) => Ok(()),
        other => other,
    }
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
