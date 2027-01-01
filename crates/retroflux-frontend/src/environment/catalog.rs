//! Catalog policy is independent of installed cores and executable trust.
use std::path::Path;

use crate::menu::Menu;

/// What confirming a game may do, not a prediction that a core exists.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    BrowseOnly,
    RequestLaunch,
}

pub struct Policy<'a> {
    pub(crate) mode: Mode,
    pub(crate) extensions: Vec<&'a str>,
}

impl<'a> Policy<'a> {
    pub fn new(mode: Mode, extra: impl IntoIterator<Item = &'a str>) -> Self {
        let mut extensions = EXTENSIONS.to_vec();
        #[cfg(feature = "playback")]
        extensions.extend(crate::emulators::bundled_extensions());
        extensions.extend(extra);
        extensions.sort_unstable();
        extensions.dedup();
        Self { mode, extensions }
    }

    /// Use the identical filter for index maintenance and menu navigation.
    pub fn extensions(&self) -> &[&'a str] {
        &self.extensions
    }

    /// Games directly under ROMs belong to no system and aren't listed.
    pub(crate) fn remind_loose_games(&self, roms: &Path, menu: &mut Menu) {
        if loose_games(roms, &self.extensions) {
            let name = roms.file_name().unwrap_or_default().to_string_lossy();
            menu.library_notice(format!(
                "Move loose games into system folders like {name}/gb/ or {name}/snes/."
            ));
        }
    }
}

// Check immediate regular files only; never descend into a legacy tree or follow links.
fn loose_games(dir: &Path, extensions: &[&str]) -> bool {
    if !dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return false;
    }
    let Ok(entries) = dir.read_dir() else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        !name.as_encoded_bytes().starts_with(b".")
            && retroflux_library::content_extension(Path::new(&name)).is_some_and(|ext| {
                extensions
                    .iter()
                    .any(|candidate| ext.eq_ignore_ascii_case(candidate))
            })
            && entry.file_type().is_ok_and(|kind| kind.is_file())
    })
}

// RetroArch 69a4f0e menu_cbs_deferred_push.c:504–519 can filter by a
// selected core. We browse before selection: `*` enables the registry's
// per-system formats; literal extensions also work in custom folders.
pub(crate) const EXTENSIONS: &[&str] = &[
    "*", "gb", "gbc", "gba", "nes", "fds", "sfc", "smc", "n64", "v64", "z64", "md", "gen", "sms",
    "gg", "pce", "ws", "wsc", "ngp", "ngc", "neo", "cue", "gdi", "chd", "iso", "pbp", "m3u", "zip",
    "7z", "pulse",
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io};

    #[test]
    fn loose_games_ignore_unrelated_files_hidden_files_and_subdirectories() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        fs::write(dir.join("notes.txt"), [])?;
        fs::write(dir.join("._game.gb"), [])?;
        fs::create_dir(dir.join("folder.gb"))?;
        fs::write(dir.join("folder.gb/game.gb"), [])?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("folder.gb/game.gb"), dir.join("link.gb"))?;
        assert!(!loose_games(dir, &["gb"]));
        for name in ["game.GB", "game.gb.zst"] {
            let path = dir.join(name);
            fs::write(&path, [])?;
            assert!(loose_games(dir, &["gb"]), "{name}");
            fs::remove_file(path)?;
        }
        Ok(())
    }
}
