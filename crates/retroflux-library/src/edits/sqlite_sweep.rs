//! Storage experiment for metadata_sweep's disposable, flat gb system only.
//! No XML export, external edits, general eligibility rules or crash recovery.
//! The same coordinator, physical discovery, writer lock and image installer
//! run on both sides. Pending image paths commit with their text, not in files.
use super::*;
use rusqlite::{Connection, Row, params};
use std::time::Instant;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) struct Store {
    db: Mutex<Connection>,
    file: PathBuf,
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
            db: Mutex::new(open(&file, journal)?),
            file,
        }));
        Ok(())
    }

    /// Report the last checkpoint separately, then verify on a new connection.
    #[doc(hidden)]
    pub fn finish_sqlite_sweep(&self, journal: &str) -> Result<()> {
        let store = self.sweep.as_ref().ok_or("no SQLite sweep")?;
        let mut db = store.db.lock().unwrap();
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
        let db = self
            .sweep
            .as_ref()
            .ok_or("no SQLite sweep")?
            .db
            .lock()
            .unwrap();
        Ok(db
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
    fn run<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> io::Result<T> {
        f(&mut self.db.lock().unwrap()).map_err(io::Error::other)
    }

    pub(crate) fn list(&self) -> io::Result<Gamelist> {
        self.run(|db| {
            let mut stmt = db.prepare(READ)?;
            let games = stmt
                .query_map([], record)?
                .collect::<rusqlite::Result<_>>()?;
            Ok(Gamelist::sweep_games(games))
        })
    }

    pub(super) fn needs(&self, catalog: &Catalog, games: &[Game]) -> io::Result<Vec<MetadataNeed>> {
        self.run(|db| {
            let mut stmt =
                db.prepare_cached("SELECT description IS NULL,pending FROM games WHERE path=?")?;
            let mut needs = Vec::with_capacity(games.len());
            for game in games {
                // The fixture is immutable. A missing row is an invalid run,
                // not a cache miss to hide by skipping or inserting a game.
                let (empty, pending): (bool, Option<String>) =
                    stmt.query_row([key(game)?], |r| Ok((r.get(0)?, r.get(1)?)))?;
                needs.push(if let Some(remote) = pending {
                    MetadataNeed::Artwork(remote)
                } else if empty && !catalog.excluded(&game.system, catalog.check_game(game)?)? {
                    MetadataNeed::Identify
                } else {
                    MetadataNeed::Present
                });
            }
            Ok(needs)
        })
    }

    pub(super) fn publish(
        &self,
        catalog: &Catalog,
        updates: &[(Game, Enrichment, Option<String>)],
    ) -> io::Result<Vec<Game>> {
        if updates.iter().any(|(_, data, _)| data.artwork.is_some()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.run(|db| {
            let tx = db.transaction()?;
            let mut saved = Vec::new();
            for (game, data, remote) in updates {
                if catalog.excluded(&game.system, catalog.check_game(game)?)? {
                    continue;
                }
                let changed = tx.prepare_cached("UPDATE games SET title=?, description=?, pending=? WHERE path=? AND description IS NULL")?
                    .execute(params![data.name, data.description, remote, key(game)?])?;
                if changed == 1 {
                    saved.push(snapshot(&tx, game)?);
                }
            }
            tx.commit()?;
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
        self.run(|db| {
            let path = key(game)?;
            let relative = catalog.check_game(game)?;
            let pending: Option<String> = db
                .prepare_cached("SELECT pending FROM games WHERE path=?")?
                .query_row([path], |r| r.get(0))?;
            if pending.as_deref() != Some(remote) || catalog.excluded(&game.system, relative)? {
                return Ok(false);
            }
            let installed = catalog.install_artwork(game, relative, bytes)?;
            db.prepare_cached("UPDATE games SET pending=NULL WHERE path=?")?
                .execute([path])?;
            Ok(installed)
        })
    }

    pub(super) fn activity(&self, game: &Game, change: Change) -> io::Result<Committed> {
        self.run(|db| {
            let path = key(game)?;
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
            Ok(Committed {
                game: snapshot(db, game)?,
                parent: None,
            })
        })
    }
}
