//! RetroArch 4e43908, libretro-common/vfs/vfs_implementation.c:4155,4845:
//! handle-based file identities and MoveFileExW. Catalog publication additionally
//! needs write-through and an exclusive create mode.

use std::path::{Path, PathBuf};
use std::{fs, io};
use tempfile::NamedTempFile;

// Preserve the byte layout of existing Unix catalog identities. Remounts that
// change these IDs require explicit recovery.
#[cfg(unix)]
pub(super) fn identity(path: &Path) -> io::Result<Vec<u8>> {
    use std::os::unix::fs::MetadataExt;
    let info = path.symlink_metadata()?;
    if !info.is_dir() || info.ino() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a stable library directory",
        ));
    }
    let mut id = info.dev().to_le_bytes().to_vec();
    id.extend(info.ino().to_le_bytes());
    id.extend(path.as_os_str().as_encoded_bytes());
    Ok(id)
}

#[cfg(windows)]
fn directory_info(path: &Path) -> io::Result<winapi_util::file::Information> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let dir = fs::File::options()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = winapi_util::file::information(&dir)?;
    let attributes = info.file_attributes();
    if attributes & u64::from(FILE_ATTRIBUTE_DIRECTORY) == 0
        || attributes & u64::from(FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || info.file_index() == 0
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a stable library directory",
        ));
    }
    Ok(info)
}

// Unix working catalogs historically follow root symlinks. On Windows inspect
// the supplied directory itself before canonicalization can hide a junction.
#[cfg(not(windows))]
pub(super) fn storage_root(path: &Path) -> io::Result<(PathBuf, Vec<u8>)> {
    let path = path.canonicalize()?;
    let id = identity(&path)?;
    Ok((path, id))
}

#[cfg(windows)]
pub(super) fn storage_root(path: &Path) -> io::Result<(PathBuf, Vec<u8>)> {
    let info = directory_info(path)?;
    let path = path.canonicalize()?;
    let mut id = info.volume_serial_number().to_le_bytes().to_vec();
    id.extend(info.file_index().to_le_bytes());
    id.extend(path.as_os_str().as_encoded_bytes());
    Ok((path, id))
}

#[cfg(windows)]
pub(super) fn identity(path: &Path) -> io::Result<Vec<u8>> {
    storage_root(path).map(|(_, id)| id)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn identity(_: &Path) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(windows))]
pub(super) fn sync_directory(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

#[cfg(windows)]
pub(super) fn sync_directory(dir: &Path) -> io::Result<()> {
    // Windows has no unprivileged directory fsync. Validate the directory;
    // durability of published files comes from file sync + write-through rename.
    directory_info(dir).map(|_| ())
}

pub(super) fn sync_existing(path: &Path) -> io::Result<()> {
    // FlushFileBuffers requires write access; never create or truncate here.
    fs::File::options()
        .read(true)
        .write(cfg!(windows))
        .open(path)?
        .sync_all()
}

#[cfg(not(windows))]
pub(super) fn persist(temp: NamedTempFile, path: &Path, replace: bool) -> io::Result<()> {
    if replace {
        temp.persist(path)?;
        return Ok(());
    }
    let Err(failed) = temp.persist_noclobber(path) else {
        return Ok(());
    };
    // Shared storage on some Android versions has neither an exclusive rename
    // nor hard links: AOSP android14-release, MediaProvider FuseDaemon.cpp.
    // Checking first leaves the same small race as updating an existing list.
    if cfg!(target_os = "android")
        && matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
    {
        failed.file.persist(path)?;
        return Ok(());
    }
    Err(failed.error)
}

#[cfg(windows)]
pub(super) fn persist(temp: NamedTempFile, path: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
        if units.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        units.push(0);
        Ok(units)
    }

    let source = wide(temp.path())?;
    let destination = wide(path)?;
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if replace {
        flags |= MOVEFILE_REPLACE_EXISTING;
    }
    // tempfile's persist clears FILE_ATTRIBUTE_TEMPORARY but doesn't request
    // write-through. keep performs the same attribute change before our move.
    let (_file, original) = temp.keep()?;
    #[allow(unsafe_code)]
    // SAFETY: Both buffers are NUL-terminated UTF-16, live for the synchronous
    // call, and contain no embedded NULs. MoveFileExW retains neither pointer.
    let moved = unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), flags) };
    if moved == 0 {
        let error = io::Error::last_os_error();
        let _ = fs::remove_file(original);
        return Err(error);
    }
    Ok(())
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn identity_binds_directory_and_location() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("library");
        let moved = root.path().join("moved");
        fs::create_dir(&dir)?;
        let id = identity(&dir)?;
        assert_eq!(identity(&dir)?, id);
        fs::rename(&dir, &moved)?;
        assert_ne!(identity(&moved)?, id);
        fs::create_dir(&dir)?;
        assert_ne!(identity(&dir)?, id);
        let file = NamedTempFile::new_in(root.path())?;
        assert_eq!(
            identity(file.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        Ok(())
    }

    #[test]
    fn directory_links_are_not_identities() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let link = root.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.path(), &link)?;
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_dir(root.path(), &link) {
            // Creating symlinks can require developer mode or elevation.
            if error.raw_os_error() == Some(1314) {
                return Ok(());
            }
            return Err(error);
        }
        assert_eq!(
            identity(&link).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        #[cfg(unix)]
        assert_eq!(storage_root(&link)?, storage_root(root.path())?);
        Ok(())
    }

    #[test]
    fn publication_is_exclusive_unless_replacing() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("ゲーム.xml");
        let prepare = |bytes: &[u8]| -> io::Result<NamedTempFile> {
            let mut file = NamedTempFile::new_in(dir.path())?;
            file.write_all(bytes)?;
            file.as_file().sync_all()?;
            Ok(file)
        };
        assert_eq!(
            sync_existing(&path).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        persist(prepare(b"first")?, &path, false)?;
        let conflict = prepare(b"conflict")?;
        let temp_path = conflict.path().to_owned();
        let error = persist(conflict, &path, false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(!temp_path.try_exists()?);
        assert_eq!(fs::read(&path)?, b"first");
        persist(prepare(b"new")?, &path, true)?;
        sync_existing(&path)?;
        sync_directory(dir.path())?;
        assert_eq!(fs::read(&path)?, b"new");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_TEMPORARY;
            let attributes = fs::metadata(&path)?.file_attributes();
            assert_eq!(attributes & FILE_ATTRIBUTE_TEMPORARY, 0);
        }
        Ok(())
    }

    #[test]
    fn embedded_nul_cannot_redirect_replacement() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("existing");
        fs::write(&path, b"original")?;
        let temp = NamedTempFile::new_in(dir.path())?;
        let invalid = dir.path().join("existing\0suffix");
        let error = persist(temp, &invalid, true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(path)?, b"original");
        Ok(())
    }
}
