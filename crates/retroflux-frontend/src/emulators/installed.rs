//! The application installation is trusted, not the card's content tree.
use std::path::{Path, PathBuf};

#[cfg(feature = "playback")]
use super::{SelectedCore, resolver::Format};
#[cfg(feature = "playback")]
use retroflux_libretro::{LibretroCore, SystemInfo};

#[cfg(feature = "playback")]
impl SelectedCore {
    /// The host authorizes the load on the worker. Check the actual core
    /// before passing it any content.
    pub(crate) fn open_with(
        self,
        load: impl FnOnce(&Path) -> Result<LibretroCore, String>,
    ) -> Result<LibretroCore, String> {
        let core = load(&self.path)?;
        let Some(format) = self.format else {
            return Ok(core);
        };
        let info = core.system_info().map_err(|e| e.to_string())?;
        format.check(&info)?;
        Ok(core)
    }
}

#[cfg(feature = "playback")]
impl Format {
    fn check(&self, info: &SystemInfo) -> Result<(), String> {
        let advertises = |extension: &str| {
            info.extensions
                .iter()
                .any(|ext| ext.eq_ignore_ascii_case(extension))
        };
        let extension = self.extension.as_str();
        if self.compressed {
            // A core that blocks extraction would receive the .zst itself.
            if info.block_extract && !advertises("zst") {
                return Err(format!("{} does not support .zst content", info.name));
            }
        } else if retroflux_libretro::is_archive_extension(extension) && !info.block_extract {
            // The loader can select an advertised cartridge member from an archive.
            return Ok(());
        }
        if !advertises(extension) {
            return Err(format!("{} does not advertise .{extension}", info.name));
        }
        Ok(())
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

    #[cfg(feature = "playback")]
    #[test]
    fn compressed_games_require_the_original_format_and_permission_to_extract() {
        let mut info = SystemInfo {
            name: "fixture".into(),
            version: "1".into(),
            api_version: 1,
            extensions: vec!["nes".into()],
            need_fullpath: false,
            block_extract: false,
        };
        let format = |extension: &str, compressed| Format {
            extension: extension.into(),
            compressed,
        };
        assert!(format("nes", true).check(&info).is_ok());
        assert!(format("gb", true).check(&info).is_err());
        assert!(format("zip", false).check(&info).is_ok());
        info.block_extract = true;
        assert!(format("nes", false).check(&info).is_ok());
        assert!(format("nes", true).check(&info).is_err());
        info.extensions.push("zst".into());
        assert!(format("nes", true).check(&info).is_ok());
    }

    #[test]
    fn explicit_mapping_accepts_shared_formats_but_not_arbitrary_files() {
        assert_eq!(extensions("GDI,chd,cdi").unwrap(), ["gdi", "chd", "cdi"]);
        for invalid in ["", "*", "zip,", ".cue", "../lib"] {
            assert!(extensions(invalid).is_err(), "{invalid}");
        }
    }
}
