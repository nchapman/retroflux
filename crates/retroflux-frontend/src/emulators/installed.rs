//! The application installation is trusted, not the card's content tree.
use std::path::{Path, PathBuf};

#[cfg(feature = "playback")]
use super::SelectedCore;
#[cfg(feature = "playback")]
use retroflux_libretro::LibretroCore;

#[cfg(feature = "playback")]
impl SelectedCore {
    /// The host authorizes the load on the worker. Check the actual core
    /// before passing it any content.
    pub(crate) fn open_with(
        self,
        load: impl FnOnce(&Path) -> Result<LibretroCore, String>,
    ) -> Result<LibretroCore, String> {
        let core = load(&self.path)?;
        let Some(extension) = self.extension else {
            return Ok(core);
        };
        let info = core.system_info().map_err(|e| e.to_string())?;
        // The loader can select an advertised cartridge member from an archive.
        let extract = retroflux_libretro::is_archive_extension(&extension) && !info.block_extract;
        if !extract
            && !info
                .extensions
                .iter()
                .any(|ext| ext.eq_ignore_ascii_case(&extension))
        {
            return Err(format!("{} does not advertise .{}", info.name, extension));
        }
        Ok(core)
    }
}

/// Optional, explicitly authorized mapping for additional formats.
#[derive(Clone)]
pub struct Mapping {
    pub(super) path: PathBuf,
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
    fn explicit_mapping_accepts_shared_formats_but_not_arbitrary_files() {
        assert_eq!(extensions("GDI,chd,cdi").unwrap(), ["gdi", "chd", "cdi"]);
        for invalid in ["", "*", "zip,", ".cue", "../lib"] {
            assert!(extensions(invalid).is_err(), "{invalid}");
        }
    }
}
