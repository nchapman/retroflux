//! The one folder that holds a player's games, saves and BIOS files: what to do
//! with a picked folder, and how the choice survives a restart.
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Root, catalog, directory_exists};
use crate::emulators::{InstalledCores, Resolver, plays, system_folders};
use crate::menu::Menu;
use crate::{AppResult, Library};

const FILE: &str = "library.toml";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Location {
    pub folder: PathBuf,
}

/// What to do with a folder that the player picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Picked {
    /// It is a Retroflux folder, or is right next to or inside one.
    Library(PathBuf),
    /// It is empty or named for us, so it can be filled in.
    Fill(PathBuf),
    /// It holds something else. Ours goes inside, leaving the rest alone.
    Inside(PathBuf),
    /// It holds games sorted by system. A Retroflux folder doesn't belong there.
    Games,
}

/// Every check that can fail has passed. Building the menu starts its workers.
pub(crate) struct Opened {
    root: Root,
    library: Library,
    resolver: Resolver,
}

const NAME: &str = "Retroflux";

fn named(folder: &Path, name: &str) -> bool {
    folder
        .file_name()
        .is_some_and(|found| found.eq_ignore_ascii_case(name))
}

/// Whether a folder has a ROMs folder, however its name is written.
pub(crate) fn has_roms(folder: &Path) -> AppResult<bool> {
    if !folder.try_exists()? {
        return Ok(false);
    }
    Ok(directory_exists(&Root::open(folder)?.child("ROMs")?)?)
}

/// A ROMs folder alone isn't enough: Documents or a drive can have one without
/// being a library, and must not fill up with our other folders.
fn is_library(folder: &Path) -> AppResult<bool> {
    let root = Root::open(folder)?;
    if !directory_exists(&root.child("ROMs")?)? {
        return Ok(false);
    }
    if named(root.path(), NAME) {
        return Ok(true);
    }
    for name in [".retroflux", "BIOS", "Saves", "States"] {
        if directory_exists(&root.child(name)?)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `storage` is the top of the player's own storage, which is never a library.
pub(crate) fn inspect(folder: &Path, storage: Option<&Path>) -> AppResult<Picked> {
    let root = Root::open(folder)?;
    let folder = root.path().to_owned();
    let storage = storage.and_then(|storage| storage.canonicalize().ok());
    let is_top = |folder: &Path| storage.as_deref() == Some(folder);
    if !is_top(&folder) && is_library(&folder)? {
        return Ok(Picked::Library(folder));
    }
    let inside = root.child(NAME)?;
    if inside.symlink_metadata().is_ok_and(|found| !found.is_dir()) {
        return Err(
            "Something else there is already called Retroflux. Choose another folder.".into(),
        );
    }
    if directory_exists(&inside)? && is_library(&inside)? {
        return Ok(Picked::Library(inside));
    }
    if is_top(&folder) {
        return Ok(Picked::Inside(inside));
    }
    if named(&folder, "ROMs")
        && let Some(parent) = folder.parent()
        && !is_top(parent)
        && is_library(parent).unwrap_or(false)
    {
        return Ok(Picked::Library(parent.to_owned()));
    }
    if named(&folder, NAME) || empty(&folder)? {
        return Ok(Picked::Fill(folder));
    }
    let system = |name: &std::ffi::OsStr| name.to_str().is_some_and(plays);
    let mut games = folder.file_name().is_some_and(system);
    for entry in fs::read_dir(&folder)? {
        let entry = entry?;
        games |= entry.file_type()?.is_dir() && system(&entry.file_name());
    }
    Ok(if games {
        Picked::Games
    } else {
        Picked::Inside(inside)
    })
}

/// Whether a folder looks empty to the player, or doesn't exist yet. Finder
/// leaves a hidden file in folders it has shown.
fn empty(folder: &Path) -> io::Result<bool> {
    match fs::read_dir(folder) {
        Ok(mut entries) => {
            Ok(entries.all(|entry| entry.is_ok_and(|entry| entry.file_name() == ".DS_Store")))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

/// Like ES-DE 0b2897d (SystemData.cpp::createSystemDirectories), make a folder
/// per system with a note about what goes in it, and list them all in one file.
fn add_systems(roms: &Path) -> AppResult<()> {
    let mut index = String::new();
    for system in system_folders() {
        let folder = roms.join(system.id);
        fs::create_dir(&folder)?;
        let extensions: Vec<_> = system.extensions.iter().map(|e| format!(".{e}")).collect();
        fs::write(
            folder.join("systeminfo.txt"),
            format!(
                "System name:\n{}\n\nFull system name:\n{}\n\nSupported file extensions:\n{}\n",
                system.id,
                system.name,
                extensions.join(" ")
            ),
        )?;
        index += &format!("{}: {}\n", system.id, system.name);
    }
    fs::write(roms.join("systems.txt"), index)?;
    Ok(())
}

impl Location {
    pub fn load(data: &Path) -> AppResult<Option<Self>> {
        let path = data.join(FILE);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", path.display()).into()),
        };
        Ok(Some(
            toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?,
        ))
    }

    pub fn save(&self, data: &Path) -> AppResult<()> {
        let text = toml::to_string(self)?;
        fs::create_dir_all(data)?;
        let mut file = tempfile::NamedTempFile::new_in(data)?;
        file.write_all(text.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(data.join(FILE))?;
        Ok(())
    }

    /// Add whatever is missing and prove that saves can be written. Existing
    /// files are never replaced, and only an empty ROMs folder gets system
    /// folders. Returns whether it was empty, so games are still to come.
    pub fn create(&self) -> AppResult<bool> {
        // Android's gallery would otherwise fill up with box art. Mark only a
        // folder that's ours: in one that already holds a player's files, this
        // would also hide their photos.
        if cfg!(target_os = "android") && empty(&self.folder)? {
            fs::create_dir_all(&self.folder)?;
            fs::write(self.folder.join(".nomedia"), [])?;
        }
        fs::create_dir_all(&self.folder)?;
        let root = Root::open(&self.folder)?;
        for name in ["BIOS", "Saves", "States"] {
            let path = root.child(name)?;
            if !directory_exists(&path)? {
                fs::create_dir(path)?;
            }
        }
        root.save_folders()?
            .check()
            .map_err(|error| format!("Can't write to {}: {error}", root.path().display()))?;
        let roms = root.child("ROMs")?;
        let new = !directory_exists(&roms)? || empty(&roms)?;
        if new {
            fs::create_dir_all(&roms)?;
            add_systems(&roms)?;
        }
        Ok(new)
    }

    /// Open without creating anything, so a missing card or drive is reported
    /// instead of being replaced by an empty library at its mount point.
    pub fn open(&self, cores: &InstalledCores) -> AppResult<Opened> {
        let root = Root::open(&self.folder)?;
        let library = root.library()?;
        let resolver = Resolver::installed(cores, &root)?;
        Ok(Opened {
            root,
            library,
            resolver,
        })
    }
}

impl Opened {
    /// Keep browsing history and preferences in the app's own storage.
    pub fn menu(self, data: &Path) -> Menu {
        let policy = catalog::Policy::new(catalog::Mode::RequestLaunch, []);
        let roms = self.library.root.clone();
        let mut menu = Menu::catalog(self.library, data.to_owned(), &policy);
        policy.remind_loose_games(&roms, &mut menu);
        menu.set_resolver(self.resolver);
        if let Err(error) = self
            .root
            .theme_dirs()
            .and_then(|(theme, themes)| menu.load_themes(&theme, &themes, None, None))
        {
            retroflux_core::log!("Could not load themes: {error}");
        }
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cores(dir: &Path, ids: &[&str]) -> InstalledCores {
        let cores = dir.canonicalize().unwrap().join("installed");
        fs::create_dir_all(&cores).unwrap();
        for id in ids {
            fs::write(cores.join(format!("lib{id}_libretro.so")), []).unwrap();
        }
        InstalledCores::Package(cores)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_picked_folder_leads_to_one_retroflux_folder() {
        use Picked::*;
        let temp = tempfile::tempdir().unwrap();
        let top = temp.path().canonicalize().unwrap();
        for folder in [
            "ROMs/gb",
            "BIOS",
            "Emulation/roms/gb",
            "Emulation/bios",
            "Made/Retroflux/ROMs",
            "Mine/ROMs/gb",
            "Mine/.retroflux",
            "Empty",
            "snes",
            "Started/Retroflux/Notes",
            "Documents/ROMs/gb",
            "Games/SNES",
            "gb/Homebrew",
            "Desktop/Photos",
            "Home/Desktop",
            "Home/Android",
            "Code/retroflux/src",
            "Old/retroflux/roms",
            "Loose/Retroflux/snes",
            "Emulation2/roms/nes",
            "Emulation2/Saves",
            "Finder",
        ] {
            fs::create_dir_all(top.join(folder)).unwrap();
        }
        fs::write(top.join("Finder/.DS_Store"), []).unwrap();
        for (picked, expected) in [
            ("Emulation", Library(top.join("Emulation"))),
            ("Made/Retroflux", Library(top.join("Made/Retroflux"))),
            ("Made", Library(top.join("Made/Retroflux"))),
            ("Mine/ROMs", Library(top.join("Mine"))),
            ("Empty", Fill(top.join("Empty"))),
            ("snes", Fill(top.join("snes"))),
            ("Started/Retroflux", Fill(top.join("Started/Retroflux"))),
            ("Documents", Inside(top.join("Documents/Retroflux"))),
            ("Documents/ROMs", Games),
            ("Games", Games),
            ("gb", Games),
            ("ROMs", Games),
            // Everyday folders share names with some systems.
            ("Desktop", Inside(top.join("Desktop/Retroflux"))),
            ("Home", Inside(top.join("Home/Retroflux"))),
            ("Code", Inside(top.join("Code/retroflux"))),
            ("Old", Library(top.join("Old/retroflux"))),
            ("Loose/Retroflux", Fill(top.join("Loose/Retroflux"))),
            ("Emulation2/roms", Library(top.join("Emulation2"))),
            ("Finder", Fill(top.join("Finder"))),
        ] {
            assert_eq!(
                inspect(&top.join(picked), Some(&top)).unwrap(),
                expected,
                "{picked}"
            );
        }
        assert!(inspect(&top.join("missing"), None).is_err());
    }

    #[test]
    fn the_top_of_storage_never_becomes_the_library() {
        let temp = tempfile::tempdir().unwrap();
        let top = temp.path().canonicalize().unwrap();
        for folder in ["ROMs/gb", "BIOS"] {
            fs::create_dir_all(top.join(folder)).unwrap();
        }
        assert_eq!(
            inspect(&top, Some(&top)).unwrap(),
            Picked::Inside(top.join("Retroflux"))
        );
        // Nor through its ROMs folder, its own name, or by being empty.
        fs::create_dir(top.join(".retroflux")).unwrap();
        assert_eq!(
            inspect(&top.join("ROMs"), Some(&top)).unwrap(),
            Picked::Games
        );
        for name in ["retroflux", "Empty"] {
            let top = top.join(name);
            fs::create_dir(&top).unwrap();
            assert_eq!(
                inspect(&top, Some(&top)).unwrap(),
                Picked::Inside(top.join("Retroflux"))
            );
        }
        fs::remove_dir(top.join("retroflux")).unwrap();
        // The same layout on a card belongs to a handheld and works as is.
        assert_eq!(inspect(&top, None).unwrap(), Picked::Library(top));
    }

    #[test]
    fn a_new_library_has_the_same_folders_as_es_de() {
        let temp = tempfile::tempdir().unwrap();
        let cores = cores(temp.path(), &["retroflux_gb"]);
        let location = Location {
            folder: temp.path().join("Retroflux"),
        };
        location.create().unwrap();
        assert_eq!(
            names(&location.folder),
            [".retroflux", "BIOS", "ROMs", "Saves", "States"]
        );
        let roms = location.folder.join("ROMs");
        let folders = names(&roms);
        for system in ["gb", "genesis", "megadrive", "n64", "sfc", "snes", "steam"] {
            assert!(roms.join(system).is_dir(), "{system}");
        }
        // ES-DE has no use for xboxone yet, and Pulse isn't a player's system.
        for system in ["xboxone", "pulse"] {
            assert!(!folders.iter().any(|name| name == system), "{system}");
        }
        let index = fs::read_to_string(roms.join("systems.txt")).unwrap();
        assert!(index.contains("snes: Nintendo SNES (Super Nintendo)\n"));
        assert_eq!(index.lines().count(), folders.len() - 1);
        let info = fs::read_to_string(roms.join("snes/systeminfo.txt")).unwrap();
        assert!(info.contains("Nintendo SNES (Super Nintendo)\n") && info.contains(" .sfc "));
        assert!(names(&location.folder.join("Saves")).is_empty());
        location.open(&cores).unwrap();
    }

    #[test]
    fn an_existing_library_is_completed_without_adding_system_folders() {
        let temp = tempfile::tempdir().unwrap();
        let files = temp.path().join("Emulation");
        fs::create_dir_all(files.join("roms/nes")).unwrap();
        fs::create_dir_all(files.join("bios")).unwrap();
        fs::write(files.join("bios/scph.bin"), [1]).unwrap();
        let location = Location { folder: files };
        location.create().unwrap();
        assert_eq!(
            names(&location.folder),
            [".retroflux", "Saves", "States", "bios", "roms"]
        );
        assert_eq!(names(&location.folder.join("roms")), ["nes"]);
        assert_eq!(
            fs::read(location.folder.join("bios/scph.bin")).unwrap(),
            [1]
        );
    }

    #[test]
    fn an_empty_roms_folder_is_filled_in() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Retroflux");
        fs::create_dir_all(folder.join("ROMs")).unwrap();
        let location = Location { folder };
        assert!(location.create().unwrap(), "it still needs games");
        assert!(location.folder.join("ROMs/snes").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_roms_folder_is_never_filled_in() {
        let temp = tempfile::tempdir().unwrap();
        let elsewhere = temp.path().join("Elsewhere");
        let folder = temp.path().join("Retroflux");
        fs::create_dir(&elsewhere).unwrap();
        fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&elsewhere, folder.join("ROMs")).unwrap();
        assert!(Location { folder }.create().is_err());
        assert!(names(&elsewhere).is_empty());
    }

    #[test]
    fn themes_come_from_the_library_and_loose_games_are_explained() {
        let temp = tempfile::tempdir().unwrap();
        let cores = cores(temp.path(), &[]);
        let location = Location {
            folder: temp.path().join("Retroflux"),
        };
        location.create().unwrap();
        let data = temp.path().join("data");
        fs::create_dir(&data).unwrap();
        let theme = location.folder.join("Theme");
        fs::create_dir(&theme).unwrap();
        fs::write(theme.join("capabilities.xml"), "<themeCapabilities/>").unwrap();
        let mut menu = location.open(&cores).unwrap().menu(&data);
        assert!(!menu.can_go_back());
        // Only an active theme has media to suspend and restore.
        menu.set_active(false);
        assert!(menu.set_active(true));
        fs::write(location.folder.join("ROMs/Game.gb"), []).unwrap();
        let menu = location.open(&cores).unwrap().menu(&data);
        assert!(menu.can_go_back(), "the reminder can be dismissed");
    }

    #[test]
    fn opening_a_missing_library_reports_it_and_creates_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let cores = cores(temp.path(), &[]);
        let files = temp.path().join("Card");
        fs::create_dir(&files).unwrap();
        let location = Location {
            folder: files.clone(),
        };
        assert!(location.open(&cores).is_err());
        assert!(names(&files).is_empty());
    }

    #[test]
    fn the_choice_survives_a_restart_and_damage_is_reported() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        assert_eq!(Location::load(&data).unwrap(), None);
        let location = Location {
            folder: "/games/My \"Retroflux\" ✓".into(),
        };
        location.save(&data).unwrap();
        assert_eq!(Location::load(&data).unwrap(), Some(location));
        assert_eq!(names(&data), [FILE]);
        fs::write(data.join(FILE), "folder = 3").unwrap();
        assert!(Location::load(&data).is_err());
    }
}
