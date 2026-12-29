//! The library that a player chose in the app: where its folders are, how a
//! picked folder is recognized, and how the choice survives a restart.
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use retroflux_library::systems::lookup;
use serde::{Deserialize, Serialize};

use super::{Root, catalog, directory_exists};
use crate::emulators::{InstalledCores, Resolver, starter_systems};
use crate::menu::Menu;
use crate::{AppResult, Library};

const FILE: &str = "library.toml";

/// `files` holds BIOS, Saves, States and themes. Games are in its ROMs folder, unless
/// the player already keeps them somewhere else.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Location {
    pub files: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub games: Option<PathBuf>,
}

/// What a folder already contains, judged only by its immediate names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Contents {
    /// It has its own ROMs folder, as Retroflux and many other frontends create.
    Library,
    /// It has folders named after systems, such as gb or snes.
    Games,
    /// It is itself named after a system, so its parent is the games folder.
    System,
    Other,
}

/// Every check that can fail has passed. Building the menu starts its workers.
pub(crate) struct Opened {
    root: Root,
    library: Library,
    resolver: Resolver,
}

pub(crate) fn inspect(folder: &Path) -> AppResult<Contents> {
    let root = Root::open(folder)?;
    if directory_exists(&root.child("ROMs")?)? {
        return Ok(Contents::Library);
    }
    let mut empty = true;
    for entry in fs::read_dir(root.path())? {
        let entry = entry?;
        empty = false;
        if entry.file_type()?.is_dir() && entry.file_name().to_str().and_then(lookup).is_some() {
            return Ok(Contents::Games);
        }
    }
    let system = root
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(lookup);
    Ok(if system.is_some() && !empty {
        Contents::System
    } else {
        Contents::Other
    })
}

/// Whether a folder has nothing in it, or doesn't exist yet.
fn empty(folder: &Path) -> io::Result<bool> {
    match fs::read_dir(folder) {
        Ok(mut entries) => Ok(entries.next().is_none()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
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

    /// The folder that a player would recognize as their library.
    pub fn shown(&self) -> &Path {
        self.games.as_deref().unwrap_or(&self.files)
    }

    /// Add whatever is missing and prove that saves can be written. Existing
    /// files are never replaced, and only a new ROMs folder gets system folders.
    pub fn create(&self, cores: &InstalledCores) -> AppResult<()> {
        // Android's gallery would otherwise fill up with box art. Mark only a
        // folder that's ours: in one that already holds a player's files, this
        // would also hide their photos.
        if cfg!(target_os = "android") && empty(&self.files)? {
            fs::create_dir_all(&self.files)?;
            fs::write(self.files.join(".nomedia"), [])?;
        }
        fs::create_dir_all(&self.files)?;
        let root = Root::open(&self.files)?;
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
        if self.games.is_none() && !directory_exists(&roms)? {
            let resolver = Resolver::installed(cores, &root)?;
            fs::create_dir(&roms)?;
            for system in starter_systems(|id| resolver.has(id)) {
                fs::create_dir(roms.join(system))?;
                if system == "pulse" {
                    fs::write(roms.join("pulse/Pulse.pulse"), [0])?;
                }
            }
        }
        Ok(())
    }

    /// Open without creating anything, so a missing card or drive is reported
    /// instead of being replaced by an empty library at its mount point.
    pub fn open(&self, cores: &InstalledCores) -> AppResult<Opened> {
        let root = Root::open(&self.files)?;
        let library = match &self.games {
            None => root.library()?,
            Some(games) => {
                let games = games
                    .canonicalize()
                    .map_err(|error| format!("{}: {error}", games.display()))?;
                fs::read_dir(&games).map_err(|error| format!("{}: {error}", games.display()))?;
                root.library_at(games)?
            }
        };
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
    fn folders_are_recognized_by_their_immediate_names() {
        let temp = tempfile::tempdir().unwrap();
        for (path, expected) in [
            ("Emulation/roms/gb", Contents::Library),
            ("Games/SNES", Contents::Games),
            ("gb/Homebrew", Contents::System),
            ("Pictures/Holiday", Contents::Other),
        ] {
            let path = temp.path().join(path);
            fs::create_dir_all(&path).unwrap();
            let folder = if expected == Contents::Library {
                path.ancestors().nth(2).unwrap()
            } else {
                path.parent().unwrap()
            };
            assert_eq!(inspect(folder).unwrap(), expected, "{}", folder.display());
        }
        // An empty folder is a fine place for a library whatever it is called.
        let empty = temp.path().join("snes");
        fs::create_dir(&empty).unwrap();
        assert_eq!(inspect(&empty).unwrap(), Contents::Other);
        assert!(inspect(&temp.path().join("missing")).is_err());
    }

    #[test]
    fn a_new_library_has_folders_only_for_installed_systems() {
        let temp = tempfile::tempdir().unwrap();
        let cores = cores(temp.path(), &["retroflux_gb", "retroflux_snes"]);
        let location = Location {
            files: temp.path().join("Retroflux"),
            games: None,
        };
        location.create(&cores).unwrap();
        assert_eq!(
            names(&location.files),
            [".retroflux", "BIOS", "ROMs", "Saves", "States"]
        );
        assert_eq!(names(&location.files.join("ROMs")), ["gb", "gbc", "snes"]);
        assert!(names(&location.files.join("Saves")).is_empty());
        location.open(&cores).unwrap();
    }

    #[test]
    fn an_existing_library_is_completed_without_adding_system_folders() {
        let temp = tempfile::tempdir().unwrap();
        let cores = cores(temp.path(), &["retroflux_gb"]);
        let files = temp.path().join("Emulation");
        fs::create_dir_all(files.join("roms/nes")).unwrap();
        fs::create_dir_all(files.join("bios")).unwrap();
        fs::write(files.join("bios/scph.bin"), [1]).unwrap();
        let location = Location { files, games: None };
        location.create(&cores).unwrap();
        assert_eq!(
            names(&location.files),
            [".retroflux", "Saves", "States", "bios", "roms"]
        );
        assert_eq!(names(&location.files.join("roms")), ["nes"]);
        assert_eq!(fs::read(location.files.join("bios/scph.bin")).unwrap(), [1]);
    }

    #[test]
    fn themes_come_from_the_library_and_loose_games_are_explained() {
        let temp = tempfile::tempdir().unwrap();
        let cores = cores(temp.path(), &[]);
        let location = Location {
            files: temp.path().join("Retroflux"),
            games: None,
        };
        location.create(&cores).unwrap();
        let data = temp.path().join("data");
        fs::create_dir(&data).unwrap();
        let theme = location.files.join("Theme");
        fs::create_dir(&theme).unwrap();
        fs::write(theme.join("capabilities.xml"), "<themeCapabilities/>").unwrap();
        let mut menu = location.open(&cores).unwrap().menu(&data);
        assert!(!menu.can_go_back());
        // Only an active theme has media to suspend and restore.
        menu.set_active(false);
        assert!(menu.set_active(true));
        fs::write(location.files.join("ROMs/Game.gb"), []).unwrap();
        let menu = location.open(&cores).unwrap().menu(&data);
        assert!(menu.can_go_back(), "the reminder can be dismissed");
    }

    #[test]
    fn separate_games_are_never_written_to() {
        let temp = tempfile::tempdir().unwrap();
        let cores = cores(temp.path(), &["retroflux_gb"]);
        let games = temp.path().join("Games");
        fs::create_dir_all(games.join("gb")).unwrap();
        let location = Location {
            files: temp.path().join("Retroflux"),
            games: Some(games.clone()),
        };
        location.create(&cores).unwrap();
        location.open(&cores).unwrap();
        assert_eq!(
            names(&location.files),
            [".retroflux", "BIOS", "Saves", "States"]
        );
        assert_eq!(names(&games), ["gb"]);
    }

    #[test]
    fn opening_a_missing_library_reports_it_and_creates_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let cores = cores(temp.path(), &[]);
        let files = temp.path().join("Card");
        fs::create_dir(&files).unwrap();
        for location in [
            Location {
                files: files.clone(),
                games: None,
            },
            Location {
                files: files.clone(),
                games: Some(temp.path().join("Unmounted")),
            },
        ] {
            assert!(location.open(&cores).is_err());
        }
        assert!(names(&files).is_empty());
    }

    #[test]
    fn the_choice_survives_a_restart_and_damage_is_reported() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        assert_eq!(Location::load(&data).unwrap(), None);
        for games in [None, Some(PathBuf::from("/games/My \"ROMs\" ✓"))] {
            let location = Location {
                files: "/files".into(),
                games,
            };
            location.save(&data).unwrap();
            assert_eq!(Location::load(&data).unwrap(), Some(location));
        }
        assert_eq!(names(&data), [FILE]);
        fs::write(data.join(FILE), "files = 3").unwrap();
        assert!(Location::load(&data).is_err());
    }
}
