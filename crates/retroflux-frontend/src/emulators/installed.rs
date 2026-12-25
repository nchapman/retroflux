//! The application installation is trusted, not the card's content tree.
use std::path::{Path, PathBuf};

use super::bundled_core;
use crate::Launch;
use retroflux_libretro::LibretroCore;

/// Installation supplied by the host, never by game metadata.
pub enum Installation<'a> {
    /// The OS extracts signed libraries here with a mandatory lib prefix.
    Package(&'a Path),
    BesideExecutable {
        executable: &'a Path,
        roms: &'a Path,
        extra: Option<&'a Mapping>,
    },
}

pub struct SelectedCore {
    path: PathBuf,
    extension: String,
}

impl SelectedCore {
    /// The host authorizes the load on the worker. Check the actual core
    /// before passing it any content.
    pub fn open_with(
        self,
        load: impl FnOnce(&Path) -> Result<LibretroCore, String>,
    ) -> Result<LibretroCore, String> {
        let core = load(&self.path)?;
        let info = core.system_info().map_err(|e| e.to_string())?;
        // The loader can select an advertised cartridge member from an archive.
        let extract =
            retroflux_libretro::is_archive_extension(&self.extension) && !info.block_extract;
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

impl Installation<'_> {
    pub fn resolve(&self, launch: &Launch) -> Result<SelectedCore, String> {
        self.select(&launch.game.system.id, &launch.game.path)
    }

    fn select(&self, system: &str, game: &Path) -> Result<SelectedCore, String> {
        let extension = game
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let path = match (self, bundled_core(system, &extension)) {
            (Self::Package(dir), Some(id)) => {
                let name = format!("lib{id}_libretro.so");
                let path = dir.join(&name);
                if !path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
                    return Err(format!("{name} is not packaged in this installation"));
                }
                path
            }
            (
                Self::BesideExecutable {
                    executable, roms, ..
                },
                Some(id),
            ) => installed(executable, roms, id)?,
            (
                Self::BesideExecutable {
                    extra: Some(mapping),
                    ..
                },
                None,
            ) if mapping.extensions.contains(&extension) => mapping.path.clone(),
            _ => return Err(format!("No core configured for {system} .{extension}")),
        };
        Ok(SelectedCore { path, extension })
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
    pub fn new(path: &Path, types: &str, roms: &Path) -> crate::AppResult<Self> {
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
    fn package_uses_only_known_ids_and_installed_libraries() {
        let dir = tempfile::tempdir().unwrap();
        let package = Installation::Package(dir.path());
        for (system, game, id) in [
            ("pulse", "demo.pulse", "pulse"),
            ("gb", "../../other.GB", "gb"),
            ("psx", "disc.bin", "psx"),
        ] {
            assert!(package.select(system, Path::new(game)).is_err());
            let path = dir.path().join(format!("libretroflux_{id}_libretro.so"));
            std::fs::write(&path, []).unwrap();
            assert_eq!(package.select(system, Path::new(game)).unwrap().path, path);
        }
        assert!(package.select("../../gb", Path::new("other.gb")).is_err());
        assert!(package.select("gb", Path::new("libother.so")).is_err());
    }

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
