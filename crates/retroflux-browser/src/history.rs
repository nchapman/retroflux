use std::collections::VecDeque;
use std::convert::Infallible;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use std::{fs, io};

use blake3::Hash;
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubject};
use tempfile::NamedTempFile;

use super::{Entry, Location, Page};

#[cfg(test)]
mod tests;

// One opaque key per logical folder, then a cursor key (or '-' for a new page).
// Saved data can only match entries returned by discovery, never supply a path.
const MAX_BYTES: u64 = 16 * 1024;

const IDLE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum File {
    Navigation,
    Zoom,
}

#[derive(Clone, PartialEq, Eq)]
struct Checkpoint {
    folders: Vec<Hash>,
    cursor: Option<Hash>,
}

impl Checkpoint {
    fn encode(self) -> String {
        let mut state = String::new();
        for key in self.folders {
            state.push_str(&key.to_hex());
            state.push('\n');
        }
        match self.cursor {
            Some(key) => state.push_str(&key.to_hex()),
            None => state.push('-'),
        }
        state
    }
}

struct Pending {
    due: Instant,
    text: String,
}

#[derive(Default)]
struct Slot {
    pending: Option<Pending>,
    retry: bool,
}

#[derive(Default)]
struct Writes {
    navigation: Slot,
    zoom: Slot,
    active: bool,
    failures: VecDeque<File>,
}

impl Writes {
    fn slot(&mut self, file: File) -> &mut Slot {
        match file {
            File::Navigation => &mut self.navigation,
            File::Zoom => &mut self.zoom,
        }
    }

    fn failed(&mut self, file: File) {
        // The single writer has already taken the failed value. Any pending
        // replacement is newer and must keep its own quiet period.
        let slot = self.slot(file);
        slot.retry = slot.pending.is_none();
        if !self.failures.contains(&file) {
            self.failures.push_back(file);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.navigation
            .pending
            .iter()
            .chain(&self.zoom.pending)
            .map(|write| write.due)
            .min()
    }

    fn needs_poll(&self, now: Instant) -> bool {
        self.active
            || self.zoom.pending.is_some()
            || !self.failures.is_empty()
            || self.deadline().is_some_and(|due| due <= now)
    }

    fn take_ready(&mut self, now: Instant) -> Option<(File, String)> {
        [File::Zoom, File::Navigation].into_iter().find_map(|file| {
            self.slot(file)
                .pending
                .take_if(|write| write.due <= now)
                .map(|write| (file, write.text))
        })
    }

    fn flush(&mut self, now: Instant) {
        for write in self
            .navigation
            .pending
            .iter_mut()
            .chain(&mut self.zoom.pending)
        {
            write.due = now;
        }
    }
}

type Preference<T> = SharedSubject<'static, T, Infallible>;

// Deduplicate before serialization and before starting the quiet period. The
// single writer owns the timer: it can sleep through replacements and flush
// both trailing values synchronously without entering Tokio on the UI thread.
fn preference<T: Clone + PartialEq + Send + 'static>(
    file: File,
    encode: fn(T) -> String,
    writes: Arc<Mutex<Writes>>,
    wake: tokio::sync::mpsc::Sender<()>,
    now: impl Fn() -> Instant + Send + 'static,
) -> Preference<T> {
    let source = Shared::subject::<T, Infallible>();
    let state = writes.clone();
    let mut epoch = false;
    source
        .clone()
        .map(move |value| {
            // Only the owner publishes. Flip the distinct key after a failed
            // write, independently of when the host collects its warning.
            if state.lock().unwrap().slot(file).retry {
                epoch = !epoch;
            }
            (epoch, value)
        })
        .distinct_until_changed()
        .map(move |(_, value)| Pending {
            text: encode(value),
            due: now() + IDLE,
        })
        .subscribe(move |pending| {
            let mut writes = writes.lock().unwrap();
            let slot = writes.slot(file);
            // Also supersede a failure that arrived during encoding.
            slot.retry = false;
            if slot.pending.replace(pending).is_none() {
                let _ = wake.try_send(());
            }
        });
    source
}

struct Preferences {
    navigation: Preference<Checkpoint>,
    zoom: Preference<u16>,
    wake: tokio::sync::mpsc::Sender<()>,
}

impl Preferences {
    fn new(
        writes: &Arc<Mutex<Writes>>,
        wake: tokio::sync::mpsc::Sender<()>,
        now: impl Fn() -> Instant + Clone + Send + 'static,
    ) -> Self {
        Self {
            navigation: preference(
                File::Navigation,
                Checkpoint::encode,
                writes.clone(),
                wake.clone(),
                now.clone(),
            ),
            zoom: preference(
                File::Zoom,
                |percent: u16| percent.to_string(),
                writes.clone(),
                wake.clone(),
                now,
            ),
            wake,
        }
    }
}

pub(super) struct History {
    root: PathBuf,
    restore: VecDeque<Hash>,
    cursor: Option<Hash>,
    pub zoom: Option<u16>,
    writes: Arc<Mutex<Writes>>,
    preferences: Option<Preferences>,
    finished: mpsc::Receiver<()>,
}

pub(super) fn location_key(location: &Location) -> Hash {
    match location {
        Location::Root => unreachable!("the library root has no parent"),
        Location::Folder(folder) => {
            blake3::hash(folder.path.file_name().unwrap().as_encoded_bytes())
        }
        Location::AllGames => blake3::hash(b"\0all"),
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

pub(super) fn game_key(path: &Path) -> Hash {
    let mut hash = blake3::Hasher::new();
    hash.update(b"game\0");
    // Keep the exact legacy bytes, including roots and verbatim prefixes.
    // SQLite alone introduces slash separators in native Windows paths.
    let bytes = path.as_os_str().as_encoded_bytes();
    #[cfg(windows)]
    if bytes.contains(&b'/') {
        let mut native = bytes.to_vec();
        for byte in &mut native {
            if *byte == b'/' {
                *byte = b'\\';
            }
        }
        return hash.update(&native).finalize();
    }
    hash.update(bytes);
    hash.finalize()
}

#[test]
fn absolute_fallback_keeps_the_original_cursor() {
    let root = std::env::current_dir().unwrap();
    let game = root.join("other").join("A.gb");
    let library = root.join("ROMs");
    let fallback = game.strip_prefix(library).unwrap_or(&game);
    let mut old = blake3::Hasher::new();
    old.update(b"game\0");
    old.update(game.as_os_str().as_encoded_bytes());
    assert_eq!(game_key(fallback), old.finalize());
}

#[test]
fn indexed_paths_match_existing_native_game_cursors() {
    let native = Path::new("gb").join("Shelf").join("Game.gb");
    let mut old = blake3::Hasher::new();
    old.update(b"game\0");
    old.update(native.as_os_str().as_encoded_bytes());
    assert_eq!(
        game_key(&Path::new("gb").join("Shelf/Game.gb")),
        old.finalize()
    );
}

impl History {
    pub(super) fn take_step(&mut self) -> Option<(Hash, bool)> {
        let descend = !self.restore.is_empty();
        let key = self.restore.pop_front().or_else(|| self.cursor.take())?;
        Some((key, descend))
    }

    pub fn load(root: &Path, local: &LocalDir, tasks: super::Wake) -> io::Result<Self> {
        let dir = local.dir.clone();
        let navigation = local.path("library");
        let scale = local.path("zoom");
        let (restore, cursor) = read(&navigation).unwrap_or_default();
        let zoom = read_text(&scale, 16)
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|n| (75..=125).contains(n) && n.is_multiple_of(5));
        let writes = Arc::new(Mutex::new(Writes::default()));
        let pending = writes.clone();
        let (wake, mut rx) = tokio::sync::mpsc::channel(1);
        let (done, finished) = mpsc::channel();
        tasks.handle()?.clone().spawn(async move {
            loop {
                let (ready, deadline) = {
                    let mut writes = pending.lock().unwrap();
                    let ready = writes.take_ready(Instant::now());
                    writes.active = ready.is_some();
                    (ready, writes.deadline())
                };
                let Some((file, text)) = ready else {
                    // A new preference, suspension or shutdown interrupts the idle wait.
                    let closed = match deadline {
                        Some(due) => matches!(
                            tokio::time::timeout_at(due.into(), rx.recv()).await,
                            Ok(None)
                        ),
                        None => rx.recv().await.is_none(),
                    };
                    if closed {
                        break;
                    }
                    continue;
                };
                let dir = dir.clone();
                let path = match file {
                    File::Navigation => navigation.clone(),
                    File::Zoom => scale.clone(),
                };
                let result = tokio::task::spawn_blocking(move || write(&dir, &path, &text))
                    .await
                    .unwrap_or_else(|error| Err(io::Error::other(error)));
                {
                    let mut writes = pending.lock().unwrap();
                    writes.active = false;
                    if let Err(error) = result {
                        eprintln!("Could not save launcher history: {}", error.kind());
                        writes.failed(file);
                    }
                }
                tasks.post();
            }
            let _ = done.send(());
        });
        Ok(Self {
            root: root.to_owned(),
            restore,
            cursor,
            zoom,
            preferences: Some(Preferences::new(&writes, wake, Instant::now)),
            writes,
            finished,
        })
    }

    pub(super) fn key(root: &Path, entry: &Entry) -> Hash {
        match entry {
            Entry::Folder(location) => location_key(location),
            Entry::Game(game) => {
                let path = game.path.strip_prefix(root).unwrap_or(&game.path);
                game_key(path)
            }
        }
    }

    pub fn next(&mut self, entries: &[Entry]) -> Option<(usize, bool)> {
        let (key, descend) = self.take_step()?;
        let index = entries.iter().position(|entry| {
            (!descend || !matches!(entry, Entry::Game(_))) && Self::key(&self.root, entry) == key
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
        let checkpoint = Checkpoint {
            folders: parents
                .iter()
                .chain([page])
                .filter(|page| !matches!(page.location, Location::Root))
                .map(|page| location_key(&page.location))
                .collect(),
            cursor: page.selected().map(|entry| Self::key(&self.root, entry)),
        };
        self.preferences
            .as_ref()
            .unwrap()
            .navigation
            .clone()
            .next(checkpoint);
    }

    pub fn set_zoom(&mut self, percent: u16) {
        self.zoom = Some(percent);
        self.preferences.as_mut().unwrap().zoom.next(percent);
    }

    pub fn flush_navigation(&self) {
        let mut writes = self.writes.lock().unwrap();
        if writes.deadline().is_some() {
            writes.flush(Instant::now());
            let _ = self.preferences.as_ref().unwrap().wake.try_send(());
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        let writes = self.writes.lock().unwrap();
        let now = Instant::now();
        // The timer may have expired since the host last polled. Keep a
        // wake scheduled through completion without spinning on slow storage.
        if writes.needs_poll(now) {
            Some(now + Duration::from_millis(30))
        } else {
            writes.deadline()
        }
    }

    pub fn needs_poll(&self) -> bool {
        self.writes.lock().unwrap().needs_poll(Instant::now())
    }

    pub fn take_failure(&self) -> Option<File> {
        self.writes.lock().unwrap().failures.pop_front()
    }

    pub fn shutdown_until(mut self, deadline: Instant) -> io::Result<()> {
        self.flush_navigation();
        self.preferences.take();
        self.finished
            .recv_timeout(
                Duration::from_millis(250).min(deadline.saturating_duration_since(Instant::now())),
            )
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut.into(),
                mpsc::RecvTimeoutError::Disconnected => io::ErrorKind::BrokenPipe.into(),
            })
    }
}

impl Drop for History {
    fn drop(&mut self) {
        if self.preferences.is_none() {
            return;
        }
        self.flush_navigation();
        if !self.needs_poll() {
            return;
        }
        self.preferences.take();
        // History is best effort. Don't let slow storage hold shutdown hostage.
        let _ = self.finished.recv_timeout(Duration::from_millis(250));
    }
}

#[cfg(windows)]
#[test]
fn managed_storage_rejects_junctions_before_creating_catalogs() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path().join("roms");
    let data = home.path().join("data");
    fs::create_dir(&root)?;
    fs::create_dir(&data)?;
    fs::create_dir(home.path().join("target"))?;
    for alias in ["base", ".retroflux"] {
        let output = std::process::Command::new("cmd.exe")
            .current_dir(home.path())
            .args(["/d", "/c", "mklink", "/J", alias, "target"])
            .output()?;
        assert!(output.status.success(), "{output:?}");
        let base = home.path().join(if alias == "base" { "base" } else { "." });
        assert!(LocalDir::new(&root, &base, &data).is_err());
    }
    Ok(())
}

// A Windows junction can look like a directory without being a symlink.
fn plain_directory(path: &Path) -> io::Result<bool> {
    let metadata = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(false);
        }
    }
    Ok(metadata.is_dir())
}

pub(super) struct LocalDir {
    dir: PathBuf,
    id: Hash,
}

impl LocalDir {
    pub fn new(root: &Path, base: &Path, data: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        if !plain_directory(base)? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let library = root.canonicalize()?;
        let dir = base.canonicalize()?.join(".retroflux");
        if dir.starts_with(&library)
            || (data.try_exists()? && dir.starts_with(data.canonicalize()?))
            || (dir.try_exists()? && !plain_directory(&dir)?)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let id = blake3::hash(library.as_os_str().as_encoded_bytes());
        Ok(Self { dir, id })
    }

    pub(super) fn catalog_dir(&self, root: &Path, data: &Path) -> io::Result<Option<PathBuf>> {
        #[cfg(windows)]
        if !plain_directory(root)? || (data.try_exists()? && !plain_directory(data)?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let root = root.canonicalize()?;
        if root.starts_with(&self.dir) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let create = |path: &Path| -> io::Result<()> {
            match fs::create_dir(path) {
                Ok(()) =>
                {
                    #[cfg(unix)]
                    if let Some(parent) = path.parent() {
                        fs::File::open(parent)?.sync_all()?;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e),
            }
            if !plain_directory(path)? {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(())
        };
        if !data.try_exists()? {
            let parent = data.parent().ok_or(io::ErrorKind::InvalidInput)?;
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            let parent = parent.canonicalize()?;
            if parent.starts_with(&root) || parent.starts_with(&self.dir) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            if create(&parent.join(data.file_name().ok_or(io::ErrorKind::InvalidInput)?)).is_err() {
                return Ok(None);
            }
        }
        let data = data.canonicalize()?;
        if data.starts_with(&self.dir) || self.dir.starts_with(&data) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut key = blake3::Hasher::new();
        key.update(self.id.as_bytes());
        key.update(data.as_os_str().as_encoded_bytes());
        let state = self.dir.join(format!("catalog-{}", key.finalize()));
        if !state.try_exists()? && (create(&self.dir).is_err() || create(&state).is_err()) {
            return Ok(None);
        }
        if !plain_directory(&state)? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Some(state))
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

fn write(dir: &Path, path: &Path, state: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    if !plain_directory(dir)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(state.as_bytes())?;
    temp.persist(path)?;
    Ok(())
}
