//! The platform runs the event loop; the core never owns an Android window.

#[cfg(target_os = "android")]
mod activity;
#[cfg(any(target_os = "android", test))]
mod controls;
#[cfg(any(target_os = "android", test))]
mod playback;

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
