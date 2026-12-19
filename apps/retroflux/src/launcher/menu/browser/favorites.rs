//! A library-local set of references, never a writable ROM directory.
use std::collections::BTreeSet;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use std::{fs, thread};

use super::history;

const LIMIT: u64 = 1024 * 1024;

#[derive(Clone)]
pub(super) struct Favorites {
    file: PathBuf,
    pub paths: BTreeSet<PathBuf>,
}

impl Favorites {
    pub fn load(root: &Path, base: &Path) -> io::Result<Self> {
        let file = history::local_path(root, base, "favorites")?;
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
        let paths = text
            .lines()
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect();
        Ok(Self { file, paths })
    }

    pub fn contains(&self, root: &Path, game: &retroflux_library::Game) -> bool {
        game.path
            .strip_prefix(root)
            .is_ok_and(|path| self.paths.contains(path))
    }

    pub fn toggle(&self, relative: &Path) -> io::Result<PendingSave> {
        let mut next = self.clone();
        if !next.paths.remove(relative) {
            next.paths.insert(relative.to_owned());
        }
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("retroflux-favorites".into())
            .spawn(move || {
                let _ = tx.send(next.save().map(|()| next));
            })?;
        Ok(PendingSave(rx))
    }

    fn save(&self) -> io::Result<()> {
        let mut data = String::new();
        for path in &self.paths {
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
        history::write(self.file.parent().unwrap(), &self.file, &data)
    }
}

// Only publish a new set after the atomic replace has succeeded. Like history,
// allow a short grace period if the user closes the window immediately.
pub(super) struct PendingSave(Receiver<io::Result<Favorites>>);

impl PendingSave {
    pub fn result(&self) -> Option<io::Result<Favorites>> {
        match self.0.try_recv() {
            Ok(saved) => Some(saved),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(io::ErrorKind::Other.into())),
        }
    }
}

impl Drop for PendingSave {
    fn drop(&mut self) {
        let _ = self.0.recv_timeout(Duration::from_millis(250));
    }
}
