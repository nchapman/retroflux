//! Storage experiment for metadata_sweep's disposable, flat gb system only.
//! No XML export, external edits, general eligibility rules or crash recovery.
//! The same coordinator, physical discovery, writer lock and image installer
//! run on both sides. Pending image paths commit with their text, not in files.
use super::*;
use rusqlite::{Connection, Row, params};
use std::collections::BTreeMap;
use std::time::Instant;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) struct Store {
    state: Mutex<State>,
    file: PathBuf,
}

// Keep only receipt keys, never image bytes or an open transaction between
// worker results. The files themselves have already been synced and installed.
const MAX_COMPLETED: usize = 64;

struct State {
    db: Connection,
    completed: BTreeMap<String, String>,
    text_commits: usize,
    cleanup_commits: usize,
    activity_commits: usize,
    cleared: usize,
}

impl State {
    // Attach completed receipts to the next text commit. Keep the entire
    // buffer on any failure, including a failed COMMIT, for a later retry.
    fn commit_batch<T>(&mut self, write: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let tx = self.db.transaction()?;
        if !self.completed.is_empty() {
            let mut clear =
                tx.prepare_cached("UPDATE games SET pending=NULL WHERE path=? AND pending=?")?;
            for (path, remote) in &self.completed {
                if clear.execute([path, remote])? != 1 {
                    return Err("unexpected receipt in sweep fixture".into());
                }
            }
        }
        let result = write(&tx)?;
        tx.commit()?;
        self.cleared += self.completed.len();
        self.completed.clear();
        Ok(result)
    }

    fn flush(&mut self) -> Result<()> {
        if !self.completed.is_empty() {
            self.commit_batch(|_| Ok(()))?;
            self.cleanup_commits += 1;
        }
        Ok(())
    }
}

fn open(file: &Path, journal: &str) -> Result<Connection> {
    let db = Connection::open(file)?;
    let actual: String = db.query_row(
        match journal {
            "wal" => "PRAGMA journal_mode=WAL",
            "delete" => "PRAGMA journal_mode=DELETE",
            _ => return Err("expected wal or delete".into()),
        },
        [],
        |r| r.get(0),
    )?;
    if actual != journal {
        return Err(format!("requested {journal}, got {actual}").into());
    }
    // EXTRA includes the directory sync in DELETE mode and equals FULL in WAL.
    db.execute_batch("PRAGMA synchronous=EXTRA; PRAGMA cache_size=-2048;")?;
    Ok(db)
}

impl Catalog {
    /// Only the sweep's freshly generated fixture is supported. Create a new
    /// database, never open a user-supplied or previously populated database.
    #[doc(hidden)]
    pub fn import_sqlite_sweep(&mut self, home: &tempfile::TempDir, journal: &str) -> Result<()> {
        if self.root != home.path().join("roms") || self.data != home.path().join("ES-DE") {
            return Err("expected the disposable sweep layout".into());
        }
        let file = home.path().join("sweep.db");
        fs::File::create_new(&file)?;
        let mut db = open(&file, journal)?;
        let tx = db.transaction()?;
        tx.execute_batch(
            "CREATE TABLE games (
            path TEXT PRIMARY KEY NOT NULL, title TEXT NOT NULL, description TEXT,
            favorite INTEGER NOT NULL DEFAULT 0, plays INTEGER NOT NULL DEFAULT 0,
            lastplayed TEXT NOT NULL DEFAULT '0', pending TEXT
        ); CREATE INDEX titles ON games(title);",
        )?;
        {
            let mut insert =
                tx.prepare("INSERT INTO games(path,title,description) VALUES(?,?,?)")?;
            for game in self.metadata_games(&["gb"], Some("gb")) {
                let game = game?;
                insert.execute(params![key(&game)?, game.name, game.metadata.description()])?;
            }
        }
        tx.commit()?;
        db.close().map_err(|(_, e)| e)?;
        *self.cache.lock().unwrap() = None;
        self.sweep = Some(Arc::new(Store {
            state: Mutex::new(State {
                db: open(&file, journal)?,
                completed: BTreeMap::new(),
                text_commits: 0,
                cleanup_commits: 0,
                activity_commits: 0,
                cleared: 0,
            }),
            file,
        }));
        Ok(())
    }

    /// Drain the last partial batch inside the timed interval. Returns commit
    /// counts for text, cleanup-only and activity, plus total receipts cleared.
    #[doc(hidden)]
    pub fn flush_sqlite_sweep(&self) -> Result<(usize, usize, usize, usize)> {
        let store = self.sweep.as_ref().ok_or("no SQLite sweep")?;
        let mut state = store.state.lock().unwrap();
        state.flush()?;
        Ok((
            state.text_commits,
            state.cleanup_commits,
            state.activity_commits,
            state.cleared,
        ))
    }

    /// Report the last checkpoint separately, then verify on a new connection.
    #[doc(hidden)]
    pub fn finish_sqlite_sweep(&self, journal: &str) -> Result<()> {
        let store = self.sweep.as_ref().ok_or("no SQLite sweep")?;
        let mut state = store.state.lock().unwrap();
        assert!(
            state.completed.is_empty(),
            "flush the timed sweep before verification"
        );
        let db = &mut state.db;
        let start = Instant::now();
        let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        assert_eq!(busy, 0);
        let checkpoint = start.elapsed();
        *db = open(&store.file, journal)?;
        println!(
            "checkpoint={checkpoint:.3?}; database={} bytes",
            store.file.metadata()?.len()
        );
        let integrity: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        assert_eq!(integrity, "ok");
        let pending: i64 = db.query_row(
            "SELECT count(*) FROM games WHERE pending IS NOT NULL",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(pending, 0);
        Ok(())
    }

    /// Count matching titles, not the cost of constructing or rendering a page.
    #[doc(hidden)]
    pub fn sqlite_sweep_matches(&self, pattern: &str) -> Result<usize> {
        let store = self.sweep.as_ref().ok_or("no SQLite sweep")?;
        let state = store.state.lock().unwrap();
        Ok(state
            .db
            .prepare_cached("SELECT count(*) FROM games WHERE title GLOB ?")?
            .query_row([pattern], |r| r.get::<_, i64>(0))?
            .try_into()?)
    }
}

fn key(game: &Game) -> io::Result<&str> {
    let path = Catalog::game_path(game)?;
    if game.system.id != "gb" || path.components().count() != 1 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    path.to_str()
        .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

const READ: &str = "SELECT path,title,description,favorite,plays,lastplayed FROM games";

fn record(row: &Row<'_>) -> rusqlite::Result<(PathBuf, Metadata)> {
    let path: String = row.get(0)?;
    let title: String = row.get(1)?;
    let desc: Option<String> = row.get(2)?;
    let favorite: bool = row.get(3)?;
    let plays: i64 = row.get(4)?;
    let last: String = row.get(5)?;
    Ok((
        path.into(),
        Metadata::sweep_fields(&[
            ("name", &title),
            ("desc", desc.as_deref().unwrap_or_default()),
            ("favorite", if favorite { "true" } else { "false" }),
            ("playcount", &plays.to_string()),
            ("lastplayed", &last),
        ]),
    ))
}

fn snapshot(db: &Connection, game: &Game) -> Result<Game> {
    let (_, metadata) = db
        .prepare_cached(&format!("{READ} WHERE path=?"))?
        .query_row([key(game)?], record)?;
    Ok(Game::with_metadata(
        game.path.clone(),
        game.system.clone(),
        metadata,
    ))
}

impl Store {
    fn run<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> io::Result<T> {
        f(&mut self.state.lock().unwrap()).map_err(io::Error::other)
    }

    pub(crate) fn list(&self) -> io::Result<Gamelist> {
        self.run(|state| {
            let mut stmt = state.db.prepare(READ)?;
            let games = stmt
                .query_map([], record)?
                .collect::<rusqlite::Result<_>>()?;
            Ok(Gamelist::sweep_games(games))
        })
    }

    pub(super) fn needs(&self, catalog: &Catalog, games: &[Game]) -> io::Result<Vec<MetadataNeed>> {
        let mut needs = self.run(|state| {
            // One read snapshot per preflight, not one lock cycle per row.
            let tx = state.db.transaction()?;
            let mut stmt =
                tx.prepare_cached("SELECT description IS NULL,pending FROM games WHERE path=?")?;
            let mut needs = Vec::with_capacity(games.len());
            for game in games {
                // The fixture is immutable. A missing row is an invalid run,
                // not a cache miss to hide by skipping or inserting a game.
                let path = key(game)?;
                if state.completed.contains_key(path) {
                    needs.push(MetadataNeed::Present);
                    continue;
                }
                let (empty, pending): (bool, Option<String>) =
                    stmt.query_row([path], |r| Ok((r.get(0)?, r.get(1)?)))?;
                needs.push(if let Some(remote) = pending {
                    MetadataNeed::Artwork(remote)
                } else if empty {
                    MetadataNeed::Identify
                } else {
                    MetadataNeed::Present
                });
            }
            drop(stmt);
            tx.commit()?;
            Ok(needs)
        })?;
        // Keep the same catalog writer as the XML path, but don't pin a
        // SQLite snapshot or connection across filesystem probes.
        for (game, need) in games.iter().zip(&mut needs) {
            if *need == MetadataNeed::Identify
                && catalog.excluded(&game.system, catalog.check_game(game)?)?
            {
                *need = MetadataNeed::Present;
            }
        }
        Ok(needs)
    }

    pub(super) fn publish(
        &self,
        catalog: &Catalog,
        updates: &[(Game, Enrichment, Option<String>)],
    ) -> io::Result<Vec<Game>> {
        if updates.iter().any(|(_, data, _)| data.artwork.is_some()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut eligible = Vec::new();
        for update in updates {
            let game = &update.0;
            if !catalog.excluded(&game.system, catalog.check_game(game)?)? {
                eligible.push(update);
            }
        }
        if eligible.is_empty() {
            return Ok(Vec::new());
        }
        self.run(|state| {
            let saved = state.commit_batch(|db| {
                let mut update = db.prepare_cached(
                    "UPDATE games SET title=?, description=?, pending=? WHERE path=? AND description IS NULL",
                )?;
                let mut saved = Vec::new();
                for (game, data, remote) in eligible {
                    if update.execute(params![data.name, data.description, remote, key(game)?])? == 1 {
                        saved.push(snapshot(db, game)?);
                    }
                }
                Ok(saved)
            })?;
            state.text_commits += 1;
            Ok(saved)
        })
    }

    pub(super) fn artwork(
        &self,
        catalog: &Catalog,
        game: &Game,
        remote: &str,
        bytes: &[u8],
    ) -> io::Result<bool> {
        let path = key(game)?;
        let matches = self.run(|state| {
            if state.completed.len() >= MAX_COMPLETED {
                state.flush()?;
            }
            if state.completed.contains_key(path) {
                return Ok(false);
            }
            let pending: Option<String> = state
                .db
                .prepare_cached("SELECT pending FROM games WHERE path=?")?
                .query_row([path], |r| r.get(0))?;
            Ok(pending.as_deref() == Some(remote))
        })?;
        // The caller holds the catalog writer throughout installation, so
        // no publisher can replace this receipt while the connection is free.
        if !matches {
            return Ok(false);
        }
        let relative = catalog.check_game(game)?;
        if catalog.excluded(&game.system, relative)?
            || !catalog.install_artwork(game, relative, bytes)?
        {
            return Ok(false);
        }
        self.state
            .lock()
            .unwrap()
            .completed
            .insert(path.to_owned(), remote.to_owned());
        Ok(true)
    }

    pub(super) fn activity(&self, game: &Game, change: Change) -> io::Result<Committed> {
        self.run(|state| {
            let path = key(game)?;
            // User actions must commit immediately, independent of bulk work.
            let db = state.db.transaction()?;
            let rows = match change {
                Change::Favorite(on) => db.execute(
                    "UPDATE games SET favorite=? WHERE path=?",
                    params![on, path],
                )?,
                Change::Started(when) => {
                    let when = DateTime::<Local>::from(when).format(TIMESTAMP).to_string();
                    db.execute(
                        "UPDATE games SET plays=plays+1,lastplayed=? WHERE path=?",
                        params![when, path],
                    )?
                }
                Change::Finished(..) => return Err("not part of the sweep".into()),
            };
            if rows != 1 {
                return Err("activity target missing from sweep fixture".into());
            }
            let game = snapshot(&db, game)?;
            db.commit()?;
            state.activity_commits += 1;
            Ok(Committed { game, parent: None })
        })
    }
}
