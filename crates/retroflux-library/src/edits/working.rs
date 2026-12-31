//! Opt-in local working copy. One connection serializes short transactions;
//! only imports and publishers take the per-system file gate. An activity
//! transaction can append a suffix while XML is being written or synced.
use super::*;
use metadata::projection;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::sync::MutexGuard;

mod acquisition;
mod inventory;
mod journal;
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

fn key(path: &Path) -> io::Result<&str> {
    path.to_str()
        .ok_or_else(|| invalid("expected UTF-8 catalog path"))
}

// Only enable on filesystems with stable directory identity and durable
// directory sync. Remounts that change these IDs require explicit recovery.
#[cfg(unix)]
fn identity(path: &Path) -> io::Result<Vec<u8>> {
    use std::os::unix::fs::MetadataExt;
    let info = path.symlink_metadata()?;
    if !info.is_dir() || info.ino() == 0 {
        return Err(invalid("expected a stable library directory"));
    }
    let mut id = info.dev().to_le_bytes().to_vec();
    id.extend(info.ino().to_le_bytes());
    id.extend(path.as_os_str().as_encoded_bytes());
    Ok(id)
}

#[cfg(not(unix))]
fn identity(_: &Path) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}

struct Session(Arc<ownership::Ownership>);
impl Drop for Session {
    fn drop(&mut self) {
        self.0.working.store(false, Ordering::Release);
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
    _lock: fs::File,
    initial_epoch: usize,
    session: Session,
}

impl Catalog {
    /// Experimental, blocking worker API. Supply exclusive, stable, existing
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
            Session(owner)
        };
        catalog.working = Some(Arc::new(
            Store::open(&catalog, state, session, mode).map_err(as_io)?,
        ));
        Ok(catalog)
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
        self.working.as_ref().map_or(Ok(false), |s| s.pending())
    }
}

impl Store {
    fn open(catalog: &Catalog, state: &Path, session: Session, mode: &str) -> Result<Self> {
        let state = state.canonicalize()?;
        let roms = catalog.root.canonicalize()?;
        let data = catalog.data.canonicalize()?;
        if state.starts_with(&roms)
            || state.starts_with(&data)
            || roms.starts_with(&state)
            || data.starts_with(&state)
            || data.starts_with(&roms)
            || roms.starts_with(&data)
        {
            return Err(invalid("catalog directories must be disjoint").into());
        }
        let roots = [identity(&roms)?, identity(&data)?, identity(&state)?];
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(state.join("catalog.lock"))?;
        lock.try_lock()?;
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
        if fresh {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../../../../schemas/es-de/catalog.sql"))?;
            tx.execute_batch("CREATE TABLE binding(roms BLOB, data BLOB, state BLOB) STRICT; PRAGMA user_version=1;")?;
            tx.execute(
                "INSERT INTO binding VALUES(?,?,?)",
                params![roots[0], roots[1], roots[2]],
            )?;
            tx.commit()?;
            lock.set_len(1)?;
            lock.sync_all()?;
            fs::File::open(&state)?.sync_all()?;
        }
        if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? != 1
            || !db.query_row(
                "SELECT roms=? AND data=? AND state=? FROM binding",
                params![roots[0], roots[1], roots[2]],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(invalid("working catalog version or library identity mismatch").into());
        }
        // Only completion keys are ephemeral. A crash leaves the original
        // receipt intact and the ordinary media check finds the synced file.
        db.execute_batch(
            "CREATE TEMP TABLE installed(system TEXT, path TEXT, fill_revision INTEGER,
            PRIMARY KEY(system,path,fill_revision)) WITHOUT ROWID;",
        )?;
        Ok(Self {
            connection: Mutex::new(db),
            state,
            roots,
            gates: Mutex::default(),
            listing: Mutex::default(),
            _lock: lock,
            initial_epoch: session.0.generation.load(Ordering::Acquire),
            session,
        })
    }

    fn check(&self, catalog: &Catalog) -> Result<()> {
        if self.roots
            != [
                identity(&catalog.root.canonicalize()?)?,
                identity(&catalog.data.canonicalize()?)?,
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
        let epoch = self.session.0.generation.load(Ordering::Acquire);
        if gate.ready.load(Ordering::Acquire) != epoch {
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
        match update {
            Update::Activity(change) => self
                .activity(catalog, game, change)
                .map(Some)
                .map_err(as_io),
            // The one-shot API has no durable remote to retry after a crash.
            Update::Enrich(data) if data.artwork.is_some() => {
                Err(io::ErrorKind::Unsupported.into())
            }
            Update::Enrich(data) => self
                .fill(catalog, &game.system, [(game, data, None)])
                .map(|mut games| games.pop().map(|game| Committed { game, parent: None }))
                .map_err(as_io),
        }
    }

    fn activity(&self, catalog: &Catalog, game: &Game, change: Change) -> Result<Committed> {
        let relative = catalog.check_game(game)?;
        let system = &game.system;
        let edits = change.edits(relative)?;
        self.ensure(catalog, system)?;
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
