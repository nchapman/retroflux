//! Where macOS keeps the app, its cores and its settings. The frontend decides
//! what to do with them.
use std::path::{Path, PathBuf};

use retroflux_frontend::{Installation, emulators::InstalledCores};

/// The Contents folder, if this executable was started from an app bundle.
fn contents(executable: &Path) -> Option<&Path> {
    let contents = executable.parent()?.parent()?;
    (executable.parent()?.ends_with("Contents/MacOS") && contents.parent()?.extension()? == "app")
        .then_some(contents)
}

fn executable() -> crate::AppResult<PathBuf> {
    Ok(std::env::current_exe()?.canonicalize()?)
}

pub fn in_app_bundle() -> bool {
    executable().is_ok_and(|path| contents(&path).is_some())
}

/// Native code belongs with the app's other signed code, not its resources.
fn cores(executable: &Path) -> PathBuf {
    match contents(executable) {
        Some(contents) => contents.join("Frameworks/Cores"),
        None => executable.with_file_name("Cores"),
    }
}

fn describe(folder: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| folder.strip_prefix(home).ok()) {
        Some(inside) => Path::new("~").join(inside).display().to_string(),
        None => folder.display().to_string(),
    }
}

pub fn find() -> crate::AppResult<Installation> {
    let user = std::env::home_dir()
        .filter(|path| path.is_absolute())
        .ok_or("Missing home directory")?;
    Ok(Installation {
        data: user.join("Library/Application Support/Retroflux"),
        cores: InstalledCores::Bundled(cores(&executable()?)),
        // Documents may be synced to iCloud, which can evict saves and games.
        home: user.join("Retroflux"),
        storage_access: true,
        choosing: false,
        shows_folders: true,
        describe: |folder| describe(folder, std::env::home_dir().as_deref()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_at_home_are_shown_the_short_way() {
        let show = |path: &str| describe(Path::new(path), Some(Path::new("/Users/me")));
        assert_eq!(show("/Users/me/Retroflux"), "~/Retroflux");
        assert_eq!(show("/Volumes/Games/Retroflux"), "/Volumes/Games/Retroflux");
    }

    #[test]
    fn cores_follow_the_app_bundle_or_the_plain_executable() {
        for (executable, expected) in [
            (
                "/Applications/Retroflux.app/Contents/MacOS/retroflux",
                "/Applications/Retroflux.app/Contents/Frameworks/Cores",
            ),
            ("/opt/retroflux/retroflux", "/opt/retroflux/Cores"),
            ("/src/Contents/MacOS/retroflux", "/src/Contents/MacOS/Cores"),
        ] {
            assert_eq!(cores(Path::new(executable)), Path::new(expected));
        }
    }
}
