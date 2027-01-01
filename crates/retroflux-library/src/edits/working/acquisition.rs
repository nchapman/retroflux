//! Receipts belong to a fill, not to a stale Game snapshot or an image lane.
use super::*;
use std::collections::HashSet;

// No I/O transaction spans image writes. Retire completed receipts with
// the next text commit, or independently at this bound and on checkpoint.
// A replacement receipt for the same path must survive an older cleanup.
const CLEANUP_BATCH: i64 = 64;

pub(super) fn clear_installed(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "DELETE FROM pending_art WHERE (entry_id,fill_revision)
        IN (SELECT entry_id,fill_revision FROM temp.installed);
        DELETE FROM temp.installed;",
    )?;
    Ok(())
}

impl Store {
    pub(super) fn flush_installed(&self) -> Result<()> {
        let mut db = self.db()?;
        if db.query_row("SELECT EXISTS(SELECT 1 FROM temp.installed)", [], |row| {
            row.get::<_, bool>(0)
        })? {
            let tx = db.transaction()?;
            clear_installed(&tx)?;
            tx.commit()?;
        }
        Ok(())
    }

    fn installed(&self, system: &str, path: &str) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        tx.prepare_cached(
            "INSERT OR REPLACE INTO temp.installed(entry_id,fill_revision)
            SELECT entry_id,fill_revision FROM pending_art JOIN entries USING(entry_id)
            WHERE system=? AND path=? AND kind='game'",
        )?
        .execute([system, path])?;
        if tx.query_row("SELECT count(*) FROM temp.installed", [], |r| {
            r.get::<_, i64>(0)
        })? >= CLEANUP_BATCH
        {
            clear_installed(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(in crate::edits) fn needs(
        &self,
        catalog: &Catalog,
        games: &[Game],
    ) -> io::Result<Vec<MetadataNeed>> {
        catalog.check_system(&games[0].system)?;
        self.needs_checked(catalog, games)
    }

    // Both needs and artwork have checked for ambiguous system aliases.
    fn needs_checked(&self, catalog: &Catalog, games: &[Game]) -> io::Result<Vec<MetadataNeed>> {
        let system = &games[0].system;
        let gate = self.ensure(catalog, system).map_err(as_io)?;
        let _guard = gate
            .files
            .lock()
            .map_err(|_| invalid("interrupted publication"))?;
        self.inspect(catalog, system, games.iter()).map_err(as_io)
    }

    // The caller holds this system's file gate. Physical checks and any XML
    // scan finish before taking the SQLite writer.
    fn inspect<'a>(
        &self,
        catalog: &Catalog,
        system: &System,
        games: impl Iterator<Item = &'a Game>,
    ) -> Result<Vec<MetadataNeed>> {
        let mut paths = Vec::new();
        let mut available = Vec::new();
        let present = directory(&system.root)?;
        let mut excluded = catalog.exclusions(system);
        for game in games {
            if *game.system != *system {
                return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
            }
            let path = Catalog::game_path(game)?;
            available.push(present && regular(&system.root, path)?.is_some() && !excluded(path)?);
            paths.push(path);
        }
        let id = system.id.as_str();
        let (file, meta) = catalog.list_metadata(&Path::new("gamelists").join(id))?;
        let probes = metadata::Eligibility::working(
            catalog,
            &system.root,
            meta.map(|_| file.as_path()),
            &paths,
        )?;
        let mut db = self.indexed_db(id)?;
        let tx = db.transaction()?;
        let mut needs = Vec::with_capacity(paths.len());
        for ((path, available), probe) in paths.into_iter().zip(available).zip(probes) {
            let name = key(path)?;
            let pending = tx
                .prepare_cached(
                    "SELECT remote,description_hash,fill_revision<=published_through,entry_id
                    FROM pending_art JOIN entries USING(entry_id) JOIN systems USING(system)
                    WHERE system=? AND path=? AND kind='game'",
                )?
                .query_row(params![id, name], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })
                .optional()?;
            let mut need = MetadataNeed::Present;
            let current = projection::get(&tx, id, name, false)?;
            if let Some((remote, hash, ready, entry_id)) = pending {
                if !ready {
                    needs.push(need);
                    continue;
                }
                if available
                    && !probe.blocked
                    && receipts::valid(&remote)
                    && probe.saved.is_some_and(|h| {
                        h.as_bytes() == hash.as_slice() && h == current.description_hash()
                    })
                {
                    needs.push(MetadataNeed::Artwork(remote));
                    continue;
                }
                tx.execute("DELETE FROM pending_art WHERE entry_id=?", [entry_id])?;
            }
            if available
                && probe.eligible()
                && !current.curated_for(path)
                && !tx
                    .prepare_cached(
                        "SELECT EXISTS(SELECT 1 FROM edits JOIN entries USING(system,entry_id)
                        WHERE system=? AND path=? AND kind='game' AND operation='fill')",
                    )?
                    .query_row(params![id, name], |r| r.get::<_, bool>(0))?
            {
                need = MetadataNeed::Identify;
            }
            needs.push(need);
        }
        tx.commit()?;
        Ok(needs)
    }

    pub(in crate::edits) fn publish(
        &self,
        catalog: &Catalog,
        updates: &[(Game, Enrichment, Option<String>)],
    ) -> io::Result<Vec<Game>> {
        self.fill(
            catalog,
            &updates[0].0.system,
            updates
                .iter()
                .map(|(game, data, remote)| (game, data, remote.as_deref())),
        )
        .map_err(as_io)
    }

    pub(in crate::edits) fn fill<'a>(
        &self,
        catalog: &Catalog,
        system: &Arc<System>,
        updates: impl IntoIterator<Item = (&'a Game, &'a Enrichment, Option<&'a str>)>,
    ) -> Result<Vec<Game>> {
        catalog.check_system(system)?;
        let gate = self.ensure(catalog, system)?;
        let _guard = gate
            .files
            .lock()
            .map_err(|_| invalid("interrupted publication"))?;
        let updates: Vec<_> = updates.into_iter().collect();
        let needs = self.inspect(catalog, system, updates.iter().map(|u| u.0))?;
        let mut seen = HashSet::new();
        let mut edits = Vec::new();
        for ((game, data, remote), need) in updates.into_iter().zip(needs) {
            if need != MetadataNeed::Identify || !seen.insert(&game.path) {
                continue;
            }
            if data.artwork.is_some() || remote.is_some_and(|r| !receipts::valid(r)) {
                return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
            }
            edits.push((game, data.edit(Catalog::game_path(game)?)?, remote));
        }
        if edits.is_empty() {
            return Ok(Vec::new());
        }
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let id = system.id.as_str();
        clear_installed(&tx)?;
        let revision = Self::advance(&tx, id)?;
        let mut saved = Vec::new();
        for (game, edit, remote) in edits {
            let metadata = journal::append(&tx, id, revision, &edit, true)?;
            if let Some(remote) = remote {
                let entry_id = journal::entry_id(&tx, id, key(edit.path)?, false)?;
                tx.execute(
                    "INSERT INTO pending_art(entry_id,fill_revision,description_hash,remote) VALUES(?,?,?,?)",
                    params![entry_id, revision, metadata.description_hash().as_bytes(), remote],
                )?;
            }
            saved.push(Game::with_metadata(
                game.path.clone(),
                system.clone(),
                metadata,
            ));
        }
        if tx.query_row("SELECT count(*) FROM pending_art", [], |r| {
            r.get::<_, i64>(0)
        })? > receipts::MAX_RECEIPTS as i64
        {
            return Err(io::Error::other("too many pending artwork downloads").into());
        }
        browse::retitle(&tx, id, &saved)?;
        tx.commit()?;
        self.changed(id);
        Ok(saved)
    }

    pub(in crate::edits) fn artwork(
        &self,
        catalog: &Catalog,
        game: &Game,
        remote: &str,
        bytes: &[u8],
    ) -> io::Result<bool> {
        let relative = catalog.check_game(game)?;
        let wanted = MetadataNeed::Artwork(remote.to_owned());
        if self.needs_checked(catalog, std::slice::from_ref(game))?[0] != wanted {
            return Ok(false);
        }
        let (temp, destination) = catalog.stage_artwork(game, relative, bytes)?;
        let gate = self.ensure(catalog, &game.system).map_err(as_io)?;
        let _guard = gate
            .files
            .lock()
            .map_err(|_| invalid("interrupted publication"))?;
        if self
            .inspect(catalog, &game.system, std::iter::once(game))
            .map_err(as_io)?[0]
            != wanted
        {
            return Ok(false);
        }
        let installed = match persist_new(temp, &destination) {
            Ok(()) => {
                fs::File::open(destination.parent().unwrap())?.sync_all()?;
                true
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e),
        };
        self.installed(&game.system.id, key(relative)?)
            .map_err(as_io)?;
        Ok(installed)
    }

    pub(super) fn superseded(
        &self,
        catalog: &Catalog,
        system: &System,
        path: &Path,
        meta: Option<&fs::Metadata>,
        patches: &[journal::Patch],
    ) -> Result<HashSet<PathBuf>> {
        let paths: Vec<_> = patches
            .iter()
            .filter(|p| p.fields.iter().any(|(name, _)| *name == "name"))
            .map(|p| p.path.as_path())
            .collect();
        if paths.is_empty() {
            return Ok(HashSet::new());
        }
        let probes =
            metadata::Eligibility::working(catalog, &system.root, meta.map(|_| path), &paths)?;
        let mut superseded = HashSet::new();
        let mut excluded = catalog.exclusions(system);
        for (target, probe) in paths.into_iter().zip(probes) {
            if !probe.eligible() || excluded(target)? {
                superseded.insert(target.to_owned());
            }
        }
        Ok(superseded)
    }
}
