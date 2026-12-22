//! App-managed storage. Hosts supply accessible locations, not game or theme paths.
use crate::{
    Application, Library, Platform, emulators::bundled_extensions, menu::Menu, playback::Game,
};
use std::path::{Path, PathBuf};

/// Seed only a development card or app-owned library, never an existing user card.
pub(super) fn prepare_roms(base: &Path) -> std::io::Result<PathBuf> {
    let root = base.join("ROMs");
    std::fs::create_dir_all(root.join("pulse"))?;
    let pulse = root.join("pulse/Pulse.pulse");
    if !pulse.try_exists()? {
        std::fs::write(pulse, [0])?;
    }
    Ok(root)
}

fn library_root(storage: &Path, external: Option<&Path>) -> std::io::Result<PathBuf> {
    if let Some(base) = external {
        match prepare_roms(base) {
            Ok(root) => return Ok(root),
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

fn library_menu(root: PathBuf, storage: PathBuf) -> Menu {
    let theme = root.with_file_name("Theme");
    let library = Library {
        root,
        options: Default::default(),
    };
    menu(library, storage, &theme, [])
}

pub(super) fn menu<'a>(
    library: Library,
    storage: PathBuf,
    theme: &Path,
    extra: impl IntoIterator<Item = &'a str>,
) -> Menu {
    let mut extensions = bundled_extensions();
    extensions.extend(extra);
    let mut menu = Menu::with_storage(library, storage, true, &extensions);
    menu.load_optional_theme(theme);
    menu
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_uses_the_bundled_extensions() {
        use crate::menu::{Menu, Message};

        use std::time::{Duration, Instant};

        let storage = tempfile::tempdir().unwrap();
        let root = library_root(storage.path(), None).unwrap();
        let candidates = ["gb", "gbc", "gba", "nes", "sfc", "smc", "chd", "zip"];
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
        assert!(menu.apply(Message::Browse(0)).is_none());
        wait(&mut menu);
        let names: Vec<_> = (0..)
            .map_while(|i| menu.apply(Message::Browse(i)).map(|game| game.name))
            .collect();
        assert!(names.iter().any(|name| name == "Pulse"));
        for ext in candidates {
            assert_eq!(
                names.iter().any(|name| name == ext),
                bundled_extensions().contains(&ext),
                "{ext}"
            );
        }
        assert!(bundled_extensions().contains(&"pulse"));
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

    #[test]
    fn external_library_keeps_an_existing_demo() {
        let storage = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let root = library_root(storage.path(), Some(external.path())).unwrap();
        assert_eq!(root, external.path().join("ROMs"));
        let demo = root.join("pulse/Pulse.pulse");
        std::fs::write(&demo, [42]).unwrap();
        library_root(storage.path(), Some(external.path())).unwrap();
        assert_eq!(std::fs::read(demo).unwrap(), [42]);
        assert!(!storage.path().join("ROMs").exists());
    }

    #[test]
    fn unavailable_external_library_falls_back_to_internal_storage() {
        let storage = tempfile::tempdir().unwrap();
        let unavailable = tempfile::NamedTempFile::new().unwrap();
        let root = library_root(storage.path(), Some(unavailable.path())).unwrap();
        assert_eq!(root, storage.path().join("ROMs"));
        assert_eq!(std::fs::read(root.join("pulse/Pulse.pulse")).unwrap(), [0]);
    }
}
