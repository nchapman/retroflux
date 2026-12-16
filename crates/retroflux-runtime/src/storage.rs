//! Atomic publication in a trusted local save directory.

use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::path::Path;

use tempfile::NamedTempFile;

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
    temp.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    Ok(())
}
