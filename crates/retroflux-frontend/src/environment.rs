//! Application layout under storage locations supplied by the host.
#[cfg(feature = "playback")]
pub mod card;
pub mod catalog;
pub(crate) mod location;

use retroflux_runtime::SaveFolders;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::{AppResult, Library};

/// Resolve the explicitly trusted root once, independently of the working
/// directory. Inspect only its immediate names, never the contents of Cores.
pub struct Root {
    path: PathBuf,
    // None records a duplicate. Only reject it when this child is used.
    names: BTreeMap<&'static str, Option<OsString>>,
}

impl Root {
    pub fn open(path: &Path) -> AppResult<Self> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut names = BTreeMap::new();
        for entry in fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))? {
            let name = entry?.file_name();
            let Some(text) = name.to_str() else { continue };
            if let Some(key) = [
                "ROMs",
                "ES-DE",
                "Theme",
                "Themes",
                "Cores",
                "BIOS",
                "Saves",
                "States",
                "retroflux.toml",
            ]
            .into_iter()
            .find(|key| key.eq_ignore_ascii_case(text))
            {
                names
                    .entry(key)
                    .and_modify(|found| *found = None)
                    .or_insert(Some(name));
            }
        }
        Ok(Self { path, names })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn save_folders(&self) -> AppResult<SaveFolders> {
        Ok(SaveFolders {
            saves: self.child("Saves")?,
            states: self.child("States")?,
            ..SaveFolders::within(self.path())
        })
    }

    pub(crate) fn child(&self, name: &str) -> AppResult<PathBuf> {
        match self.names.get(name) {
            Some(Some(found)) => Ok(self.path.join(found)),
            Some(None) => {
                Err(format!("Ambiguous {name} entries in {}", self.path.display()).into())
            }
            None => Ok(self.path.join(name)),
        }
    }

    fn directory(&self, name: &str) -> AppResult<PathBuf> {
        let path = self.child(name)?;
        directory_exists(&path)?;
        Ok(path)
    }

    /// Build a catalog from a trusted library layout. None means browse-only:
    /// neither executable locations nor core preferences are needed.
    pub fn menu(
        &self,
        resolver: Option<&crate::emulators::Resolver>,
        theme: Option<&Path>,
        settings: Option<crate::menu::ThemeSettings>,
    ) -> AppResult<crate::menu::Menu> {
        use catalog::{Mode, Policy};
        let mode = if resolver.is_some() {
            Mode::RequestLaunch
        } else {
            Mode::BrowseOnly
        };
        let policy = Policy::new(mode, []);
        let mut menu = crate::menu::Menu::catalog(self.library()?, self.path.clone(), &policy);
        if let Some(resolver) = resolver {
            menu.set_resolver(resolver.clone());
        }
        match self.theme_dirs() {
            Ok((default, collection)) => {
                menu.load_themes(&default, &collection, theme, settings)?
            }
            Err(error) => {
                // An explicit override doesn't require a usable automatic layout.
                let Some(path) = theme else { return Err(error) };
                retroflux_core::log!("Skipping theme discovery: {error}");
                menu.set_theme(path, settings.unwrap_or_default())?;
            }
        }
        Ok(menu)
    }

    pub(crate) fn theme_dirs(&self) -> AppResult<(PathBuf, PathBuf)> {
        let default = self.child("Theme")?;
        let collection = self.child("Themes")?;
        directory_exists(&default)?;
        directory_exists(&collection)?;
        Ok((default, collection))
    }

    pub fn library(&self) -> AppResult<Library> {
        let root = self.child("ROMs")?;
        if !directory_exists(&root)? {
            return Err(format!("Missing ROMs directory: {}", root.display()).into());
        }
        self.library_at(root)
    }

    /// Browse games kept in a folder that the player chose separately.
    pub(crate) fn library_at(&self, games: PathBuf) -> AppResult<Library> {
        let data = self.directory("ES-DE")?;
        Ok(Library {
            root: games,
            options: retroflux_library::ListingOptions {
                data_dir: Some(data),
            },
        })
    }
}

/// Optional directories may be absent, but must not redirect outside ROOT.
pub(crate) fn directory_exists(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {
            if path
                .canonicalize()
                .map_err(|e| format!("{}: {e}", path.display()))?
                != path
            {
                return Err(format!("Directory redirected: {}", path.display()));
            }
            Ok(true)
        }
        Ok(_) => Err(format!("Not a direct directory: {}", path.display())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}
