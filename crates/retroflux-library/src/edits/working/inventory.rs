//! Physical observations from one complete read_folder, including flattened folders.
use super::*;
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
pub(crate) struct Scan {
    generation: i64,
    revision: i64,
    prefix: String,
    listed: HashSet<PathBuf>,
    excluded: HashSet<PathBuf>,
    flatten: Option<bool>,
    discs: HashMap<PathBuf, HashSet<PathBuf>>,
    // Keep adjacent games on nearby SQLite pages. Random INSERT order
    // makes a fill of neighboring paths dirty pages across the whole system.
    children: BTreeMap<PathBuf, Child>,
}

struct Child {
    kind: &'static str,
    write: bool,
    existing: Option<i64>,
}

impl Scan {
    pub(crate) fn listed(&mut self, path: &Path) {
        self.listed.insert(path.to_owned());
    }

    pub(crate) fn exclude(&mut self, path: &Path) {
        self.excluded.insert(path.to_owned());
    }

    pub(crate) fn set_flatten(&mut self, flatten: bool) {
        self.flatten = Some(flatten);
    }

    pub(crate) fn disc(&mut self, playlist: &Path, name: &str) {
        self.discs
            .entry(playlist.to_owned())
            .or_default()
            .insert(playlist.with_file_name(name));
    }

    pub(crate) fn folder(&mut self, path: &Path) {
        self.children.insert(
            path.to_owned(),
            Child {
                kind: "folder",
                write: true,
                existing: None,
            },
        );
    }

    pub(crate) fn file(&mut self, path: &Path, game: bool) {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("m3u"))
        {
            self.discs.entry(path.to_owned()).or_default();
        }
        // An unregistered system may have been viewed with other extensions.
        // Confirm existing games but don't invent new ones for arbitrary files.
        self.children.insert(
            path.to_owned(),
            Child {
                kind: "game",
                write: game,
                existing: None,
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
        // Guard the whole observation, including a change to grouping or
        // exclusions with no change to physical presence.
        if !importing
            && !db
                .prepare_cached(
                    "SELECT 1 FROM systems WHERE system=? AND generation=? AND revision=?
             AND prepared_through IS NULL",
                )?
                .exists(params![system, self.generation, self.revision])?
        {
            return Ok(());
        }
        let before = db.total_changes();
        let mut missing = Vec::new();
        {
            let mut query = db.prepare_cached(
                "SELECT path,kind,present,parent_id,entry_id FROM entries WHERE system=? AND path>=? ORDER BY path",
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
                        child.existing = Some(row.get(4)?);
                        child.write = present != Some(true)
                            || (key.contains('/') && row.get::<_, Option<i64>>(3)?.is_none());
                        continue;
                    }
                } else if !self.missing(path) {
                    continue;
                }
                if present != Some(false) {
                    missing.push(row.get::<_, i64>(4)?);
                }
            }
        }
        // Clear stale kinds first: physical_path allows only one present kind.
        let mut clear = db.prepare_cached("UPDATE entries SET present=0 WHERE entry_id=?")?;
        for id in missing {
            clear.execute([id])?;
        }
        self.mark_present(db, system)?;
        self.directories(db, system)?;
        self.playlists(db, system)?;
        if !importing && db.total_changes() != before {
            browse::dirty(db, system)?;
            require_one(db.execute(
                "UPDATE systems SET generation=generation+1 WHERE system=? AND generation=?
                 AND revision=? AND prepared_through IS NULL",
                params![system, self.generation, self.revision],
            )?)?;
        }
        Ok(())
    }

    fn mark_present(&self, db: &Connection, system: &str) -> Result<()> {
        // A caller can open a nested folder before visiting its parent.
        // Its validated ancestors exist, but we haven't listed their contents.
        let mut parents = HashMap::new();
        let mut lookup = db.prepare_cached(
            "SELECT entry_id FROM entries WHERE system=? AND path=? AND kind='folder'",
        )?;
        let mut mark = db.prepare_cached(
            "INSERT INTO entries(system,path,kind,present,parent_id) VALUES (?,?,?,1,?)
             ON CONFLICT(system,path,kind) DO UPDATE SET present=1,parent_id=excluded.parent_id
             WHERE present IS NOT 1 OR parent_id IS NOT excluded.parent_id",
        )?;
        let mut parent_id: Option<i64> = None;
        for (end, _) in self.prefix.match_indices('/') {
            let path = &self.prefix[..end];
            db.prepare_cached("UPDATE entries SET present=0 WHERE system=? AND path=? AND kind='game' AND present=1")?
                .execute([system,path])?;
            mark.execute(params![system, path, "folder", parent_id])?;
            parent_id = Some(lookup.query_row([system, path], |r| r.get(0))?);
        }
        // The reconciliation pass already looked up each identity. Avoid
        // running both INSERT and UPDATE triggers for every curated game.
        let mut insert = db.prepare_cached(
            "INSERT INTO entries(system,path,kind,present,parent_id) VALUES(?,?,?,1,?)",
        )?;
        let mut update =
            db.prepare_cached("UPDATE entries SET present=1,parent_id=? WHERE entry_id=?")?;
        // The BTreeMap visits a parent before its children. Resolve its ID
        // once per directory, not once per ROM.
        for (path, child) in self.children.iter().filter(|(_, c)| c.write) {
            let Some(path) = projection::path_key(path) else {
                continue;
            };
            let parent = if let Some((dir, _)) = path.rsplit_once('/') {
                let id = match parents.get(dir) {
                    Some(&id) => id,
                    None => {
                        let id: i64 = lookup.query_row([system, dir], |r| r.get(0))?;
                        parents.insert(dir.to_owned(), id);
                        id
                    }
                };
                Some(id)
            } else {
                None
            };
            if let Some(id) = child.existing {
                require_one(update.execute(params![parent, id])?)?;
            } else {
                insert.execute(params![system, path, child.kind, parent])?;
            }
        }
        Ok(())
    }

    fn directories(&self, db: &Connection, system: &str) -> Result<()> {
        if let Some(flatten) = self.flatten {
            db.prepare_cached("UPDATE systems SET flatten=?1 WHERE system=?2 AND flatten<>?1")?
                .execute(params![flatten, system])?;
        }
        let mut old = db.prepare_cached(
            "SELECT path,excluded FROM directories WHERE system=? AND path>=? ORDER BY path",
        )?;
        let mut rows = old.query(params![system, self.prefix])?;
        let mut forget = Vec::new();
        while let Some(row) = rows.next()? {
            let name = row.get_ref(0)?.as_str()?;
            if !name.starts_with(&self.prefix) {
                break;
            }
            let path = Path::new(name);
            if self.missing(path)
                || (row.get::<_, bool>(1)?
                    && self.children.contains_key(path)
                    && !self.excluded.contains(path))
            {
                forget.push(name.to_owned());
            }
        }
        for path in forget {
            db.prepare_cached("DELETE FROM directories WHERE system=? AND path=?")?
                .execute([system, &path])?;
        }
        let mut record = db.prepare_cached(
            "INSERT INTO directories VALUES(?,?,?)
            ON CONFLICT(system,path) DO UPDATE SET excluded=excluded.excluded
            WHERE directories.excluded<>excluded.excluded",
        )?;
        for path in self.listed.iter().chain(&self.excluded) {
            if let Some(name) = projection::path_key(path) {
                record.execute(params![system, name, self.excluded.contains(path)])?;
            }
        }
        Ok(())
    }

    fn playlists(&self, db: &Connection, system: &str) -> Result<()> {
        // Reconcile only observed playlists, not every disc in the library.
        // The physical scan retires removed playlists via the presence trigger.
        for (playlist, discs) in &self.discs {
            let Some(path) = projection::path_key(playlist) else {
                continue;
            };
            let mut read = db.prepare_cached(
                "SELECT j.playlist_id,j.disc_id,d.path FROM entries p
                 JOIN playlist_discs j ON j.playlist_id=p.entry_id
                 JOIN entries d ON d.entry_id=j.disc_id
                 WHERE p.system=? AND p.path=? AND p.kind='game'",
            )?;
            let mut rows = read.query([system, path.as_ref()])?;
            let mut forget = Vec::new();
            while let Some(row) = rows.next()? {
                if !discs.contains(Path::new(row.get_ref(2)?.as_str()?)) {
                    forget.push((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?));
                }
            }
            for pair in forget {
                db.prepare_cached("DELETE FROM playlist_discs WHERE playlist_id=? AND disc_id=?")?
                    .execute(pair)?;
            }
            for disc in discs {
                db.prepare_cached(
                    "INSERT INTO playlist_discs SELECT p.entry_id,d.entry_id
                     FROM entries p JOIN entries d USING(system)
                     WHERE p.system=? AND p.path=? AND p.kind='game' AND d.path=? AND d.kind='game'
                     ON CONFLICT DO NOTHING",
                )?
                .execute([system, path.as_ref(), &key(disc)?])?;
            }
        }
        Ok(())
    }
}

fn scan_prefix(relative: &Path) -> Option<String> {
    let mut prefix = projection::path_key(relative)?.into_owned();
    if !prefix.is_empty() {
        prefix.push('/');
    }
    Some(prefix)
}

impl Store {
    pub(crate) fn begin_scan(&self, system: &System, relative: &Path) -> io::Result<Option<Scan>> {
        let Some(prefix) = scan_prefix(relative) else {
            return Ok(None);
        };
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
            let cost = |scan: &Scan| {
                scan.children.len()
                    + scan.listed.len()
                    + scan.excluded.len()
                    + scan.discs.values().map(HashSet::len).sum::<usize>()
            };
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

    #[test]
    fn nested_inventory_and_edits_share_exact_xml_paths() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../../../../schemas/es-de/catalog.sql"))?;
        db.execute_batch(migration::BROWSE)?;
        db.execute("INSERT INTO systems(system) VALUES ('gb')", [])?;
        let xml = br#"<gameList>
            <game><path>.\Set/Sub\A.gb</path><playcount>7</playcount></game>
            <game><path>./Set/Sub/a.gb</path><playcount>3</playcount></game>
        </gameList>"#;
        let (list, _, _) = projection::parse(&xml[..], Path::new("gb"))?;
        projection::replace(&db, "gb", &list)?;
        let dir = Path::new("Set").join("Sub");
        let game = dir.join("A.gb");
        let playlist = dir.join("Both.m3u");
        let mut scan = Scan {
            prefix: scan_prefix(&dir).unwrap(),
            ..Scan::default()
        };
        scan.listed(&dir);
        scan.file(&game, true);
        scan.file(&playlist, true);
        scan.disc(&playlist, "A.gb");
        scan.apply_import(&db, "gb")?;
        let edit = Edit {
            path: &game,
            folder: false,
            fields: vec![],
            increment: Some(("playcount", 1)),
        };
        journal::append(&db, "gb", 1, &edit, false)?;
        assert_eq!(journal::reduce(&db, "gb", 1)?[0].path, game);
        assert_eq!(
            projection::get(&db, "gb", "Set/Sub/A.gb", false)?.get("playcount"),
            Some("8")
        );
        assert_eq!(
            projection::get(&db, "gb", "Set/Sub/a.gb", false)?.get("playcount"),
            Some("3")
        );
        assert!(
            db.prepare(
                "SELECT 1 FROM entries g JOIN entries p ON g.parent_id=p.entry_id
             JOIN directories d ON d.system=p.system AND d.path=p.path
             JOIN playlist_discs j ON j.disc_id=g.entry_id
             JOIN entries l ON l.entry_id=j.playlist_id
             WHERE g.present AND g.in_xml AND g.path='Set/Sub/A.gb'
             AND p.path='Set/Sub' AND l.path='Set/Sub/Both.m3u'",
            )?
            .exists([])?
        );
        assert!(
            db.prepare("SELECT 1 FROM entries WHERE path='Set/Sub/a.gb' AND present=0")?
                .exists([])?
        );
        Ok(())
    }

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
        let store = catalog.persistent().unwrap();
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
        assert!(store.db()?.query_row(
            "SELECT s.flatten AND p.path='sub' AND m.hidden
             FROM entries g JOIN entries p ON g.parent_id=p.entry_id
             JOIN metadata m ON g.entry_id=m.entry_id JOIN systems s ON s.system=g.system
             WHERE g.path='sub/A.gb'",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        assert_eq!(count()?, 2);
        Ok(())
    }

    #[test]
    fn directory_and_playlist_observations_follow_complete_listings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let set = home.join("ROMs/Test/Set");
        fs::create_dir_all(&set)?;
        fs::create_dir_all(home.join("ROMs/Test/Skip"))?;
        fs::write(home.join("ROMs/Test/Skip/noload.txt"), [])?;
        fs::create_dir(home.join("ES-DE"))?;
        fs::create_dir(home.join("private"))?;
        for file in ["1.chd", "2.chd"] {
            fs::write(set.join(file), [])?;
        }
        fs::write(set.join("Both.m3u"), "1.chd\n2.chd\n")?;
        let catalog =
            Catalog::open_working(home.join("ROMs"), Default::default(), &home.join("private"))?;
        let store = catalog.persistent().unwrap();
        let listings = || -> Result<usize> {
            let games = catalog.all_games_report(&["m3u", "chd"])?;
            assert_eq!(games.skipped_systems, 0);
            catalog.checkpoint()?;
            Ok(games.games.len())
        };
        let count = |sql| {
            store
                .db()
                .unwrap()
                .query_row(sql, [], |r| r.get::<_, i64>(0))
        };
        assert_eq!(listings()?, 1);
        assert_eq!(count("SELECT count(*) FROM playlist_discs")?, 2);
        assert_eq!(
            count("SELECT count(*) FROM directories WHERE excluded=0")?,
            2
        );
        assert_eq!(
            count("SELECT count(*) FROM directories WHERE excluded=1 AND path='Skip'")?,
            1
        );
        let before = store.db()?.total_changes();
        assert_eq!(listings()?, 1);
        assert_eq!(store.db()?.total_changes(), before);
        fs::write(set.join("Both.m3u"), "bad.chd\n")?;
        assert_eq!(listings()?, 3);
        assert_eq!(count("SELECT count(*) FROM playlist_discs")?, 0);
        fs::remove_dir_all(set)?;
        fs::write(home.join("ROMs/Test/Other.chd"), [])?;
        assert_eq!(listings()?, 1);
        assert_eq!(
            count("SELECT count(*) FROM directories WHERE path='Set'")?,
            0
        );
        Ok(())
    }

    #[test]
    fn only_completed_directories_and_removed_subtrees_establish_absences() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../../../../schemas/es-de/catalog.sql"))?;
        db.execute_batch(migration::BROWSE)?;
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
