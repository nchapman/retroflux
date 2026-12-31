//! Physical observations from one complete read_folder, including flattened folders.
use super::*;
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
pub(crate) struct Scan {
    generation: i64,
    revision: i64,
    prefix: String,
    listed: HashSet<PathBuf>,
    // Keep adjacent games on nearby SQLite pages. Random INSERT order
    // makes a fill of neighboring paths dirty pages across the whole system.
    children: BTreeMap<PathBuf, Child>,
}

struct Child {
    kind: &'static str,
    write: bool,
}

impl Scan {
    pub(crate) fn listed(&mut self, path: &Path) {
        self.listed.insert(path.to_owned());
    }

    pub(crate) fn folder(&mut self, path: &Path) {
        self.children.insert(
            path.to_owned(),
            Child {
                kind: "folder",
                write: true,
            },
        );
    }

    pub(crate) fn file(&mut self, path: &Path, game: bool) {
        // An unregistered system may have been viewed with other extensions.
        // Confirm existing games but don't invent new ones for arbitrary files.
        self.children.insert(
            path.to_owned(),
            Child {
                kind: "game",
                write: game,
            },
        );
    }

    fn missing(&self, mut path: &Path) -> bool {
        // The first component below a listed directory decides the fate of
        // its subtree. Don't look through an unvisited (e.g. hidden) folder.
        while let Some(parent) = path.parent() {
            if self.listed.contains(parent) {
                return self
                    .children
                    .get(path)
                    .is_none_or(|child| child.kind != "folder");
            }
            path = parent;
        }
        false
    }

    fn apply(&mut self, db: &Connection, system: &str) -> Result<()> {
        self.apply_changes(db, system, false)
    }

    // The enclosing import already checked and advanced the generation.
    pub(super) fn apply_import(&mut self, db: &Connection, system: &str) -> Result<()> {
        self.apply_changes(db, system, true)
    }

    fn apply_changes(&mut self, db: &Connection, system: &str, importing: bool) -> Result<()> {
        let mut missing = Vec::new();
        {
            let mut query = db.prepare_cached(
                "SELECT path,kind,present FROM entries WHERE system=? AND path>=? ORDER BY path",
            )?;
            let mut rows = query.query(params![system, self.prefix])?;
            while let Some(row) = rows.next()? {
                let key = row.get_ref(0)?.as_str()?;
                if !key.starts_with(&self.prefix) {
                    break;
                }
                let path = Path::new(key);
                let kind = row.get_ref(1)?.as_str()?;
                let present: Option<bool> = row.get(2)?;
                if let Some(child) = self.children.get_mut(path) {
                    if child.kind == kind {
                        child.write = present != Some(true);
                        continue;
                    }
                } else if !self.missing(path) {
                    continue;
                }
                if present != Some(false) {
                    missing.push((key.to_owned(), kind.to_owned()));
                }
            }
        }
        let mut additions = self
            .children
            .iter()
            .filter_map(|(path, child)| child.write.then_some((path.to_str()?, child.kind)))
            .peekable();
        if missing.is_empty() && additions.peek().is_none() {
            return Ok(());
        }
        if !importing
            && db.execute(
                "UPDATE systems SET generation=generation+1 WHERE system=? AND generation=?
             AND revision=? AND prepared_through IS NULL",
                params![system, self.generation, self.revision],
            )? == 0
        {
            return Ok(());
        }
        // Clear stale kinds first: physical_path allows only one present kind.
        let mut clear =
            db.prepare_cached("UPDATE entries SET present=0 WHERE system=? AND path=? AND kind=?")?;
        for (path, kind) in missing {
            clear.execute(params![system, path, kind])?;
        }
        let mut mark = db.prepare_cached(
            "INSERT INTO entries(system,path,kind,present) VALUES (?,?,?,1)
             ON CONFLICT(system,path,kind) DO UPDATE SET present=1",
        )?;
        for (path, kind) in additions {
            mark.execute(params![system, path, kind])?;
        }
        Ok(())
    }
}

impl Store {
    pub(crate) fn begin_scan(&self, system: &System, relative: &Path) -> io::Result<Option<Scan>> {
        let Some(dir) = relative.to_str() else {
            return Ok(None);
        };
        let mut prefix = dir.to_owned();
        if !prefix.is_empty() {
            prefix.push(std::path::MAIN_SEPARATOR);
        }
        let db = self.db().map_err(as_io)?;
        if let Some((generation, revision)) = self
            .listing
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|l| l.pending_scan(&system.id))
        {
            return Ok(Some(Scan {
                generation,
                revision,
                prefix,
                ..Scan::default()
            }));
        }
        db.query_row(
            "SELECT generation,revision FROM systems WHERE system=? AND prepared_through IS NULL",
            [&system.id],
            |row| {
                Ok(Scan {
                    generation: row.get(0)?,
                    revision: row.get(1)?,
                    prefix,
                    ..Scan::default()
                })
            },
        )
        .optional()
        .map_err(io::Error::other)
    }

    pub(crate) fn observe(
        &self,
        catalog: &Catalog,
        system: &System,
        mut scan: Scan,
    ) -> io::Result<()> {
        self.check(catalog).map_err(as_io)?;
        // A publisher may already be staging the prefix, before its prepared
        // receipt exists. Yield rather than invalidating that work or waiting
        // for file I/O with the connection locked.
        let Some(gate) = self.gates.lock().unwrap().get(&system.id).cloned() else {
            return Ok(());
        };
        let mut db = self.db().map_err(as_io)?;
        let _guard = match gate.files.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(invalid("interrupted publication"));
            }
        };
        if let Some(listing) = self.listing.lock().unwrap().as_mut()
            && let Some(version) = listing.pending_scan(&system.id)
        {
            if version != (scan.generation, scan.revision) {
                return Ok(());
            }
            // Keep at most the first two folder reads (e.g. system and
            // subfolder). Cap total paths too, including empty folders.
            let cost = |scan: &Scan| scan.children.len() + scan.listed.len();
            if listing.scans.len() < 2
                && listing.scans.iter().map(cost).sum::<usize>() + cost(&scan) <= 12 * 1024
            {
                listing.scans.push(scan);
                return Ok(());
            }
            if !listing.try_index(&mut db) {
                // Keep the retryable import, not another scan. The physical
                // page is complete and does not depend on stored presence.
                return Ok(());
            }
        }
        let tx = db.transaction().map_err(io::Error::other)?;
        scan.apply(&tx, &system.id).map_err(as_io)?;
        tx.commit().map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn inventory_precedes_visibility_and_launch_filters() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        fs::create_dir_all(home.join("ROMs/gb/sub"))?;
        fs::create_dir_all(home.join("ES-DE/gamelists/gb"))?;
        fs::create_dir(home.join("private"))?;
        fs::write(home.join("ROMs/gb/flatten.txt"), [])?;
        fs::write(home.join("ROMs/gb/sub/A.gb"), [])?;
        fs::write(home.join("ROMs/gb/B.gb"), [])?;
        fs::write(
            home.join("ES-DE/gamelists/gb/gamelist.xml"),
            "<gameList><game><path>./sub/A.gb</path><hidden>true</hidden></game></gameList>",
        )?;
        let catalog = Catalog::open_working(
            home.join("ROMs"),
            ListingOptions::default(),
            &home.join("private"),
        )?;
        assert!(
            catalog
                .metadata_games(&["nes"], Some("gb"))
                .next()
                .is_none()
        );
        catalog.checkpoint()?;
        let store = catalog.working.as_ref().unwrap();
        let count = || {
            store.db().unwrap().query_row(
                "SELECT count(*) FROM entries WHERE present=1 AND kind='game'",
                [],
                |row| row.get::<_, i64>(0),
            )
        };
        assert_eq!(count()?, 2);
        let games = catalog.games(&["*"]).collect::<io::Result<Vec<_>>>()?;
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "B");
        assert_eq!(count()?, 2);
        Ok(())
    }

    #[test]
    fn only_completed_directories_and_removed_subtrees_establish_absences() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../../../../schemas/es-de/catalog.sql"))?;
        db.execute_batch(
            "INSERT INTO systems(system) VALUES ('custom');
             INSERT INTO entries(system,path,kind,present,in_xml) VALUES
             ('custom','A.rom','folder',1,1),
             ('custom','A.rom/sub/B.rom','game',1,1),
             ('custom','Hidden/old.rom','game',1,1),
             ('custom','Other.ext','game',1,0);",
        )?;
        let listing = |generation| {
            let mut scan = Scan {
                generation,
                ..Scan::default()
            };
            scan.listed(Path::new(""));
            scan.folder(Path::new("Hidden"));
            scan.file(Path::new("A.rom"), true);
            scan.file(Path::new("Other.ext"), false);
            scan.file(Path::new("notes.txt"), false);
            scan
        };
        listing(0).apply(&db, "custom")?;
        let mut query =
            db.prepare("SELECT path,kind,present,in_xml FROM entries ORDER BY path,kind")?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(
            rows,
            [
                ("A.rom".into(), "folder".into(), false, true),
                ("A.rom".into(), "game".into(), true, false),
                ("A.rom/sub/B.rom".into(), "game".into(), false, true),
                ("Hidden".into(), "folder".into(), true, false),
                ("Hidden/old.rom".into(), "game".into(), true, true),
                ("Other.ext".into(), "game".into(), true, false),
            ]
        );
        let changes = db.total_changes();
        listing(1).apply(&db, "custom")?;
        let mut crossed = listing(0);
        crossed.listed(Path::new("Hidden"));
        crossed.apply(&db, "custom")?;
        assert_eq!(db.total_changes(), changes);
        Ok(())
    }
}
