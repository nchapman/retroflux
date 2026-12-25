//! Application layout under storage locations supplied by the host.
#[cfg(feature = "playback")]
pub mod card;
#[cfg(feature = "playback")]
pub mod managed;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use retroflux_library::ListingOptions;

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

    pub fn theme_dirs(&self) -> AppResult<(PathBuf, PathBuf)> {
        let default = self.child("Theme")?;
        let collection = self.child("Themes")?;
        directory_exists(&default)?;
        directory_exists(&collection)?;
        Ok((default, collection))
    }

    pub fn library(&self, show_discs: bool) -> AppResult<Library> {
        let root = self.child("ROMs")?;
        if !directory_exists(&root)? {
            return Err(format!("Missing ROMs directory: {}", root.display()).into());
        }
        let data = self.directory("ES-DE")?;
        Ok(Library {
            root,
            options: ListingOptions {
                show_discs,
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
