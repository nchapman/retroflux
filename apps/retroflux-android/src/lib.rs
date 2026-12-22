//! The platform runs the event loop; the core never owns an Android window.

#[cfg(target_os = "android")]
mod activity;
#[cfg(any(target_os = "android", test))]
mod controls;

#[cfg(any(target_os = "android", test))]
fn library_root(
    storage: &std::path::Path,
    external: Option<&std::path::Path>,
) -> std::io::Result<std::path::PathBuf> {
    let prepare = |base: &std::path::Path| -> std::io::Result<_> {
        let root = base.join("ROMs");
        std::fs::create_dir_all(root.join("pulse"))?;
        let pulse = root.join("pulse/Pulse.pulse");
        if !pulse.try_exists()? {
            std::fs::write(pulse, [0])?;
        }
        Ok(root)
    };
    if let Some(base) = external {
        match prepare(base) {
            Ok(root) => return Ok(root),
            Err(error) => eprintln!("Retroflux: external library unavailable: {error}"),
        }
    }
    prepare(storage)
}

#[cfg(any(target_os = "android", test))]
fn library_menu(
    root: std::path::PathBuf,
    storage: std::path::PathBuf,
) -> retroflux_frontend::menu::Menu {
    use retroflux_frontend::{Library, menu::Menu};
    let theme = root.with_file_name("Theme");
    let library = Library {
        root,
        options: Default::default(),
    };
    let mut menu = Menu::with_storage(
        library,
        storage,
        true,
        retroflux_libretro::BUNDLED_EXTENSIONS,
    );
    menu.load_optional_theme(&theme);
    menu
}

#[test]
fn discovery_uses_the_bundled_extensions() {
    use retroflux_frontend::menu::{Menu, Message};
    use retroflux_libretro::BUNDLED_EXTENSIONS;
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
            BUNDLED_EXTENSIONS.contains(&ext),
            "{ext}"
        );
    }
    assert!(BUNDLED_EXTENSIONS.contains(&"pulse"));
}

#[cfg(any(target_os = "android", test))]
fn core_name(system: &str, game: &std::path::Path) -> Result<String, String> {
    let extension = game
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    // Only a static registry ID can become part of a library filename.
    let id = retroflux_libretro::bundled_core(system, extension)
        .ok_or_else(|| format!("No bundled core for {system} .{extension}"))?;
    Ok(format!("lib{id}_libretro.so"))
}

#[test]
fn only_registry_names_can_select_an_apk_library() {
    use std::path::Path;
    assert_eq!(
        core_name("pulse", Path::new("demo.pulse")).unwrap(),
        "libretroflux_pulse_libretro.so"
    );
    assert_eq!(
        core_name("gb", Path::new("../../other.GB")).unwrap(),
        "libretroflux_gb_libretro.so"
    );
    assert_eq!(
        core_name("psx", Path::new("disc.bin")).unwrap(),
        "libretroflux_psx_libretro.so"
    );
    assert!(core_name("../../gb", Path::new("game.gb")).is_err());
    assert!(core_name("gb", Path::new("libother.so")).is_err());
}

#[test]
fn theme_follows_the_external_library_not_internal_preferences() {
    use retroflux_frontend::{Application, Platform};

    let storage = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let root = library_root(storage.path(), Some(external.path())).unwrap();
    let theme = external.path().join("Theme");
    std::fs::create_dir(&theme).unwrap();
    std::fs::write(theme.join("capabilities.xml"), "<themeCapabilities/>").unwrap();
    let menu = library_menu(root, storage.path().into());
    let mut app = Application::<retroflux_device::Game>::new(Platform::Android, menu);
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

// SAFETY: android-activity looks up this unique Rust-ABI entry point.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    if let Err(error) = activity::run(app) {
        eprintln!("Retroflux: {error}");
    }
}
