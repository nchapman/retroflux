//! ES-DE CollectionSystemsManager.cpp (6cfa6f8): nominations are independent
//! of visibility. Removing a list never removes its games or their activity.
use super::*;
use crate::collections::Collection;
use std::collections::HashSet;

impl Store {
    pub(crate) fn observe_collections(
        &self,
        catalog: &Catalog,
        lists: &[Collection],
    ) -> io::Result<()> {
        self.cache_observation(catalog, |db| {
            let mut old = db
                .prepare_cached("SELECT name FROM collections")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            for list in lists {
                if !old.remove(&list.name) {
                    db.prepare_cached("INSERT INTO collections(name) VALUES(?)")?
                        .execute([&list.name])?;
                }
            }
            for name in old {
                db.prepare_cached("DELETE FROM collections WHERE name=?")?
                    .execute([name])?;
            }
            Ok(())
        })
    }

    pub(crate) fn observe_members(
        &self,
        catalog: &Catalog,
        name: &str,
        paths: &[PathBuf],
    ) -> io::Result<()> {
        self.cache_observation(catalog, |db| reconcile(db, name, paths))
    }

    fn cache_observation(
        &self,
        catalog: &Catalog,
        observe: impl FnOnce(&Connection) -> rusqlite::Result<()>,
    ) -> io::Result<()> {
        self.check(catalog).map_err(as_io)?;
        let mut db = self.db().map_err(as_io)?;
        // This is a derived observation only. Roll back failed writes and
        // retry on the next read; never hide a successfully read file. Root
        // identity and a healthy connection lock are still mandatory.
        let _ = db.transaction().and_then(|tx| {
            observe(&tx)?;
            tx.commit()
        });
        Ok(())
    }
}

fn reconcile(db: &Connection, name: &str, paths: &[PathBuf]) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO collections(name) VALUES(?) ON CONFLICT(name) DO NOTHING",
        [name],
    )?;
    let list: i64 = db.query_row(
        "SELECT collection_id FROM collections WHERE name=?",
        [name],
        |r| r.get(0),
    )?;
    let mut old = db.prepare_cached(
        "SELECT system,path,entry_id FROM collection_members JOIN entries USING(entry_id) WHERE collection_id=?"
    )?.query_map([list], |r| Ok(((r.get::<_,String>(0)?,r.get::<_,String>(1)?),r.get::<_,i64>(2)?)))?
        .collect::<rusqlite::Result<HashMap<_,_>>>()?;
    let mut seen = HashSet::new();
    let mut register =
        db.prepare_cached("INSERT INTO systems(system) VALUES(?) ON CONFLICT(system) DO NOTHING")?;
    let mut entry = db.prepare_cached("INSERT INTO entries(system,path,kind) VALUES(?,?,'game') ON CONFLICT(system,path,kind) DO NOTHING")?;
    let mut add = db.prepare_cached("INSERT INTO collection_members SELECT ?,entry_id FROM entries WHERE system=? AND path=? AND kind='game'")?;
    for path in paths {
        if !visible(path) || !seen.insert(path) {
            continue;
        }
        let mut parts = path.iter();
        let Some(system) = parts.next().and_then(|s| s.to_str()) else {
            continue;
        };
        // Match the component normalization used by resolve_report. An unknown
        // system may be nominated, but this is not evidence of physical presence.
        let relative: PathBuf = parts.collect();
        let Some(key) = projection::path_key(&relative).filter(|s| !s.is_empty()) else {
            continue;
        };
        if old.remove(&(system.to_owned(), key.to_string())).is_none() {
            register.execute([system])?;
            entry.execute([system, key.as_ref()])?;
            add.execute(params![list, system, key])?;
        }
    }
    for id in old.into_values() {
        db.prepare_cached("DELETE FROM collection_members WHERE collection_id=? AND entry_id=?")?
            .execute([list, id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_nominations_use_only_native_separators() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../../../../schemas/es-de/catalog.sql"))?;
        let paths = [PathBuf::from("gb/Set/A.gb"), PathBuf::from(r"gb/Set\A.gb")];
        reconcile(&db, "Weekend", &paths)?;
        let members = db
            .prepare(
                "SELECT path FROM entries JOIN collection_members USING(entry_id) ORDER BY path",
            )?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        #[cfg(windows)]
        assert_eq!(members, ["Set/A.gb"]);
        #[cfg(not(windows))]
        assert_eq!(members, ["Set/A.gb", r"Set\A.gb"]);
        Ok(())
    }

    #[test]
    fn failed_derived_write_does_not_hide_a_readable_collection() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("ROMs");
        let data = dir.path().join("ES-DE");
        let state = dir.path().join("private");
        fs::create_dir_all(root.join("gb"))?;
        fs::create_dir_all(data.join("collections"))?;
        fs::create_dir(&state)?;
        fs::write(root.join("gb/A.gb"), [])?;
        fs::write(
            data.join("collections/custom-One.cfg"),
            "%ROMPATH%/gb/A.gb\n",
        )?;
        let catalog = Catalog::open_working(root, Default::default(), &state)?;
        let store = catalog.persistent().unwrap();
        store.db()?.execute_batch(
            "CREATE TEMP TRIGGER fail_list BEFORE INSERT ON collections
            BEGIN SELECT RAISE(ABORT,'disk full'); END",
        )?;
        let list = catalog.discover_collections()?.pop().unwrap();
        store.db()?.execute_batch(
            "DROP TRIGGER fail_list;
            CREATE TEMP TRIGGER fail_member BEFORE INSERT ON collection_members
            BEGIN SELECT RAISE(ABORT,'disk full'); END",
        )?;
        assert_eq!(catalog.read_collection(&list, &["gb"])?.len(), 1);
        assert!(
            !store
                .db()?
                .prepare("SELECT 1 FROM collections")?
                .exists([])?
        );
        store.db()?.execute_batch("DROP TRIGGER fail_member")?;
        assert_eq!(catalog.read_collection(&list, &["gb"])?.len(), 1);
        assert!(
            store
                .db()?
                .prepare("SELECT 1 FROM collection_members")?
                .exists([])?
        );
        Ok(())
    }

    #[test]
    fn nominations_survive_missing_roms_without_claiming_presence_or_xml() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("ROMs");
        let lists = dir.path().join("ES-DE/collections");
        let state = dir.path().join("private");
        fs::create_dir_all(root.join("gb"))?;
        fs::create_dir_all(&lists)?;
        fs::create_dir(&state)?;
        fs::write(root.join("gb/A.gb"), [])?;
        let file = lists.join("custom-Weekend.cfg");
        fs::write(
            &file,
            "%ROMPATH%/gb/A.gb\n%ROMPATH%/gb/./A.gb\n%ROMPATH%/nes/Missing.nes\n%ROMPATH%/../escape.gb\n",
        )?;
        let catalog = Catalog::open_working(root, Default::default(), &state)?;
        let list = catalog.discover_collections()?.pop().unwrap();
        let games = catalog.read_collection(&list, &["gb"])?;
        assert_eq!(games.len(), 1);
        let store = catalog.persistent().unwrap();
        let count = || {
            store
                .db()
                .unwrap()
                .query_row("SELECT count(*) FROM collection_members", [], |r| {
                    r.get::<_, i64>(0)
                })
        };
        assert_eq!(count()?, 2);
        assert!(store.db()?.query_row(
            "SELECT present IS NULL AND in_xml=0 FROM entries WHERE system='nes'",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        // A nomination with no file stamp is unread, not a previously
        // accepted missing gamelist. The first browse must establish the base.
        catalog.checkpoint()?;
        assert!(
            store
                .db()?
                .prepare("SELECT 1 FROM systems WHERE system='gb' AND xml_state='missing'")?
                .exists([])?
        );
        assert!(
            store
                .db()?
                .prepare("SELECT 1 FROM systems WHERE system='nes' AND xml_state='unread'")?
                .exists([])?
        );
        catalog.set_favorite(&games[0], true)?;
        fs::write(&file, "%ROMPATH%/nes/Missing.nes\n")?;
        assert!(catalog.read_collection(&list, &["gb"])?.is_empty());
        assert_eq!(count()?, 1);
        fs::remove_file(file)?;
        assert!(catalog.discover_collections()?.is_empty());
        assert_eq!(count()?, 0);
        catalog.flush_working()?;
        assert_eq!(catalog.favorites(&["gb"])?.len(), 1);
        Ok(())
    }
}
