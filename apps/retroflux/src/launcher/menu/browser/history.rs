use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;
use std::{fs, io};

use blake3::Hash;

use tempfile::NamedTempFile;

use super::{Entry, Location, Page};

// One opaque key per logical folder, then a cursor key (or '-' for a new page).
// Saved data can only match entries returned by discovery, never supply a path.
const MAX_BYTES: u64 = 16 * 1024;

pub(super) struct History {
    root: PathBuf,
    restore: VecDeque<Hash>,
    cursor: Option<Hash>,
    latest: Arc<Mutex<Option<String>>>,
    wake: Option<mpsc::SyncSender<()>>,
    finished: mpsc::Receiver<()>,
}

fn location_key(location: &Location) -> Hash {
    match location {
        Location::Root => unreachable!("the library root has no parent"),
        Location::Folder(folder) => blake3::hash(folder.name.as_bytes()),
        Location::Favorites => blake3::hash(b"\0favorites"),
        Location::Collections => blake3::hash(b"\0collections"),
        Location::Playlist(list) => {
            let mut hash = blake3::Hasher::new();
            hash.update(b"\0playlist\0");
            hash.update(list.path.file_name().unwrap().as_encoded_bytes());
            hash.finalize()
        }
    }
}

impl History {
    pub fn load(root: &Path, base: &Path) -> io::Result<Self> {
        let path = local_path(root, base, "library")?;
        let dir = path.parent().unwrap().to_owned();
        let (restore, cursor) = read(&dir, &path).unwrap_or_default();
        let latest = Arc::new(Mutex::new(None::<String>));
        let pending = latest.clone();
        let (wake, rx) = mpsc::sync_channel(1);
        let (done, finished) = mpsc::channel();
        thread::Builder::new()
            .name("retroflux-history".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    // Release the lock before touching the filesystem.
                    let state = pending.lock().unwrap().take();
                    if let Some(state) = state {
                        let _ = write(&dir, &path, &state);
                    }
                }
                let _ = done.send(());
            })?;
        Ok(Self {
            root: root.to_owned(),
            restore,
            cursor,
            latest,
            wake: Some(wake),
            finished,
        })
    }

    fn key(&self, entry: &Entry) -> Hash {
        match entry {
            Entry::Folder(location) => location_key(location),
            Entry::Game(game) => {
                let path = game.path.strip_prefix(&self.root).unwrap_or(&game.path);
                let mut hash = blake3::Hasher::new();
                hash.update(b"game\0");
                hash.update(path.as_os_str().as_encoded_bytes());
                hash.finalize()
            }
        }
    }

    pub fn next(&mut self, entries: &[Entry]) -> Option<(usize, bool)> {
        let descend = !self.restore.is_empty();
        let key = self.restore.pop_front().or_else(|| self.cursor.take())?;
        let index = entries.iter().position(|entry| {
            (!descend || !matches!(entry, Entry::Game(_))) && self.key(entry) == key
        });
        if index.is_none() {
            self.cancel();
        }
        index.map(|i| (i, descend))
    }

    pub fn cancel(&mut self) {
        self.restore.clear();
        self.cursor = None;
    }

    pub fn save(&self, parents: &[Page], page: &Page) {
        let mut state = String::new();
        for page in parents.iter().chain([page]) {
            if matches!(page.location, Location::Root) {
                continue;
            }
            state.push_str(&location_key(&page.location).to_hex());
            state.push('\n');
        }
        match page.selected() {
            Some(entry) => state.push_str(&self.key(entry).to_hex()),
            None => state.push('-'),
        }
        *self.latest.lock().unwrap() = Some(state);
        let _ = self.wake.as_ref().unwrap().try_send(());
    }
}

impl Drop for History {
    fn drop(&mut self) {
        self.wake.take();
        // History is best effort. Don't let slow storage hold shutdown hostage.
        let _ = self.finished.recv_timeout(Duration::from_millis(250));
    }
}

#[test]
fn shutdown_does_not_wait_forever_for_history_storage() {
    let (block, wait) = mpsc::channel::<()>();
    let (done, completed) = mpsc::channel();
    thread::spawn(move || {
        let (wake, _rx) = mpsc::sync_channel(1);
        drop(History {
            root: PathBuf::new(),
            restore: VecDeque::new(),
            cursor: None,
            latest: Arc::default(),
            wake: Some(wake),
            finished: wait,
        });
        let _ = done.send(());
    });
    let result = completed.recv_timeout(std::time::Duration::from_secs(1));
    drop(block);
    assert!(result.is_ok());
}

pub(super) fn local_path(root: &Path, base: &Path, prefix: &str) -> io::Result<PathBuf> {
    let library = root.canonicalize()?;
    let dir = base.canonicalize()?.join(".retroflux");
    if dir.starts_with(&library) || (dir.try_exists()? && !dir.symlink_metadata()?.is_dir()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let id = blake3::hash(library.as_os_str().as_encoded_bytes());
    Ok(dir.join(format!("{prefix}-{id}.txt")))
}

fn read(dir: &Path, path: &Path) -> Option<(VecDeque<Hash>, Option<Hash>)> {
    if !dir.symlink_metadata().ok()?.is_dir() || !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut lines = text.lines();
    let cursor = match lines.next_back()? {
        "-" => None,
        key => Some(Hash::from_hex(key).ok()?),
    };
    let restore = lines
        .map(|line| Hash::from_hex(line).ok())
        .collect::<Option<_>>()?;
    Some((restore, cursor))
}

pub(super) fn write(dir: &Path, path: &Path, state: &str) -> io::Result<()> {
    // History and the first favorite may be saved concurrently.
    fs::create_dir_all(dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(state.as_bytes())?;
    temp.persist(path)?;
    Ok(())
}
