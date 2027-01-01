//! SQLite working copy. One connection serializes short transactions;
//! only imports and publishers take the per-system file gate. An activity
//! transaction can append a suffix while XML is being written or synced.
use super::*;
use metadata::projection;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::sync::MutexGuard;

mod acquisition;
pub(crate) mod browse;
mod inventory;
mod journal;
mod memberships;
mod migration;
mod publication;
#[cfg(test)]
mod tests;

type Failure = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Failure>;

fn as_io(error: Failure) -> io::Error {
    error
        .downcast::<io::Error>()
        .map_or_else(io::Error::other, |e| *e)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn require_one(count: usize) -> Result<()> {
    if count != 1 {
        return Err(io::Error::new(io::ErrorKind::WouldBlock, "catalog snapshot changed").into());
    }
    Ok(())
}

fn key(path: &Path) -> io::Result<std::borrow::Cow<'_, str>> {
    projection::path_key(path).ok_or_else(|| invalid("expected UTF-8 catalog path"))
}

use platform::identity;

struct Session {
    owner: Arc<ownership::Ownership>,
    exclusive: bool,
    lock: Option<fs::File>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // A concurrent fork can keep the descriptor alive until exec. Release
        // the lock explicitly before allowing another local writer to open.
        if let Some(lock) = &self.lock {
            let _ = lock.unlock();
        }
        if self.exclusive {
            self.owner.working.store(false, Ordering::Release);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Refresh {
    Browse,
    Index,
    Force,
}

#[derive(Default)]
struct Gate {
    files: Mutex<()>,
    ready: AtomicUsize,
}

pub(crate) struct Store {
    connection: Mutex<Connection>,
    state: PathBuf,
    roots: [Vec<u8>; 3],
    gates: Mutex<HashMap<String, Arc<Gate>>>,
    listing: Mutex<Option<publication::Listing>>,
    initial_epoch: usize,
    browse_epoch: AtomicUsize,
    descriptions: Mutex<browse::Descriptions>,
    indexing: Mutex<()>,
    // Drop the SQLite connection before releasing either writer lock.
    session: Session,
}

impl Catalog {
    /// Blocking worker API. Supply exclusive, stable, existing
    /// directories and a dedicated private state directory. Drop every clone
    /// after a successful flush before handing the library to another writer.
    pub fn open_working(root: PathBuf, options: ListingOptions, state: &Path) -> io::Result<Self> {
        Self::open_mode(root, options, state, "wal")
    }

    fn open_mode(
        root: PathBuf,
        options: ListingOptions,
        state: &Path,
        mode: &str,
    ) -> io::Result<Self> {
        let mut catalog = Self::new(root, options);
        let session = {
            let _writer = catalog.lock_writer()?;
            let owner = catalog.ownership()?.clone();
            owner.working.store(true, Ordering::Release);
            owner.generation.fetch_add(1, Ordering::Release);
            Session {
                owner,
                exclusive: true,
                lock: None,
            }
        };
        catalog.storage = Storage::Persistent(Arc::new(
            Store::open(&catalog, state, session, mode).map_err(as_io)?,
        ));
        Ok(catalog)
    }

    // Tools without private storage use the same schema and journal in memory.
    // Serialize synchronous exports with other handles on this physical tree;
    // after a failed edit, discard the unexported snapshot, never replay it.
    pub(crate) fn with_store<T>(&self, run: impl FnOnce(&Store) -> io::Result<T>) -> io::Result<T> {
        let slot = match &self.storage {
            Storage::Persistent(store) => return run(store),
            Storage::Memory(slot) => slot,
        };
        let _writer = self.lock_writer()?;
        let mut slot = slot
            .lock()
            .map_err(|_| invalid("interrupted library operation"))?;
        if slot.is_none() {
            *slot = Some(Store::memory(self.ownership()?.clone()).map_err(as_io)?);
        }
        let generation = &self.ownership()?.generation;
        let epoch = generation.load(Ordering::Acquire);
        let result = run(slot.as_ref().unwrap());
        // Synchronous publication invalidates the now-redundant journal.
        if result.is_err() || epoch != generation.load(Ordering::Acquire) {
            *slot = None;
        }
        result
    }

    /// Durable local changes are not portable until this succeeds. Stop
    /// producers before handoff; a concurrent commit can leave a new suffix.
    pub fn flush_working(&self) -> io::Result<()> {
        self.checkpoint()?;
        if self.publication_pending()? {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "new edits pending publication",
            ));
        }
        Ok(())
    }

    /// Check whether any system still needs portable publication.
    pub fn publication_pending(&self) -> io::Result<bool> {
        self.persistent().map_or(Ok(false), |s| s.pending())
    }
}

impl Store {
    fn open(catalog: &Catalog, state: &Path, mut session: Session, mode: &str) -> Result<Self> {
        // Keep the supplied Windows location for subsequent no-follow checks,
        // independent of any later change to the working directory.
        #[cfg(windows)]
        let state_root = std::path::absolute(state)?;
        let (state, state_id) = platform::storage_root(state)?;
        let (roms, roms_id) = platform::storage_root(&catalog.root)?;
        let (data, data_id) = platform::storage_root(&catalog.data)?;
        if state.starts_with(&roms)
            || state.starts_with(&data)
            || roms.starts_with(&state)
            || data.starts_with(&state)
            || data.starts_with(&roms)
            || roms.starts_with(&data)
        {
            return Err(invalid("catalog directories must be disjoint").into());
        }
        let roots = [roms_id, data_id, state_id];
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(state.join("catalog.lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        let lock = session.lock.insert(lock);
        let path = state.join("catalog.sqlite");
        let fresh = !path.try_exists()?;
        if fresh && lock.metadata()?.len() != 0 {
            return Err(invalid("missing working catalog").into());
        }
        let mut db = Connection::open(&path)?;
        let journal: String = db.query_row(
            match mode {
                "wal" => "PRAGMA journal_mode=WAL",
                "delete" => "PRAGMA journal_mode=DELETE",
                _ => return Err(invalid("unknown journal mode").into()),
            },
            [],
            |r| r.get(0),
        )?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA synchronous=EXTRA; PRAGMA trusted_schema=OFF; PRAGMA cache_size=-768;",
        )?;
        if journal != mode
            || db.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0))? != 3
            || !db.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))?
        {
            return Err(invalid("required SQLite durability unavailable").into());
        }
        #[cfg(feature = "metadata-bench")]
        if fresh && mode == "wal" {
            crate::acquisition_stats::trace_wal(&mut db)?;
        }
        migration::open(&mut db, fresh, &roots)?;
        if fresh {
            lock.set_len(1)?;
            lock.sync_all()?;
            platform::sync_directory(&state)?;
        }
        #[cfg(windows)]
        let state = state_root;
        Self::initialize(session, db, state, roots)
    }

    fn memory(owner: Arc<ownership::Ownership>) -> Result<Self> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
        let roots = Default::default();
        migration::open(&mut db, true, &roots)?;
        Self::initialize(
            Session {
                owner,
                exclusive: false,
                lock: None,
            },
            db,
            PathBuf::new(),
            roots,
        )
    }

    fn initialize(
        session: Session,
        db: Connection,
        state: PathBuf,
        roots: [Vec<u8>; 3],
    ) -> Result<Self> {
        // Only completion keys are ephemeral. A crash leaves the original
        // receipt intact and the ordinary media check finds the synced file.
        db.execute_batch(
            "CREATE TEMP TABLE installed(entry_id INTEGER PRIMARY KEY, fill_revision INTEGER NOT NULL);",
        )?;
        Ok(Self {
            connection: Mutex::new(db),
            state,
            roots,
            gates: Mutex::default(),
            listing: Mutex::default(),
            indexing: Mutex::default(),
            descriptions: Mutex::default(),
            browse_epoch: AtomicUsize::new(session.owner.generation.load(Ordering::Acquire)),
            initial_epoch: session.owner.generation.load(Ordering::Acquire),
            session,
        })
    }

    fn check(&self, catalog: &Catalog) -> Result<()> {
        if self.session.exclusive
            && self.roots
                != [
                    platform::storage_root(&catalog.root)?.1,
                    platform::storage_root(&catalog.data)?.1,
                    identity(&self.state)?,
                ]
        {
            return Err(invalid("library storage changed; reopen required").into());
        }
        Ok(())
    }

    // Don't force a potentially slow import for an unrelated activity save.
    // Always take the connection before the listing, including on cache hits.
    fn index_system(&self, db: &mut Connection, id: &str) -> Result<()> {
        if let Some(listing) = self.listing.lock().unwrap().as_mut()
            && listing.id == id
        {
            listing.index(db)?;
        }
        Ok(())
    }

    fn indexed_db(&self, id: &str) -> Result<MutexGuard<'_, Connection>> {
        let mut db = self.db()?;
        self.index_system(&mut db, id)?;
        Ok(db)
    }

    fn db(&self) -> Result<MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| invalid("interrupted working transaction").into())
    }

    pub(crate) fn checkpoint(&self, catalog: &Catalog) -> io::Result<()> {
        self.flush(catalog).map_err(as_io)?;
        self.flush_installed().map_err(as_io)?;
        let mut db = self.db().map_err(as_io)?;
        if let Some(listing) = self.listing.lock().unwrap().as_mut() {
            listing.index(&mut db).map_err(as_io)?;
        }
        Ok(())
    }

    pub(crate) fn pending(&self) -> io::Result<bool> {
        self.db()
            .map_err(as_io)?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM systems WHERE revision>published_through)",
                [],
                |r| r.get(0),
            )
            .map_err(io::Error::other)
    }

    fn ensure(&self, catalog: &Catalog, system: &System) -> Result<Arc<Gate>> {
        self.ensure_for(catalog, system, Refresh::Index)
    }

    fn ensure_for(&self, catalog: &Catalog, system: &System, mode: Refresh) -> Result<Arc<Gate>> {
        self.check(catalog)?;
        let gate = self
            .gates
            .lock()
            .unwrap()
            .entry(system.id.clone())
            .or_default()
            .clone();
        let epoch = self.session.owner.generation.load(Ordering::Acquire);
        if !catalog.defers_publication() {
            // Short-lived handles don't own the portable tree between calls.
            // Check its stamp on reads; a reload must bypass a matching stamp.
            let ready = gate.ready.load(Ordering::Acquire);
            self.refresh(
                catalog,
                system,
                if ready != epoch || mode == Refresh::Force {
                    Refresh::Force
                } else {
                    Refresh::Index
                },
            )?;
            gate.ready.store(epoch, Ordering::Release);
        } else if gate.ready.load(Ordering::Acquire) != epoch {
            let _guard = gate
                .files
                .lock()
                .map_err(|_| invalid("interrupted publication"))?;
            let previous = gate.ready.load(Ordering::Acquire);
            if previous != epoch {
                catalog.check_system(system)?;
                if !directory(&system.root)? {
                    return Err(io::Error::from(io::ErrorKind::NotFound).into());
                }
                let refresh = if epoch == self.initial_epoch {
                    mode
                } else {
                    Refresh::Force
                };
                self.refresh(catalog, system, refresh)?;
                gate.ready.store(epoch, Ordering::Release);
            }
        }
        Ok(gate)
    }

    pub(crate) fn list(&self, catalog: &Catalog, system: &System) -> io::Result<Arc<Gamelist>> {
        self.ensure_for(catalog, system, Refresh::Browse)
            .map_err(as_io)?;
        let mut db = self.db().map_err(as_io)?;
        let mut listing = self.listing.lock().unwrap();
        if let Some(current) = listing.as_ref()
            && current.id == system.id
        {
            return Ok(current.list.clone());
        }
        let cache = publication::Listing::evict(&mut listing, &mut db);
        let list = Arc::new(projection::load(&db, &system.id).map_err(io::Error::other)?);
        if cache {
            *listing = Some(publication::Listing::indexed(&system.id, list.clone()));
        }
        Ok(list)
    }

    // Invalidate under the same connection lock as the transaction.
    fn changed(&self, system: &str) {
        let mut listing = self.listing.lock().unwrap();
        if listing.as_ref().is_some_and(|current| current.id == system) {
            *listing = None;
        }
    }

    fn advance(db: &Connection, system: &str) -> Result<i64> {
        Ok(db.query_row("UPDATE systems SET revision=revision+1 WHERE system=? AND xml_state!='unread' RETURNING revision",[system],|r|r.get(0))?)
    }

    pub(super) fn save(
        &self,
        catalog: &Catalog,
        game: &Game,
        update: Update<'_>,
    ) -> io::Result<Option<Committed>> {
        let (mut committed, image) = match update {
            Update::Activity(change) => (
                Some(self.activity(catalog, game, change).map_err(as_io)?),
                None,
            ),
            Update::Enrich(data) => {
                if catalog.defers_publication() && data.artwork.is_some() {
                    // The one-shot API has no durable remote to retry after a crash.
                    return Err(io::ErrorKind::Unsupported.into());
                }
                let mut games = self
                    .fill(catalog, &game.system, [(game, data, None)], None)
                    .map_err(as_io)?;
                let Some(game) = games.pop() else {
                    return Ok(None);
                };
                let image = data
                    .artwork
                    .as_ref()
                    .map(|bytes| {
                        if bytes.is_empty() {
                            return Err(io::ErrorKind::InvalidInput.into());
                        }
                        catalog.stage_artwork(&game, Catalog::game_path(&game)?, bytes)
                    })
                    .transpose()?;
                (Some(Committed { game, parent: None }), image)
            }
        };
        if !catalog.defers_publication() {
            let path = Catalog::game_path(game)?;
            let changes = self
                .publish_prefix(catalog, &game.system, image, None)
                .map_err(as_io)?;
            // Export may introduce the ES-DE default name for a new record.
            if let Some(saved) = &mut committed {
                saved.game.metadata = changes
                    .get(path, false)
                    .cloned()
                    .unwrap_or_else(|| Metadata::empty(false));
                if let Some(parent) = &mut saved.parent {
                    parent.metadata = changes
                        .get(path.parent().unwrap(), true)
                        .cloned()
                        .unwrap_or_else(|| Metadata::empty(true));
                }
            }
        }
        Ok(committed)
    }

    fn activity(&self, catalog: &Catalog, game: &Game, change: Change) -> Result<Committed> {
        let relative = catalog.check_game(game)?;
        let system = &game.system;
        let edits = change.edits(relative)?;
        self.ensure_for(
            catalog,
            system,
            if catalog.defers_publication() {
                Refresh::Index
            } else {
                Refresh::Force
            },
        )?;
        #[cfg(feature = "metadata-bench")]
        let start = std::time::Instant::now();
        let mut db = self.db()?;
        #[cfg(feature = "metadata-bench")]
        crate::acquisition_stats::waited(start.elapsed());
        self.index_system(&mut db, &system.id)?;
        let tx = db.transaction()?;
        let revision = Self::advance(&tx, &system.id)?;
        let metadata = journal::append(&tx, &system.id, revision, &edits[0], false)?;
        let parent = if let Some(edit) = edits.get(1) {
            let updated = journal::append(&tx, &system.id, revision, edit, false)?;
            Some(Folder::with_metadata(
                system.root.join(edit.path),
                system.clone(),
                updated,
            ))
        } else {
            None
        };
        tx.commit()?;
        self.changed(&system.id);
        Ok(Committed {
            game: Game::with_metadata(game.path.clone(), system.clone(), metadata),
            parent,
        })
    }
}
