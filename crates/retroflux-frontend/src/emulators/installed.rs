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
            if info.block_extract && !advertises("zst") && !stage_cartridge(info, extension) {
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

// ParaLLEl N64 2202200d, libretro/libretro.c:1822-27,4333-42 handles
// ZIP/7z itself but reads a loose cartridge verbatim. Unlike an archive,
// the library's single-file .zst wrapper is not part of that cartridge.
#[cfg(feature = "playback")]
fn stage_cartridge(info: &SystemInfo, extension: &str) -> bool {
    info.name == "ParaLLEl N64"
        && info.need_fullpath
        && info.block_extract
        && matches!(extension, "n64" | "v64" | "z64")
        && !info
            .extensions
            .iter()
            .any(|e| e.eq_ignore_ascii_case("zst"))
}

/// Keep the original name for the core and the original path for saves.
/// The worker owns the temporary file until after retro_unload_game.
#[cfg(feature = "playback")]
pub(crate) fn prepare_cartridge(
    info: &SystemInfo,
    path: &Path,
    scratch: &Path,
) -> std::io::Result<Option<(tempfile::TempDir, PathBuf)>> {
    use std::io::{Error, Write};

    if !retroflux_library::is_compressed(path) {
        return Ok(None);
    }
    let ext = retroflux_library::content_extension(path)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !stage_cartridge(info, &ext) {
        return Ok(None);
    }
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| Error::other("Expected a UTF-8 cartridge name"))?;
    let (_, bytes) = retroflux_libretro::read_archive_member_exact(path, name, 64 << 20)?;
    let dir = tempfile::tempdir_in(scratch)?;
    let output = dir.path().join(name);
    std::fs::File::create_new(&output)?.write_all(&bytes)?;
    Ok(Some((dir, output)))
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

    #[cfg(feature = "playback")]
    #[test]
    fn parallel_n64_accepts_wrapped_cartridges_but_not_other_compressed_files() {
        let info = SystemInfo {
            name: "ParaLLEl N64".into(),
            version: "1.0".into(),
            api_version: 1,
            extensions: vec!["z64".into(), "zip".into(), "ndd".into()],
            need_fullpath: true,
            block_extract: true,
        };
        let check = |ext: &str| {
            Format {
                extension: ext.into(),
                compressed: true,
            }
            .check(&info)
        };
        check("z64").unwrap();
        assert!(check("ndd").is_err());
        assert!(check("v64").is_err());

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Game.Z64.zst");
        // Single-segment Zstandard frame containing a raw four-byte block.
        let frame = b"\x28\xb5\x2f\xfd\x20\x04\x21\0\0test";
        std::fs::write(&path, frame).unwrap();
        let (guard, raw) = prepare_cartridge(&info, &path, root.path())
            .unwrap()
            .unwrap();
        assert_eq!(raw.file_name().unwrap(), "Game.Z64");
        assert_eq!(std::fs::read(&raw).unwrap(), b"test");
        drop(guard);
        assert!(!raw.exists());
        assert_eq!(std::fs::read(&path).unwrap(), frame);
        assert!(
            prepare_cartridge(&info, Path::new("Game.zip"), root.path())
                .unwrap()
                .is_none()
        );
        std::fs::write(&path, b"broken").unwrap();
        assert!(prepare_cartridge(&info, &path, root.path()).is_err());
    }

    #[test]
    fn explicit_mapping_accepts_shared_formats_but_not_arbitrary_files() {
        assert_eq!(extensions("GDI,chd,cdi").unwrap(), ["gdi", "chd", "cdi"]);
        for invalid in ["", "*", "zip,", ".cue", "../lib"] {
            assert!(extensions(invalid).is_err(), "{invalid}");
        }
    }
}
