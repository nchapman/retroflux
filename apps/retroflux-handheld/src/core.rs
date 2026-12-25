//! One explicitly authorized library. Never infer a library path from a game,
//! a directory name, or a file on the card.
use std::path::{Path, PathBuf};

use retroflux_frontend::{AppResult, Launch};
use retroflux_libretro::{GlesOutput, HardwareApi, LibretroCore};
use retroflux_native::{EXTENSIONS, Game};

pub struct Core {
    path: PathBuf,
    extensions: Vec<String>,
    output: Result<GlesOutput, String>,
}

impl Core {
    pub fn new(
        path: &Path,
        types: &str,
        roms: &Path,
        output: Result<GlesOutput, String>,
    ) -> AppResult<Self> {
        let path = path.canonicalize()?;
        if !path.is_file() || path.starts_with(roms.canonicalize()?) {
            return Err("--trusted-core must name a library outside Roms".into());
        }
        Ok(Self {
            path,
            extensions: extensions(types)?,
            output,
        })
    }

    pub fn extensions(&self) -> impl Iterator<Item = &str> {
        self.extensions.iter().map(String::as_str)
    }

    pub fn start(
        &self,
        launch: Launch,
        saves: &Path,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Game, String> {
        let extension = launch
            .game
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if EXTENSIONS.contains(&extension.as_str()) {
            return match &self.output {
                Ok(output) => Game::start_gles(launch, saves, wake, *output),
                Err(_) => Game::start(launch, saves, wake),
            };
        }
        if !self.extensions.contains(&extension) {
            return Err(format!("No core configured for .{extension}"));
        }
        let path = self.path.clone();
        // Only an external launch needs the trusted core's share group.
        let output = self.output.clone()?;
        Game::start_libretro(
            launch,
            saves,
            move || {
                #[allow(unsafe_code)]
                // SAFETY: Only an explicit --trusted-core authorizes this path,
                // its native dependencies and repeated initialization on successive
                // worker threads. The host joins each worker before the next start.
                let mut core =
                    unsafe { LibretroCore::open_reusable(path) }.map_err(|e| e.to_string())?;
                let info = core.system_info().map_err(|e| e.to_string())?;
                if !info
                    .extensions
                    .iter()
                    .any(|ext| ext.eq_ignore_ascii_case(&extension))
                {
                    return Err(format!("{} does not advertise .{extension}", info.name));
                }
                core.set_hardware_api(HardwareApi::SharedGles(output));
                Ok(core)
            },
            wake,
        )
    }
}

fn extensions(types: &str) -> Result<Vec<String>, String> {
    types
        .split(',')
        .map(|s| {
            let ext = s.to_ascii_lowercase();
            if ext.is_empty()
                || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
                || EXTENSIONS.contains(&ext.as_str())
            {
                return Err(format!("Invalid or reserved core extension: {s:?}"));
            }
            Ok(ext)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_sharing_does_not_prevent_configuring_the_native_library() {
        let temp = tempfile::tempdir().unwrap();
        let roms = temp.path().join("roms");
        std::fs::create_dir(&roms).unwrap();
        let library = temp.path().join("core.so");
        std::fs::write(&library, []).unwrap();
        let core = super::Core::new(&library, "diag", &roms, Err("no EGL".into())).unwrap();
        assert_eq!(core.extensions().collect::<Vec<_>>(), ["diag"]);
    }

    #[test]
    fn explicit_mapping_cannot_replace_native_cores_or_match_arbitrary_files() {
        assert_eq!(extensions("GDI,cdi").unwrap(), ["gdi", "cdi"]);
        for ext in EXTENSIONS {
            assert!(extensions(&ext.to_ascii_uppercase()).is_err(), "{ext}");
        }
        for ext in ["gba", "nes", "sfc", "smc", "chd", "cue", "md", "gg"] {
            assert_eq!(extensions(ext).is_ok(), !EXTENSIONS.contains(&ext), "{ext}");
        }
        for invalid in ["", "*", "zip,", "GBC", "pulse", "chd,gb", ".cue", "../lib"] {
            assert!(extensions(invalid).is_err(), "{invalid}");
        }
    }
}
