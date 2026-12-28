//! App-managed storage. Hosts supply accessible locations, not game or theme paths.
use crate::{
    Application, Library, Platform,
    environment::catalog::{Mode, Policy},
    menu::Menu,
    playback::Game,
};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Seed only a development card or app-owned library, never an existing user card.
pub(super) fn seed_demo(root: &Path) -> io::Result<()> {
    let system = root.join("pulse");
    if !super::directory_exists(&system).map_err(io::Error::other)? {
        fs::create_dir_all(&system)?;
    }
    match fs::File::create_new(system.join("Pulse.pulse")) {
        Ok(mut demo) => demo.write_all(&[0]),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

fn prepare_roms(base: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(base)?;
    let card = super::Root::open(base).map_err(|e| io::Error::other(e.to_string()))?;
    let root = card
        .directory("ROMs")
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    seed_demo(&root)?;
    Ok(root)
}

fn library_root(storage: &Path, external: Option<&Path>) -> std::io::Result<PathBuf> {
    if let Some(base) = external {
        match prepare_roms(base) {
            Ok(root) => return Ok(root),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => return Err(error),
            Err(error) => eprintln!("Retroflux: external library unavailable: {error}"),
        }
    }
    prepare_roms(storage)
}

/// Preferences and saves stay in private storage even when the user library
/// and theme are on an external volume.
pub fn android(
    storage: PathBuf,
    external: Option<&Path>,
) -> std::io::Result<(Application<Game>, PathBuf)> {
    let root = library_root(&storage, external)?;
    let saves = storage.join("Saves");
    let menu = library_menu(root, storage);
    Ok((Application::new(Platform::Android, menu), saves))
}

pub(super) fn library_menu(root: PathBuf, storage: PathBuf) -> Menu {
    let theme = root.with_file_name("Theme");
    let policy = policy([]);
    let library = Library {
        root,
        options: Default::default(),
    };
    let old = library.root.with_file_name("Library");
    let private = storage.join("Library");
    menu(library, storage, &theme, &policy, &[old, private])
}

pub(super) fn policy<'a>(extra: impl IntoIterator<Item = &'a str>) -> Policy<'a> {
    Policy::new(Mode::RequestLaunch, extra)
}

pub(super) fn menu(
    library: Library,
    storage: PathBuf,
    theme: &Path,
    policy: &Policy<'_>,
    legacy: &[PathBuf],
) -> Menu {
    let name = library.root.file_name().unwrap().to_string_lossy();
    let notice = if legacy
        .iter()
        .any(|path| loose_games(path, &policy.extensions))
    {
        Some(format!(
            "Copy games from files/Library to files/{name}/ by system (e.g. gb/)."
        ))
    } else if loose_games(&library.root, &policy.extensions) {
        Some(format!(
            "Copy loose games into system folders like {name}/pulse/ or {name}/gb/."
        ))
    } else {
        None
    };
    let mut menu = Menu::catalog(library, storage, policy);
    if let Some(message) = notice {
        menu.library_notice(message);
    }
    menu.load_optional_theme(theme);
    menu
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_notices_old_library_even_with_a_playable_new_demo() -> std::io::Result<()> {
        let storage = tempfile::tempdir()?;
        let external = tempfile::tempdir()?;
        let old = external.path().join("Library");
        std::fs::create_dir(&old)?;
        std::fs::write(old.join("Old.GB"), [42])?;
        let (app, _) = android(storage.path().into(), Some(external.path()))?;
        assert!(app.can_go_back());
        assert_eq!(std::fs::read(old.join("Old.GB"))?, [42]);
        assert!(!external.path().join("ROMs/gb").exists());
        Ok(())
    }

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

    #[test]
    fn ambiguous_external_storage_does_not_seed_an_internal_library() -> io::Result<()> {
        let storage = tempfile::tempdir()?;
        let external = tempfile::tempdir()?;
        fs::create_dir(external.path().join("Roms"))?;
        if !external.path().join("ROMs").exists() {
            fs::create_dir(external.path().join("ROMs"))?;
            assert!(library_root(storage.path(), Some(external.path())).is_err());
            assert!(storage.path().read_dir()?.next().is_none());
        }
        Ok(())
    }

    #[test]
    fn discovery_includes_bundled_and_browse_only_formats() {
        use crate::menu::{Menu, Message};

        use std::time::{Duration, Instant};

        let storage = tempfile::tempdir().unwrap();
        let root = library_root(storage.path(), None).unwrap();
        let candidates = [
            "gb", "gbc", "gba", "nes", "sfc", "smc", "chd", "zip", "fds", "m3u", "cue", "png",
            "bin",
        ];
        for ext in candidates {
            let name = format!("{ext}.{}", ext.to_uppercase());
            std::fs::write(root.join("pulse").join(name), []).unwrap();
        }
        let mut menu = library_menu(root, storage.path().into());
        let end = Instant::now() + Duration::from_secs(5);
        let wait = |menu: &mut Menu| {
            while menu.loading() {
                assert!(Instant::now() < end);
                menu.update();
                std::thread::yield_now();
            }
        };
        wait(&mut menu);
        assert!(menu.playable(), "the first system opens directly");
        let names: Vec<_> = (0..)
            .map_while(|i| menu.apply(Message::Browse(i)).map(|game| game.name))
            .collect();
        assert!(names.iter().any(|name| name == "Pulse"));
        for ext in candidates {
            assert!(names.iter().any(|name| name == ext), "{ext}");
        }
    }

    #[test]
    fn theme_follows_the_external_library_not_internal_preferences() {
        use crate::{Application, Platform};

        let storage = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let root = library_root(storage.path(), Some(external.path())).unwrap();
        let theme = external.path().join("Theme");
        std::fs::create_dir(&theme).unwrap();
        std::fs::write(theme.join("capabilities.xml"), "<themeCapabilities/>").unwrap();
        let menu = library_menu(root, storage.path().into());
        let mut app = Application::<Game>::new(Platform::Android, menu);
        app.set_menu_active(false);
        assert!(app.set_menu_active(true));
    }

    // Exercise a symlinked parent like macOS /var even when TMPDIR is canonical.
    fn storage_paths(temp: &tempfile::TempDir) -> (PathBuf, PathBuf) {
        let expected = temp.path().canonicalize().unwrap().join("storage/ROMs");
        let parent = temp.path();
        #[cfg(unix)]
        let parent = {
            let alias = parent.join("alias");
            std::os::unix::fs::symlink(".", &alias).unwrap();
            alias
        };
        (parent.join("storage"), expected)
    }

    #[test]
    fn external_library_keeps_an_existing_demo() {
        let storage = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let (external, expected) = storage_paths(&temp);
        let root = library_root(storage.path(), Some(&external)).unwrap();
        assert_eq!(root, expected);
        let demo = root.join("pulse/Pulse.pulse");
        std::fs::write(&demo, [42]).unwrap();
        library_root(storage.path(), Some(&external)).unwrap();
        assert_eq!(std::fs::read(demo).unwrap(), [42]);
        assert!(!storage.path().join("ROMs").exists());
    }

    #[test]
    fn unavailable_external_library_falls_back_to_internal_storage() {
        let temp = tempfile::tempdir().unwrap();
        let (storage, expected) = storage_paths(&temp);
        let unavailable = tempfile::NamedTempFile::new().unwrap();
        let root = library_root(&storage, Some(unavailable.path())).unwrap();
        assert_eq!(root, expected);
        assert_eq!(std::fs::read(root.join("pulse/Pulse.pulse")).unwrap(), [0]);
    }
}
