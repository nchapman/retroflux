//! Translate the system folder picker's answer into an ordinary path.
use std::path::{Component, Path, PathBuf};

const DEVICE_STORAGE: &str = "com.android.externalstorage.documents";

/// `answer` is "authority\ndocument ID", or empty if the player cancelled.
/// Only device storage has paths. Its IDs are `volume:relative/path`, where the
/// volume is `primary` or the name of a card under /storage. This follows
/// AOSP's ExternalStorageProvider.getDocIdForFile.
pub fn folder(answer: &str, shared: &Path) -> Result<Option<PathBuf>, String> {
    if answer.is_empty() {
        return Ok(None);
    }
    let unsupported = || {
        "That folder isn't on this device. Choose one in internal storage or on an SD card."
            .to_owned()
    };
    let (authority, id) = answer.split_once('\n').ok_or_else(unsupported)?;
    if authority != DEVICE_STORAGE {
        return Err(unsupported());
    }
    // Folder names can contain more colons.
    let (volume, relative) = id.split_once(':').ok_or_else(unsupported)?;
    let base = match volume {
        "primary" => shared.to_owned(),
        "home" => shared.join("Documents"),
        "" | "." | ".." => return Err(unsupported()),
        name if name.contains('/') => return Err(unsupported()),
        name => Path::new("/storage").join(name),
    };
    let relative = Path::new(relative);
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(unsupported());
    }
    Ok(Some(if relative.as_os_str().is_empty() {
        base
    } else {
        base.join(relative)
    }))
}

/// Name a folder as the picker does, instead of by its mount point.
pub fn describe(folder: &Path) -> String {
    let named = |place: &str, inside: &Path| Path::new(place).join(inside).display().to_string();
    let Ok(volume) = folder.strip_prefix("/storage") else {
        return folder.display().to_string();
    };
    let mut parts = volume.components();
    match parts.next() {
        // The next part is the Android user.
        Some(Component::Normal(name)) if name == "emulated" => {
            parts.next();
            named("Internal storage", parts.as_path())
        }
        Some(_) => named("SD card", parts.as_path()),
        None => folder.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(authority: &str, id: &str) -> Result<Option<PathBuf>, String> {
        folder(
            &format!("{authority}\n{id}"),
            Path::new("/storage/emulated/0"),
        )
    }

    #[test]
    fn device_folders_become_paths() {
        for (id, path) in [
            ("primary:Retroflux", "/storage/emulated/0/Retroflux"),
            (
                "primary:Games/ROMs: best",
                "/storage/emulated/0/Games/ROMs: best",
            ),
            ("home:ROMs", "/storage/emulated/0/Documents/ROMs"),
            ("1A2B-3C4D:ROMs", "/storage/1A2B-3C4D/ROMs"),
            ("1A2B-3C4D:", "/storage/1A2B-3C4D"),
        ] {
            assert_eq!(pick(DEVICE_STORAGE, id).unwrap(), Some(path.into()));
        }
    }

    #[test]
    fn folders_are_described_without_mount_points() {
        for (path, shown) in [
            (
                "/storage/emulated/0/Retroflux",
                "Internal storage/Retroflux",
            ),
            (
                "/storage/1A2B-3C4D/Games/Retroflux",
                "SD card/Games/Retroflux",
            ),
            ("/data/x", "/data/x"),
        ] {
            assert_eq!(describe(Path::new(path)), shown);
        }
    }

    #[test]
    fn cancelling_is_not_an_error_but_a_cloud_folder_is() {
        assert_eq!(folder("", Path::new("/shared")), Ok(None));
        assert!(pick("com.google.android.apps.docs.storage", "acc=1;doc=2").is_err());
        assert!(pick("com.android.providers.downloads.documents", "downloads").is_err());
    }

    #[test]
    fn ids_cannot_leave_their_volume() {
        for id in ["primary:../x", "primary:/etc", "..:x", "a/b:x", ":x", "x"] {
            assert!(pick(DEVICE_STORAGE, id).is_err(), "{id}");
        }
    }
}
