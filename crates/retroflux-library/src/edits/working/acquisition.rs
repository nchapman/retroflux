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

fn receipt(state: &Path, system: &System, path: &Path) -> io::Result<receipts::Receipt> {
    Ok(receipts::Receipt::new(
        state,
        &system.root.canonicalize()?.join(path),
    ))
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
        state: Option<&Path>,
    ) -> io::Result<Vec<MetadataNeed>> {
        catalog.check_system(&games[0].system)?;
        self.needs_checked(catalog, games, state)
    }

    // Both needs and artwork have checked for ambiguous system aliases.
    fn needs_checked(
        &self,
        catalog: &Catalog,
        games: &[Game],
        state: Option<&Path>,
    ) -> io::Result<Vec<MetadataNeed>> {
        let system = &games[0].system;
        let gate = self.ensure(catalog, system).map_err(as_io)?;
        let _guard = gate
            .files
            .lock()
            .map_err(|_| invalid("interrupted publication"))?;
        if let Some(state) = state {
            let pending = receipts::check(state)?;
            let listing = self
                .listing
                .lock()
                .unwrap()
                .as_ref()
                .filter(|entry| entry.id == system.id)
                .map(|entry| entry.list.clone());
            let mut populated = catalog
                .list_metadata(&Path::new("gamelists").join(&system.id))?
                .1
                .is_some();
            for game in games {
                let path = Catalog::game_path(game)?;
                populated = populated
                    && *game.system == **system
                    && listing
                        .as_ref()
                        .map_or(Some(&game.metadata), |list| list.get(path, false))
                        .is_some_and(|m| m.curated_for(path))
                    && (!pending || !receipt(state, system, path)?.exists()?);
            }
            if populated {
                return Ok(vec![MetadataNeed::Present; games.len()]);
            }
        }
        self.inspect(catalog, system, games.iter(), state)
            .map_err(as_io)
    }

    // The caller holds this system's file gate. Physical checks and any XML
    // scan finish before taking the SQLite writer.
    fn inspect<'a>(
        &self,
        catalog: &Catalog,
        system: &System,
        games: impl Iterator<Item = &'a Game>,
        state: Option<&Path>,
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
        let probes = if catalog.defers_publication() {
            metadata::Eligibility::working(
                catalog,
                &system.root,
                meta.filter(|m| m.len() != 0).map(|_| file.as_path()),
                &paths,
            )?
        } else {
            catalog.inspect(&file, meta.as_ref(), &system.root, &paths)?
        };
        let mut recovered = HashMap::new();
        if let Some(state) = state {
            receipts::check(state)?;
            for ((&path, &available), probe) in paths.iter().zip(&available).zip(&probes) {
                if let Some(remote) = receipt(state, system, path)?
                    .recover(probe.saved.filter(|_| available && !probe.blocked))?
                {
                    recovered.insert(path, remote);
                }
            }
        }
        let mut db = self.indexed_db(id)?;
        let tx = db.transaction()?;
        let mut needs = Vec::with_capacity(paths.len());
        for ((path, available), probe) in paths.into_iter().zip(available).zip(probes) {
            let name: &str = &key(path)?;
            if let Some(remote) = recovered.get(path) {
                needs.push(MetadataNeed::Artwork(remote.clone()));
                continue;
            }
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
        state: Option<&Path>,
    ) -> io::Result<Vec<Game>> {
        if updates.iter().any(|(_, data, _)| data.artwork.is_some()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let saved = self
            .fill(
                catalog,
                &updates[0].0.system,
                updates
                    .iter()
                    .map(|(game, data, remote)| (game, data, remote.as_deref())),
                state,
            )
            .map_err(as_io)?;
        if state.is_some() && !saved.is_empty() {
            self.publish_prefix(catalog, &updates[0].0.system, None)
                .map_err(as_io)?;
        }
        Ok(saved)
    }

    pub(in crate::edits) fn fill<'a>(
        &self,
        catalog: &Catalog,
        system: &Arc<System>,
        updates: impl IntoIterator<Item = (&'a Game, &'a Enrichment, Option<&'a str>)>,
        state: Option<&Path>,
    ) -> Result<Vec<Game>> {
        catalog.check_system(system)?;
        let gate = self.ensure(catalog, system)?;
        let _guard = gate
            .files
            .lock()
            .map_err(|_| invalid("interrupted publication"))?;
        let updates: Vec<_> = updates.into_iter().collect();
        let needs = self.inspect(catalog, system, updates.iter().map(|u| u.0), state)?;
        let mut seen = HashSet::new();
        let mut edits = Vec::new();
        for ((game, data, remote), need) in updates.into_iter().zip(needs) {
            if need != MetadataNeed::Identify || !seen.insert(&game.path) {
                continue;
            }
            if remote.is_some_and(|r| !receipts::valid(r)) {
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
        let mut pending = Vec::new();
        for (game, edit, remote) in edits {
            let metadata = journal::append(&tx, id, revision, &edit, true)?;
            if let (Some(state), Some(remote)) = (state, remote) {
                pending.push((
                    receipt(state, system, edit.path)?,
                    metadata.description_hash(),
                    remote,
                ));
            } else if let Some(remote) = remote {
                let entry_id = journal::entry_id(&tx, id, &key(edit.path)?, false)?;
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
        drop(db);
        if let Some(state) = state {
            receipts::save_all(state, &pending)?;
        }
        Ok(saved)
    }

    pub(in crate::edits) fn artwork(
        &self,
        catalog: &Catalog,
        game: &Game,
        remote: &str,
        bytes: &[u8],
        state: Option<&Path>,
    ) -> io::Result<bool> {
        let relative = catalog.check_game(game)?;
        let wanted = MetadataNeed::Artwork(remote.to_owned());
        if self.needs_checked(catalog, std::slice::from_ref(game), state)?[0] != wanted {
            return Ok(false);
        }
        let (temp, destination) = catalog.stage_artwork(game, relative, bytes)?;
        let gate = self.ensure(catalog, &game.system).map_err(as_io)?;
        let _guard = gate
            .files
            .lock()
            .map_err(|_| invalid("interrupted publication"))?;
        if self
            .inspect(catalog, &game.system, std::iter::once(game), state)
            .map_err(as_io)?[0]
            != wanted
        {
            return Ok(false);
        }
        let installed = match persist_new(temp, &destination) {
            Ok(()) => {
                platform::sync_directory(destination.parent().unwrap())?;
                true
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e),
        };
        if let Some(state) = state {
            // Once installed, media itself vetoes another download. If
            // cleanup failed, the next probe sees it and retires the receipt.
            let cleared = receipt(state, &game.system, relative)?.clear();
            if !installed {
                cleared?;
            }
        } else {
            self.installed(&game.system.id, &key(relative)?)
                .map_err(as_io)?;
        }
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
        let probes = metadata::Eligibility::working(
            catalog,
            &system.root,
            meta.filter(|m| m.len() != 0).map(|_| path),
            &paths,
        )?;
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
