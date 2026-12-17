//! Atomic publication in a trusted local save directory.

use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::path::Path;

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

/// Lock a persistent sibling: replacing the destination must not drop the lock.
pub(super) fn lock(path: &Path) -> io::Result<File> {
    let mut sibling = path.to_owned();
    sibling.add_extension("lock");
    match sibling.symlink_metadata() {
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
        .open(sibling)?;
    lock.try_lock()
        .map_err(|err| io::Error::other(format!("cannot lock {}: {err}", path.display())))?;
    Ok(lock)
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
    recheck()?;
    #[cfg(all(debug_assertions, feature = "storage-simulation"))]
    PUBLISH_PROBE.get()(path, PublishStage::Staged)?;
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
