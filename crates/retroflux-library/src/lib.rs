//! Headless ES-DE library access. Supply trusted, stable ROM and
//! data roots. Content beneath them is data, never launch configuration.
//! Catalog operations do blocking I/O; run them on a worker, not in a view.

#[cfg(feature = "metadata-bench")]
#[doc(hidden)]
pub mod acquisition_stats;
pub mod collections;
mod compression;
mod discovery;
mod edits;
mod media;
mod metadata;
mod ownership;
mod playlists;
pub mod systems;

use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::{fs, time::SystemTime};

pub use compression::{content_extension, content_stem, is_compressed};
pub use edits::working::browse::{AllGamesView, GameCard, GameOrder, GameScope};
pub use edits::{Change, Committed, Enrichment, MetadataNeed};
pub use media::{Media, MediaKey};
use metadata::Gamelist;
pub use metadata::Metadata;
pub use ownership::MetadataLease;

/// A physical system directory. Its ID, display name and theme key need
/// not be the same. Nonstandard systems retain their literal folder name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct System {
    pub id: String,
    pub name: String,
    pub theme: String,
    pub root: PathBuf,
    pub media: PathBuf,
}

impl System {
    pub fn new(root: PathBuf, data_dir: PathBuf) -> Self {
        let folder = root.file_name().unwrap_or_default().to_string_lossy();
        let (id, name, theme) = systems::lookup(&folder)
            .map(|s| (s.id, s.name, s.theme))
            .unwrap_or((&folder, &folder, &folder));
        Self {
            id: id.into(),
            name: name.into(),
            theme: theme.into(),
            media: data_dir.join("downloaded_media").join(id),
            root,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub name: String,
    pub path: PathBuf,
    pub system: Arc<System>,
    pub metadata: Metadata,
}

impl Game {
    pub fn new(path: PathBuf, system: Arc<System>) -> Self {
        Self::with_metadata(path, system, Metadata::default())
    }

    fn with_metadata(path: PathBuf, system: Arc<System>, metadata: Metadata) -> Self {
        let name = metadata
            .get("name")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                content_stem(&path)
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        Self {
            name,
            path,
            system,
            metadata,
        }
    }

    pub fn is_favorite(&self) -> bool {
        self.metadata.is_favorite()
    }

    pub fn play_count(&self) -> u64 {
        self.metadata.play_count()
    }

    pub fn play_time(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            self.metadata
                .get("playtime")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        )
    }

    /// Local date and time, as recorded by the player.
    pub fn last_played(&self) -> Option<chrono::NaiveDateTime> {
        chrono::NaiveDateTime::parse_from_str(self.metadata.get("lastplayed")?, edits::TIMESTAMP)
            .ok()
    }

    pub fn sort_title(&self) -> &str {
        self.metadata
            .get("sortname")
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub name: String,
    pub path: PathBuf,
    pub system: Arc<System>,
    pub metadata: Metadata,
    /// A physical descendant validated against the listing’s visibility and format filters.
    pub linked_game: Option<Box<Game>>,
}

impl Folder {
    fn with_metadata(path: PathBuf, system: Arc<System>, metadata: Metadata) -> Self {
        let name = metadata
            .get("name")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        Self {
            name,
            path,
            system,
            metadata,
            linked_game: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Folder(Folder),
    Game(Game),
}

impl Entry {
    pub fn name(&self) -> &str {
        match self {
            Self::Folder(folder) => &folder.name,
            Self::Game(game) => &game.name,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ListingOptions {
    /// Defaults to `ES-DE` beside the ROM directory.
    pub data_dir: Option<PathBuf>,
}

/// A SQLite catalog. Clones share the connection and the latest system listing.
#[derive(Clone)]
pub struct Catalog {
    root: PathBuf,
    data: PathBuf,
    storage: Storage,
    eligibility: Arc<Mutex<Option<metadata::Eligibility>>>,
    owner: Arc<OnceLock<Arc<ownership::Ownership>>>,
    #[cfg(test)]
    on_save: fn(edits::SavePoint<'_>),
}

#[derive(Clone)]
enum Storage {
    Persistent(Arc<edits::working::Store>),
    Memory(Arc<Mutex<Option<edits::working::Store>>>),
}

impl Catalog {
    /// A lazy in-memory SQLite catalog for ad-hoc readers and tools.
    /// Edits export synchronously. Use `open_working` for durable sessions.
    pub fn new(root: PathBuf, options: ListingOptions) -> Self {
        let data = options
            .data_dir
            .unwrap_or_else(|| root.parent().unwrap_or(&root).join("ES-DE"));
        Self {
            root,
            data,
            storage: Storage::Memory(Arc::default()),
            eligibility: Arc::default(),
            owner: Arc::default(),
            #[cfg(test)]
            on_save: |_| {},
        }
    }

    fn persistent(&self) -> Option<&Arc<edits::working::Store>> {
        match &self.storage {
            Storage::Persistent(store) => Some(store),
            Storage::Memory(_) => None,
        }
    }

    /// Should the scheduler batch local commits before installing images?
    pub fn defers_publication(&self) -> bool {
        self.persistent().is_some()
    }

    /// Publish the currently pending prefix, then persist deferred browse data.
    pub fn checkpoint(&self) -> io::Result<()> {
        self.persistent()
            .map_or(Ok(()), |store| store.checkpoint(self))
    }

    /// ROM root, using the original spelling supplied by the caller.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn data_dir(&self) -> &Path {
        &self.data
    }

    /// Cheap shortcut availability check; never parse all systems to build the root page.
    pub fn has_activity(&self) -> bool {
        if let Some(store) = self.persistent()
            && store.pending().unwrap_or(true)
        {
            return true;
        }
        directory(&self.data.join("gamelists")).unwrap_or(false)
    }

    /// Force the next metadata read on any clone to refresh from disk, even
    /// when the gamelist size and modification time haven't changed. Existing
    /// snapshots stay valid. Do not wait for a worker parsing XML on reload.
    pub fn invalidate(&self) {
        // No read can start parsing until it has initialized ownership.
        if let Some(owner) = self.owner.get() {
            owner.generation.fetch_add(1, Ordering::Release);
        }
    }

    fn gamelist(&self, system: &System) -> io::Result<Arc<Gamelist>> {
        self.with_store(|store| {
            if !self.defers_publication() {
                // Untrusted links cannot supply metadata or hide physical ROMs.
                let path = Path::new("gamelists").join(&system.id).join("gamelist.xml");
                if regular(&self.data, &path)?.is_none() {
                    return Ok(Arc::default());
                }
            }
            store.list(self, system)
        })
    }
}

// Paths derived from a collection, history or metadata may only name ordinary
// descendants. The caller keeps the roots stable during access (no TOCTOU guard).
fn visible(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path.components().all(|part| {
            matches!(part, Component::Normal(name)
        if !name.as_encoded_bytes().starts_with(b".") && name != "__MACOSX")
        })
}

fn directory(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(meta.is_dir()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn regular(base: &Path, relative: &Path) -> io::Result<Option<fs::Metadata>> {
    if !visible(relative) {
        return Ok(None);
    }
    let mut path = base.to_owned();
    let mut parts = relative.iter().peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        if parts.peek().is_none() {
            return match path.symlink_metadata() {
                Ok(meta) => Ok(meta.is_file().then_some(meta)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            };
        }
        if !directory(&path)? {
            break;
        }
    }
    Ok(None)
}

fn text(path: &Path) -> io::Result<String> {
    const LIMIT: u64 = 1024 * 1024;
    let mut data = String::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(data)
}

fn supported(path: &Path, extensions: &[&str]) -> bool {
    content_extension(path).is_some_and(|ext| {
        extensions
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(ext))
    })
}

#[cfg(test)]
mod tests;
