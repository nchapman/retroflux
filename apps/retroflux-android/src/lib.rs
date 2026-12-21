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
        let root = base.join("Library");
        std::fs::create_dir_all(&root)?;
        let pulse = root.join("Pulse.pulse");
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
    let library = Library {
        root,
        options: Default::default(),
    };
    Menu::with_storage(library, storage, true, retroflux_native::EXTENSIONS)
}

#[test]
fn discovery_uses_the_compiled_native_extensions() {
    use retroflux_frontend::menu::Message;
    use retroflux_native::EXTENSIONS;
    use std::time::{Duration, Instant};

    let storage = tempfile::tempdir().unwrap();
    let root = library_root(storage.path(), None).unwrap();
    let candidates = ["gb", "gbc", "gba", "nes", "sfc", "smc", "chd", "zip"];
    for ext in candidates {
        std::fs::write(root.join(format!("{ext}.{}", ext.to_uppercase())), []).unwrap();
    }
    let mut menu = library_menu(root, storage.path().into());
    let end = Instant::now() + Duration::from_secs(5);
    while menu.loading() {
        assert!(Instant::now() < end);
        menu.update();
        std::thread::yield_now();
    }
    let names: Vec<_> = (0..)
        .map_while(|i| menu.apply(Message::Browse(i)).map(|game| game.name))
        .collect();
    assert!(names.iter().any(|name| name == "Pulse"));
    for ext in candidates {
        assert_eq!(
            names.iter().any(|name| name == ext),
            EXTENSIONS.contains(&ext),
            "{ext}"
        );
    }
    #[cfg(feature = "gb")]
    assert!(EXTENSIONS.contains(&"gb") && EXTENSIONS.contains(&"gbc"));
    #[cfg(feature = "nintendo")]
    for ext in ["gba", "nes", "sfc", "smc"] {
        assert!(EXTENSIONS.contains(&ext), "{ext}");
    }
}

#[test]
fn unavailable_external_library_falls_back_to_internal_storage() {
    let storage = tempfile::tempdir().unwrap();
    let unavailable = tempfile::NamedTempFile::new().unwrap();
    let root = library_root(storage.path(), Some(unavailable.path())).unwrap();
    assert_eq!(root, storage.path().join("Library"));
    assert_eq!(std::fs::read(root.join("Pulse.pulse")).unwrap(), [0]);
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
