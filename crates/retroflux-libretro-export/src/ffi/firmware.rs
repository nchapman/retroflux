use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::ptr;

use retroflux_sdk::{CoreError, Emulator, FirmwareRequirement, Load, NativeSession};

use super::{Callbacks, Game};
use crate::sys;

impl Callbacks {
    pub(super) fn load_session<E: Emulator>(
        &self,
        content: Game<'_>,
        choices: &[(&str, &str)],
    ) -> Option<NativeSession<E>> {
        let (load, path) = match &content {
            Game::Memory(content, path) => (Load::content(*content), path.as_deref()),
            Game::Path(path) => (Load::path(path), Some(path.as_path())),
            Game::Subsystem(id, inputs) => (Load::subsystem(*id, inputs), None),
        };
        let files = if E::FIRMWARE.is_empty() {
            Vec::new()
        } else {
            self.resolve(E::FIRMWARE, path.and_then(content_directory))
                .inspect_err(|error| self.report(&error.to_string()))
                .ok()?
        };
        let borrowed: Vec<_> = files
            .iter()
            .map(|(name, bytes)| (*name, bytes.as_slice()))
            .collect();
        // Never log an arbitrary core error: it may contain private content.
        let session = NativeSession::load(load.options(choices).firmware(&borrowed));
        if session.is_err() {
            self.report("machine or firmware validation failed");
        }
        session.ok()
    }

    fn resolve(
        &self,
        requirements: &[FirmwareRequirement],
        beside: Option<&Path>,
    ) -> Result<Vec<(&'static str, Vec<u8>)>, CoreError> {
        FirmwareRequirement::validate_all(requirements)?;
        let directory = self.system_directory()?;
        let mut files = Vec::new();
        for file in requirements {
            let local = beside.filter(|_| file.beside_content);
            let mut bytes = None;
            for root in local.into_iter().chain(directory.as_deref()) {
                bytes = read_file(root, file)
                    .map_err(|error| format!("firmware {}: {error}", file.name))?;
                if bytes.is_some() {
                    break;
                }
            }
            if let Some(bytes) = bytes {
                files.push((file.name, bytes));
            } else if file.required {
                let reason = if directory.is_some() {
                    "file not found"
                } else {
                    "no frontend system directory"
                };
                return Err(format!("missing required firmware {}: {reason}", file.name).into());
            }
        }
        Ok(files)
    }

    fn system_directory(&self) -> Result<Option<PathBuf>, CoreError> {
        let Some(env) = self.environment else {
            return Ok(None);
        };
        let mut path = ptr::null::<std::ffi::c_char>();
        // SAFETY: GET_SYSTEM_DIRECTORY writes one borrowed C string pointer.
        let supported = unsafe {
            env(
                sys::RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY,
                ptr::from_mut(&mut path).cast(),
            )
        };
        if !supported || path.is_null() {
            return Ok(None);
        }
        // SAFETY: the frontend guarantees a live string until the next query.
        let path = unsafe { CStr::from_ptr(path) };
        if path.is_empty() {
            return Ok(None);
        }
        let root = PathBuf::from(
            path.to_str()
                .map_err(|_| "invalid firmware system directory encoding")?,
        );
        if !root.is_absolute() {
            return Err("firmware system directory must be absolute".into());
        }
        Ok(Some(root))
    }

    pub(super) fn report(&self, message: &str) {
        if let Some(env) = self.environment {
            let mut logger = sys::retro_log_callback { log: None };
            // SAFETY: GET_LOG_INTERFACE fills the callback structure synchronously.
            let supported = unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_GET_LOG_INTERFACE,
                    ptr::from_mut(&mut logger).cast(),
                )
            };
            if supported
                && let Some(log) = logger.log
                && let Ok(text) = CString::new(message)
            {
                // SAFETY: static format with one matching live string argument.
                unsafe { log(sys::RETRO_LOG_ERROR, c"%s\n".as_ptr(), text.as_ptr()) };
                return;
            }
        }
        eprintln!("{message}");
    }
}

// A byte load may carry only a display name. Never resolve it against the
// working directory or follow parent traversal in a frontend-provided hint.
fn content_directory(path: &Path) -> Option<&Path> {
    // Path::parent normalizes trailing separators and `/.` away.
    let leaf = path.to_str()?.rsplit(std::path::is_separator).next()?;
    if !path.is_absolute()
        || path.components().any(|part| part == Component::ParentDir)
        || matches!(leaf, "" | ".")
    {
        return None;
    }
    path.parent()
}

fn read_file(root: &Path, file: &FirmwareRequirement) -> io::Result<Option<Vec<u8>>> {
    let path = root.join(file.name);
    let before = match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !before.is_file() {
        return Err(io::Error::other(
            "expected a regular file, not a link or special file",
        ));
    }
    // A successful lookup need not mean the spelling matched on a case-insensitive volume.
    let mut exact = false;
    for entry in fs::read_dir(root)? {
        if entry?.file_name() == file.name {
            exact = true;
            break;
        }
    }
    if !exact {
        return Err(io::Error::other("filename does not match exactly"));
    }
    let mut input = File::open(path)?;
    let metadata = input.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (metadata.dev(), metadata.ino()) {
            return Err(io::Error::other("file changed during load"));
        }
    }
    if !metadata.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    file.check_size(metadata.len()).map_err(io::Error::other)?;
    let size = usize::try_from(metadata.len()).map_err(io::Error::other)?;
    // Bound the read even if the file grows after stat.
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(io::Error::other)?;
    bytes.resize(size, 0);
    input.read_exact(&mut bytes)?;
    if input.read(&mut [0])? != 0 {
        return Err(io::Error::other("file grew during load"));
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_system_directory_only_allows_optional_absence() {
        let callbacks = Callbacks::default();
        let mut file = FirmwareRequirement::optional("boot.bin", 2);
        assert!(callbacks.resolve(&[file], None).unwrap().is_empty());
        file.required = true;
        let error = callbacks.resolve(&[file], None).unwrap_err();
        assert_eq!(
            error.to_string(),
            "missing required firmware boot.bin: no frontend system directory"
        );
    }
}
