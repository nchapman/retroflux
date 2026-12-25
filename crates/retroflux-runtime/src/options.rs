//! Per-core preferences. Store explicit choices rather than pinning defaults.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use crate::storage;

const LIMIT: u64 = 1024 * 1024;

/// Keyed by the resolved library path so preferences can be supplied before
/// the core registers options, without an extra pre-registration metadata call.
pub struct OptionFile {
    path: PathBuf,
    original: Option<String>,
    values: BTreeMap<String, String>,
}

impl OptionFile {
    pub fn open(directory: &Path, library: &Path) -> io::Result<Self> {
        let library = library.canonicalize()?;
        let key = blake3::hash(library.as_os_str().as_encoded_bytes());
        let path = std::path::absolute(directory)?.join(format!("{key}.options.toml"));
        Self::load(path)
    }

    /// A separate file with the same resolved library identity. Keeping system
    /// and game overrides together lets the menu publish both in one rename.
    pub fn open_menu(&self) -> io::Result<Self> {
        Self::load(self.path.with_extension("menu.toml"))
    }

    /// Frontend emulator selections, independent of any one loaded core.
    pub fn open_emulators(directory: &Path) -> io::Result<Self> {
        Self::load(directory.join("emulators.toml"))
    }

    fn load(path: PathBuf) -> io::Result<Self> {
        let original = read(&path)?;
        let values = match &original {
            None => BTreeMap::new(),
            Some(data) => toml::from_str(data).map_err(|e| {
                io::Error::new(ErrorKind::InvalidData, format!("{}: {e}", path.display()))
            })?,
        };
        Ok(Self {
            path,
            original,
            values,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }

    /// The directory must exist by commit time. Avoid locking for the length
    /// of a session; reject conflicts rather than dropping another run's edits.
    pub fn commit(self, values: &BTreeMap<String, String>) -> io::Result<()> {
        if values == &self.values {
            return Ok(());
        }
        self.publish(values).map(|_| ())
    }

    /// Publish an in-session edit and advance the conflict check for the next
    /// save. Even a no-op must not report success against a stale snapshot.
    pub fn save(&mut self, values: BTreeMap<String, String>) -> io::Result<()> {
        if values == self.values {
            return self.check_original();
        }
        self.original = Some(self.publish(&values)?);
        self.values = values;
        Ok(())
    }

    fn publish(&self, values: &BTreeMap<String, String>) -> io::Result<String> {
        let data = toml::to_string(values).map_err(io::Error::other)?;
        if data.len() as u64 > LIMIT {
            return Err(io::Error::other("core preferences exceed 1 MiB"));
        }
        let _lock = storage::lock(&self.path)?;
        storage::publish(&self.path, &[data.as_bytes()], || self.check_original())?;
        Ok(data)
    }

    fn check_original(&self) -> io::Result<()> {
        if read(&self.path)? != self.original {
            return Err(io::Error::other(
                "core preferences changed during play; refusing to overwrite",
            ));
        }
        Ok(())
    }
}

fn read(path: &Path) -> io::Result<Option<String>> {
    let metadata = match path.symlink_metadata() {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err(io::Error::other(format!(
            "expected a regular preferences file up to 1 MiB at {}",
            path.display()
        )));
    }
    let mut data = String::new();
    File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::other("core preferences exceed 1 MiB"));
    }
    Ok(Some(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_menu_saves_track_the_last_publication_and_reject_stale_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let cli = OptionFile::open(dir.path(), dir.path()).unwrap();
        let mut menu = cli.open_menu().unwrap();
        let mut stale = cli.open_menu().unwrap();
        let mut values = BTreeMap::from([("system.core.key".into(), "one".into())]);
        menu.save(values.clone()).unwrap();
        values.insert("system.core.key".into(), "two".into());
        menu.save(values.clone()).unwrap();
        assert!(stale.save(BTreeMap::new()).is_err());
        assert!(stale.save(values.clone()).is_err());
        assert!(stale.values().is_empty());
        assert_eq!(cli.open_menu().unwrap().values(), &values);
        assert!(!cli.path().exists());
    }

    #[test]
    fn preferences_are_isolated_and_late_writers_cannot_erase_changes() {
        let dir = tempfile::tempdir().unwrap();
        let library = |name| {
            let path = dir.path().join(name);
            File::create_new(&path).unwrap();
            path
        };
        let first = library("one");
        let second = library("two");
        let open = |path: &Path| OptionFile::open(dir.path(), path).unwrap();
        let stale = open(&first);
        let choices = BTreeMap::from([("system.mode".to_owned(), "a=b \"音\"".to_owned())]);
        open(&first).commit(&choices).unwrap();
        assert!(
            stale
                .commit(&BTreeMap::from([("x".into(), "y".into())]))
                .is_err()
        );
        assert_eq!(open(&first).values(), &choices);
        assert!(open(&second).values().is_empty());
    }
}
