use std::collections::{BTreeMap, VecDeque};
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
const MAX_RECENT: usize = 24;

#[derive(Ord, PartialOrd, Eq, PartialEq)]
pub(super) enum File {
    Navigation,
    Recent,
    Zoom,
}

#[derive(Default)]
struct Writes {
    latest: BTreeMap<File, String>,
    active: bool,
    failure: Option<File>,
}

pub(super) struct History {
    root: PathBuf,
    restore: VecDeque<Hash>,
    cursor: Option<Hash>,
    pub recent: Vec<PathBuf>,
    pub zoom: Option<u16>,
    writes: Arc<Mutex<Writes>>,
    wake: Option<mpsc::SyncSender<()>>,
    finished: mpsc::Receiver<()>,
}

fn location_key(location: &Location) -> Hash {
    match location {
        Location::Root => unreachable!("the library root has no parent"),
        Location::Folder(folder) => {
            blake3::hash(folder.path.file_name().unwrap().as_encoded_bytes())
        }
        Location::Recent => blake3::hash(b"\0recent"),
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
    pub fn load(root: &Path, local: &LocalDir) -> io::Result<Self> {
        let dir = local.dir.clone();
        let navigation = local.path("library");
        let played = local.path("recent");
        let scale = local.path("zoom");
        let (restore, cursor) = read(&navigation).unwrap_or_default();
        let zoom = read_text(&scale, 16)
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|n| (75..=125).contains(n) && n.is_multiple_of(5));
        let mut recent = Vec::new();
        if let Some(text) = read_text(&played, 1024 * 1024) {
            for path in text
                .lines()
                .filter(|line| !line.is_empty())
                .map(PathBuf::from)
            {
                if !recent.contains(&path) {
                    recent.push(path);
                    if recent.len() == MAX_RECENT {
                        break;
                    }
                }
            }
        }
        let writes = Arc::new(Mutex::new(Writes::default()));
        let pending = writes.clone();
        let (wake, rx) = mpsc::sync_channel(1);
        let (done, finished) = mpsc::channel();
        thread::Builder::new()
            .name("retroflux-history".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    // Release the lock before touching the filesystem.
                    let batch = {
                        let mut writes = pending.lock().unwrap();
                        writes.active = true;
                        std::mem::take(&mut writes.latest)
                    };
                    for (file, text) in batch {
                        let path = match file {
                            File::Navigation => &navigation,
                            File::Recent => &played,
                            File::Zoom => &scale,
                        };
                        if let Err(error) = write(&dir, path, &text) {
                            eprintln!("Could not save launcher history: {}", error.kind());
                            pending.lock().unwrap().failure = Some(file);
                        }
                    }
                    pending.lock().unwrap().active = false;
                }
                let _ = done.send(());
            })?;
        Ok(Self {
            root: root.to_owned(),
            restore,
            cursor,
            recent,
            zoom,
            writes,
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
        self.enqueue(File::Navigation, state);
    }

    pub fn set_zoom(&mut self, percent: u16) {
        self.zoom = Some(percent);
        self.enqueue(File::Zoom, percent.to_string());
    }

    pub fn played(&mut self, path: &Path) {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return;
        };
        if !relative.to_str().is_some_and(|s| !s.contains(['\n', '\r'])) {
            return;
        }
        self.recent.retain(|p| p != relative);
        self.recent.insert(0, relative.to_owned());
        self.recent.truncate(MAX_RECENT);
        let mut text = String::new();
        for path in &self.recent {
            text.push_str(path.to_str().unwrap());
            text.push('\n');
        }
        self.enqueue(File::Recent, text);
    }

    pub fn needs_poll(&self) -> bool {
        let writes = self.writes.lock().unwrap();
        writes.active || !writes.latest.is_empty() || writes.failure.is_some()
    }

    pub fn take_failure(&self) -> Option<File> {
        self.writes.lock().unwrap().failure.take()
    }

    fn enqueue(&self, file: File, state: String) {
        self.writes.lock().unwrap().latest.insert(file, state);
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
            recent: Vec::new(),
            zoom: None,
            writes: Arc::default(),
            wake: Some(wake),
            finished: wait,
        });
        let _ = done.send(());
    });
    let result = completed.recv_timeout(std::time::Duration::from_secs(1));
    drop(block);
    assert!(result.is_ok());
}

pub(super) struct LocalDir {
    dir: PathBuf,
    id: Hash,
}

impl LocalDir {
    pub fn new(root: &Path, base: &Path, data: &Path) -> io::Result<Self> {
        let library = root.canonicalize()?;
        let dir = base.canonicalize()?.join(".retroflux");
        if dir.starts_with(&library)
            || (data.try_exists()? && dir.starts_with(data.canonicalize()?))
            || (dir.try_exists()? && !dir.symlink_metadata()?.is_dir())
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let id = blake3::hash(library.as_os_str().as_encoded_bytes());
        Ok(Self { dir, id })
    }

    pub fn path(&self, prefix: &str) -> PathBuf {
        self.dir.join(format!("{prefix}-{}.txt", self.id))
    }
}

fn read_text(path: &Path, limit: u64) -> Option<String> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= limit).then_some(text)
}

fn read(path: &Path) -> Option<(VecDeque<Hash>, Option<Hash>)> {
    let text = read_text(path, MAX_BYTES)?;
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
