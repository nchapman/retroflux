//! Maintenance is explicit. Use the normal physical visitor for eligibility,
//! not a SQL approximation of hidden ancestors, extension or playlist rules.
use super::*;
use std::collections::HashSet;

impl Catalog {
    /// Reconcile the complete physical library on a maintenance worker. Returns
    /// the number of order keys inserted or deleted (a move counts twice).
    /// Call separately from browsing; only changed keys and blocks are written.
    pub fn index_all_games(&self, extensions: &[&str]) -> io::Result<usize> {
        self.browse_store()?
            .index(self, extensions, None)
            .map_err(as_io)
    }

    /// Reconcile a changed physical system, including its removal. Requires a
    /// previously published order with the same filter. As for normal listings,
    /// external XML changes require a new session or invalidate + full index.
    pub fn index_game_system(&self, system: &str, extensions: &[&str]) -> io::Result<usize> {
        self.browse_store()?
            .index(self, extensions, Some(system))
            .map_err(as_io)
    }
}

// The accepted metadata or physical observations have changed independently
// of the order. Fence reads in the same transaction, even across a crash.
pub(in crate::edits::working) fn dirty(db: &Connection, system: &str) -> Result<()> {
    if db
        // A newly accepted system can be absent from the last full pass.
        // The actual directory spelling is filled in only by a successful scan.
        .prepare_cached(
            "INSERT INTO browse_systems(system,directory,dirty)
            SELECT ?1,?1,1 FROM browse_state WHERE policy IS NOT NULL
            ON CONFLICT(system) DO UPDATE SET dirty=1 WHERE dirty=0",
        )?
        .execute([system])?
        != 0
    {
        db.execute("UPDATE browse_state SET revision=revision+1", [])?;
    }
    Ok(())
}

// Match sort_games: Unicode uppercase, then *components* of the physical
// path (not slash-delimited byte order). Neither XML nor paths contain NUL.
pub(super) fn order_key(title: &str, directory: &str, path: &str) -> Result<Vec<u8>> {
    if title.contains('\0') {
        return Err(invalid("NUL in sort title").into());
    }
    let mut key = title.to_uppercase().into_bytes();
    for component in std::iter::once(directory).chain(path.split('/')) {
        key.push(0);
        key.extend(component.as_bytes());
    }
    Ok(key)
}

#[derive(Default)]
struct Changes {
    removed: Vec<Vec<u8>>,
    added: Vec<(Vec<u8>, i64)>,
}

impl Changes {
    fn compare(&mut self, id: i64, old: Option<&[u8]>, new: Option<Vec<u8>>) {
        if old == new.as_deref() {
            return;
        }
        if let Some(old) = old {
            self.removed.push(old.to_vec());
        }
        if let Some(new) = new {
            self.added.push((new, id));
        }
    }

    fn apply(mut self, db: &Connection) -> Result<usize> {
        if self.removed.is_empty() && self.added.is_empty() {
            return Ok(0);
        }
        let mut delete = db.prepare_cached("DELETE FROM browse_order WHERE sort_key=?")?;
        for key in &self.removed {
            require_one(delete.execute([key])?)?;
        }
        self.added.sort_unstable();
        let mut insert =
            db.prepare_cached("INSERT INTO browse_order(sort_key,entry_id) VALUES(?,?)")?;
        for (key, id) in self.added {
            insert.execute(params![key, id])?;
            self.removed.push(key);
        }
        blocks::maintain(db, &self.removed)?;
        Ok(self.removed.len())
    }
}

// A local fill changes neither eligibility nor physical identity. Re-key only
// existing members; no scan, no renumbering and no creation of missing games.
pub(in crate::edits::working) fn retitle(
    db: &Connection,
    system: &str,
    games: &[Game],
) -> Result<super::live::CardChanges> {
    let mut moved = Vec::new();
    let Some(directory) = db
        .prepare_cached("SELECT directory FROM browse_systems WHERE system=? AND dirty=0")?
        .query_row([system], |r| r.get::<_, String>(0))
        .optional()?
    else {
        return Ok(moved);
    };
    let mut query = db.prepare_cached(
        "SELECT entry_id,sort_key FROM entries LEFT JOIN browse_order USING(entry_id)
        WHERE system=? AND path=? AND kind='game'",
    )?;
    let mut changes = Changes::default();
    for game in games {
        let path: &str = &key(Catalog::game_path(game)?)?;
        if let Some((id, old)) = query
            .query_row([system, path], |r| {
                Ok((r.get(0)?, r.get::<_, Option<Vec<u8>>>(1)?))
            })
            .optional()?
        {
            // Grouped discs and games with a fixed sort title can still
            // enter or leave a search without moving in the main order.
            let mut prior = None;
            if let Some(old) = old {
                let new = order_key(game.sort_title(), &directory, path)?;
                if old != new {
                    changes.compare(id, Some(&old), Some(new));
                    prior = Some(old);
                }
            }
            moved.push((id, prior));
        }
    }
    changes.apply(db)?;
    Ok(moved)
}

struct Source {
    id: String,
    directory: Option<String>,
    version: Option<(i64, i64)>,
}

fn version(db: &Connection, id: &str) -> Result<Option<(i64, i64)>> {
    Ok(db
        .prepare_cached("SELECT generation,revision FROM systems WHERE system=?")?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

impl Store {
    fn index(&self, catalog: &Catalog, extensions: &[&str], scope: Option<&str>) -> Result<usize> {
        let _guard = self
            .indexing
            .lock()
            .map_err(|_| invalid("interrupted browse maintenance"))?;
        self.check(catalog)?;
        let epoch = self.session.owner.generation.load(Ordering::Acquire);
        let filter = policy(extensions);
        if scope.is_some()
            && (epoch != self.browse_epoch.load(Ordering::Acquire)
                || !self
                    .db()?
                    .prepare_cached("SELECT 1 FROM browse_state WHERE policy=?")?
                    .exists([&filter])?)
        {
            return Err(io::Error::from(io::ErrorKind::NotFound).into());
        }
        let result = self.reconcile(catalog, extensions, scope, &filter, epoch);
        if result.is_err() {
            // A failed walk is not evidence of removal. Keep every old key,
            // but don't expose it after a failed visibility check.
            self.db()?.execute(
                "UPDATE browse_state SET policy=NULL,revision=revision+1 WHERE policy IS NOT NULL",
                [],
            )?;
        }
        result
    }

    fn scan_order(
        &self,
        catalog: &Catalog,
        folder: Folder,
        extensions: &[&str],
        changes: &mut Changes,
    ) -> Result<Source> {
        let system = folder.system.clone();
        catalog.check_system(&system)?;
        let directory = system
            .root
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid("invalid system directory"))?;
        // Resolve one system at a time. Keep only its visible keys, not a
        // second library of Game/Metadata objects. Drain any deferred import
        // before resolving local IDs. Never hold the writer across file I/O.
        self.ensure_for(catalog, &system, Refresh::Browse)?;
        let revision = version(&*self.db()?, &system.id)?.map_or(0, |v| v.1);
        let mut visible = HashMap::new();
        for game in catalog.walk_games(extensions, || Ok(vec![Entry::Folder(folder)])) {
            let game = game?;
            if !game.metadata.flag("nogamecount") {
                let path = game.path.strip_prefix(&system.root)?;
                let sort = order_key(game.sort_title(), directory, &key(path)?)?;
                visible.insert(path.to_owned(), sort);
            }
        }
        let db = self.indexed_db(&system.id)?;
        let version = version(&db, &system.id)?;
        if version.is_none_or(|v| v.1 != revision) {
            return Err(stale().into());
        }
        let mut query = db.prepare_cached(
            "SELECT e.entry_id,e.path,b.sort_key,e.present FROM entries e
                LEFT JOIN browse_order b USING(entry_id) WHERE e.system=? AND e.kind='game'",
        )?;
        let mut rows = query.query([&system.id])?;
        while let Some(row) = rows.next()? {
            let path = Path::new(row.get_ref(1)?.as_str()?);
            let new = visible.remove(path);
            if new.is_some() && row.get::<_, Option<bool>>(3)? != Some(true) {
                return Err(stale().into());
            }
            changes.compare(row.get(0)?, row.get_ref(2)?.as_blob_or_null()?, new);
        }
        if !visible.is_empty() {
            return Err(stale().into());
        }

        Ok(Source {
            id: system.id.clone(),
            directory: Some(directory.to_owned()),
            version,
        })
    }

    fn reconcile(
        &self,
        catalog: &Catalog,
        extensions: &[&str],
        scope: Option<&str>,
        filter: &[u8],
        epoch: usize,
    ) -> Result<usize> {
        let mut previous = self
            .db()?
            .prepare("SELECT system FROM browse_systems")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        let mut changes = Changes::default();
        let mut sources = Vec::new();
        for entry in catalog.system_entries(None, |system| scope.is_none_or(|s| s == system.id))? {
            let Entry::Folder(folder) = entry else {
                unreachable!()
            };
            previous.remove(&folder.system.id);
            sources.push(self.scan_order(catalog, folder, extensions, &mut changes)?);
        }
        for id in previous
            .into_iter()
            .filter(|id| scope.is_none_or(|s| s == id))
        {
            let db = self.db()?;
            let mut query = db.prepare_cached(
                "SELECT sort_key FROM entries JOIN browse_order USING(entry_id) WHERE system=?",
            )?;
            for key in query.query_map([&id], |r| r.get::<_, Vec<u8>>(0))? {
                changes.removed.push(key?);
            }
            sources.push(Source {
                version: version(&db, &id)?,
                id,
                directory: None,
            });
        }
        self.check(catalog)?;
        self.publish_order(sources, changes, filter, epoch)
    }

    fn publish_order(
        &self,
        sources: Vec<Source>,
        changes: Changes,
        filter: &[u8],
        epoch: usize,
    ) -> Result<usize> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let mut changed = false;
        for source in sources {
            if version(&tx, &source.id)? != source.version {
                return Err(stale().into());
            }
            changed |= if let Some(directory) = source.directory {
                tx.prepare_cached(
                    "INSERT INTO browse_systems(system,directory) VALUES(?,?)
                    ON CONFLICT(system) DO UPDATE SET dirty=0,directory=excluded.directory
                    WHERE dirty=1 OR directory<>excluded.directory",
                )?
                .execute([source.id, directory])?
                    != 0
            } else {
                tx.execute("DELETE FROM browse_systems WHERE system=?", [source.id])? != 0
            };
        }
        let count = changes.apply(&tx)?;
        tx.execute(
            "UPDATE browse_state SET policy=?1,revision=revision+1 WHERE policy IS NOT ?1 OR ?2",
            params![filter, changed || count != 0],
        )?;
        if self.session.owner.generation.load(Ordering::Acquire) != epoch {
            return Err(stale().into());
        }
        tx.commit()?;
        self.browse_epoch.store(epoch, Ordering::Release);
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_titles_sort_by_native_path_components() -> Result<()> {
        let first = Path::new("S").join("one.gb");
        let second = Path::new("S-").join("two.gb");
        assert!(
            order_key("Title", "gb", &key(&first)?)? < order_key("Title", "gb", &key(&second)?)?
        );
        Ok(())
    }
}
