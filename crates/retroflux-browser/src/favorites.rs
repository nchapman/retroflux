//! A library-local set of references, never a writable ROM directory.
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use std::{fs, thread};

use retroflux_library::Catalog;

use super::history;

const LIMIT: u64 = 1024 * 1024;

#[derive(Clone)]
pub(super) struct Favorites {
    file: Option<PathBuf>,
    pub overrides: Arc<BTreeMap<PathBuf, bool>>,
    imported: bool,
}

impl Favorites {
    pub fn load(local: Option<&history::LocalDir>, catalog: &Catalog) -> Option<Self> {
        let imported = catalog.has_gamelists();
        let (file, overrides) = match Self::read_overrides(local) {
            Ok((file, overrides)) => (Some(file), overrides),
            // Imported favorites remain available for browsing even without local storage.
            Err(_) if imported => (None, BTreeMap::new()),
            Err(_) => return None,
        };
        Some(Self {
            file,
            imported,
            overrides: Arc::new(overrides),
        })
    }

    pub fn show_shortcut(&self) -> bool {
        self.imported || self.overrides.values().any(|&favorite| favorite)
    }

    pub fn writable(&self) -> bool {
        self.file.is_some()
    }

    fn read_overrides(
        local: Option<&history::LocalDir>,
    ) -> io::Result<(PathBuf, BTreeMap<PathBuf, bool>)> {
        let file = local
            .ok_or(io::ErrorKind::PermissionDenied)?
            .path("favorites");
        let mut text = String::new();
        match file.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                fs::File::open(&file)?
                    .take(LIMIT + 1)
                    .read_to_string(&mut text)?;
                if text.len() as u64 > LIMIT {
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
        // A leading slash can't occur in a relative game path. Plain lines
        // remain additions; only explicitly unfavorited games get a tombstone.
        let mut overrides = BTreeMap::new();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let (path, favorite) = match line.strip_prefix("/-/") {
                Some(path) => (path, false),
                None => (line, true),
            };
            overrides.insert(PathBuf::from(path), favorite);
        }
        Ok((file, overrides))
    }

    pub fn contains(&self, root: &Path, game: &retroflux_library::Game) -> bool {
        game.favorite_with_overrides(root, &self.overrides)
    }

    pub fn toggle(&self, relative: &Path, favorite: bool) -> io::Result<PendingSave> {
        let mut next = self.clone();
        let relative = relative.to_owned();
        let (tx, pending) = PendingSave::channel();
        thread::Builder::new()
            .name("retroflux-favorites".into())
            .spawn(move || {
                Arc::make_mut(&mut next.overrides).insert(relative, favorite);
                let _ = tx.send(next.save().map(|()| next));
            })?;
        Ok(pending)
    }

    fn save(&self) -> io::Result<()> {
        let mut data = String::new();
        for (path, favorite) in self.overrides.iter() {
            if !favorite {
                data.push_str("/-/");
            }
            let line = path
                .to_str()
                .filter(|s| !s.contains(['\r', '\n']))
                .ok_or(io::ErrorKind::InvalidInput)?;
            data.push_str(line);
            data.push('\n');
        }
        if data.len() as u64 > LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let file = self.file.as_ref().ok_or(io::ErrorKind::PermissionDenied)?;
        history::write(file.parent().unwrap(), file, &data)
    }
}

// Only publish a new set after the atomic replace has succeeded. Like history,
// allow a short grace period if the user closes the window immediately.
pub(super) struct PendingSave(Option<Receiver<io::Result<Favorites>>>);

impl PendingSave {
    pub fn channel() -> (mpsc::Sender<io::Result<Favorites>>, Self) {
        let (tx, rx) = mpsc::channel();
        (tx, Self(Some(rx)))
    }

    pub fn result(&mut self) -> Option<io::Result<Favorites>> {
        match self.0.as_ref()?.try_recv() {
            Ok(saved) => {
                // No shutdown grace period on the UI thread after completion.
                self.0 = None;
                Some(saved)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(io::ErrorKind::Other.into())),
        }
    }
}

impl Drop for PendingSave {
    fn drop(&mut self) {
        if let Some(rx) = &self.0 {
            let _ = rx.recv_timeout(Duration::from_millis(250));
        }
    }
}
