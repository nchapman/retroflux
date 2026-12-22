//! The application installation is trusted, not the card's content tree.
use std::path::{Path, PathBuf};

use retroflux_frontend::Launch;
use retroflux_libretro::{LibretroCore, bundled_core};

use crate::{Profile, Storage};

pub struct Core {
    path: PathBuf,
    extension: String,
}

impl Core {
    /// Called on the worker thread, never on the SDL event thread.
    pub fn open(self) -> Result<LibretroCore, String> {
        #[allow(unsafe_code)]
        // SAFETY: Only fixed names in the trusted installation or an explicit
        // --trusted-core authorize libraries and their dependencies. They must
        // support coexistence and reinitialization on successive worker threads.
        // The host joins each worker before starting another session.
        let core = unsafe { LibretroCore::open_reusable(self.path) }.map_err(|e| e.to_string())?;
        let info = core.system_info().map_err(|e| e.to_string())?;
        // The loader can select an advertised cartridge member from a ZIP.
        let extract = self.extension == "zip" && !info.block_extract;
        if !extract
            && !info
                .extensions
                .iter()
                .any(|ext| ext.eq_ignore_ascii_case(&self.extension))
        {
            return Err(format!(
                "{} does not advertise .{}",
                info.name, self.extension
            ));
        }
        Ok(core)
    }
}

impl<D: Profile> Storage<D> {
    pub fn core(&self, launch: &Launch, extra: Option<&Mapping>) -> Result<Core, String> {
        let extension = launch
            .game
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let path = if let Some(id) = bundled_core(&launch.game.system.id, &extension) {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            installed(&exe, &self.roms, id)?
        } else if let Some(mapping) = extra.filter(|m| m.extensions.contains(&extension)) {
            mapping.path.clone()
        } else {
            return Err(format!("No core configured for .{extension}"));
        };
        Ok(Core { path, extension })
    }
}

fn installed(exe: &Path, roms: &Path, id: &str) -> Result<PathBuf, String> {
    let path = exe
        .with_file_name("Cores")
        .join(format!("{id}_libretro.so"));
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Cannot find {}: {e}", path.display()))?;
    if canonical != path
        || !path.is_file()
        || path.starts_with(roms.canonicalize().map_err(|e| e.to_string())?)
    {
        return Err(format!(
            "Expected a regular core outside ROMs: {}",
            path.display()
        ));
    }
    Ok(path)
}

/// Optional SDL2 command-line mapping for additional formats.
pub struct Mapping {
    path: PathBuf,
    extensions: Vec<String>,
}

impl Mapping {
    pub fn new(path: &Path, types: &str, roms: &Path) -> retroflux_frontend::AppResult<Self> {
        let path = path.canonicalize()?;
        if !path.is_file() || path.starts_with(roms.canonicalize()?) {
            return Err("--trusted-core must name a library outside ROMs".into());
        }
        Ok(Self {
            path,
            extensions: extensions(types)?,
        })
    }

    pub fn extensions(&self) -> impl Iterator<Item = &str> {
        self.extensions.iter().map(String::as_str)
    }
}

fn extensions(types: &str) -> Result<Vec<String>, String> {
    types
        .split(',')
        .map(|s| {
            let ext = s.to_ascii_lowercase();
            if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(format!("Invalid core extension: {s:?}"));
            }
            Ok(ext)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_cores_are_regular_files_beside_the_executable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let exe = root.join("host");
        let roms = root.join("ROMs");
        let cores = root.join("Cores");
        std::fs::create_dir(&roms).unwrap();
        std::fs::create_dir(&cores).unwrap();
        let id = bundled_core("pulse", "pulse").unwrap();
        let name = "retroflux_pulse_libretro.so";
        std::fs::write(roms.join(name), []).unwrap();
        assert!(installed(&exe, &roms, id).is_err());
        std::fs::write(cores.join(name), []).unwrap();
        assert_eq!(installed(&exe, &roms, id).unwrap(), cores.join(name));
        assert!(installed(&exe, &root, id).is_err());
        #[cfg(unix)]
        {
            std::fs::remove_file(cores.join(name)).unwrap();
            std::os::unix::fs::symlink(roms.join(name), cores.join(name)).unwrap();
            assert!(installed(&exe, &roms, id).is_err());
        }
    }

    #[test]
    fn explicit_mapping_accepts_shared_formats_but_not_arbitrary_files() {
        assert_eq!(extensions("GDI,chd,cdi").unwrap(), ["gdi", "chd", "cdi"]);
        for invalid in ["", "*", "zip,", ".cue", "../lib"] {
            assert!(extensions(invalid).is_err(), "{invalid}");
        }
    }
}
