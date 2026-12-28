//! Names for single files compressed as `Game.nes.zst`. Unlike ZIP and 7z, the
//! container names its content, so discovery and emulator selection can use the
//! original format without opening the file. ES-DE has no equivalent.

use std::ffi::OsStr;
use std::path::Path;

// The loader supplies one file. These need companions or a second extraction.
const NOT_STANDALONE: &[&str] = &[
    "zip", "7z", "zst", "cue", "gdi", "m3u", "ccd", "mds", "toc", "lst",
];

/// The original filename, if this names a compressed standalone game.
pub(crate) fn original_name(path: &Path) -> Option<&Path> {
    if !path.extension()?.eq_ignore_ascii_case("zst") {
        return None;
    }
    let name = Path::new(path.file_stem()?);
    let extension = name.extension()?;
    (!NOT_STANDALONE
        .iter()
        .any(|ext| extension.eq_ignore_ascii_case(ext)))
    .then_some(name)
}

/// Whether a game must be decompressed from `.zst` before a core can read it.
pub fn is_compressed(path: &Path) -> bool {
    original_name(path).is_some()
}

/// The game's own extension: `nes` for both `Game.nes` and `Game.nes.zst`.
pub fn content_extension(path: &Path) -> Option<&str> {
    original_name(path).unwrap_or(path).extension()?.to_str()
}

/// The name without its extensions: `Game` for both `Game.nes` and `Game.nes.zst`.
pub fn content_stem(path: &Path) -> Option<&OsStr> {
    original_name(path).unwrap_or(path).file_stem()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_describe_the_original_game() {
        for (path, extension, stem) in [
            ("gb/Game.gb", Some("gb"), "Game"),
            ("gb/Game v1.1.GB.ZST", Some("GB"), "Game v1.1"),
            ("gb/Game.zip", Some("zip"), "Game"),
            ("gb/Game.zst", Some("zst"), "Game"),
            ("gb/Game", None, "Game"),
        ] {
            let path = Path::new(path);
            assert_eq!(content_extension(path), extension, "{path:?}");
            assert_eq!(content_stem(path).unwrap(), stem, "{path:?}");
        }
    }

    #[test]
    fn nested_archives_and_multi_file_formats_are_not_standalone() {
        for name in [
            "Game.zip.zst",
            "Game.zst.zst",
            "Disc.CUE.zst",
            "Set.m3u.zst",
            "Disc.toc.zst",
        ] {
            assert!(!is_compressed(Path::new(name)), "{name}");
            assert_eq!(content_extension(Path::new(name)), Some("zst"));
        }
    }
}
