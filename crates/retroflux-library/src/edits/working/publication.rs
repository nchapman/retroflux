//! The receipt is durable before rename and is retired only after directory
//! sync. A process restart cannot prove that a missing output was never visible.
use super::*;
use std::io::BufReader;

#[derive(Default)]
struct Snapshot {
    unread: bool,
    generation: i64,
    revision: i64,
    published: i64,
    stamp: Option<Stamp>,
    hash: Option<Vec<u8>>,
    prepared: Option<(i64, Vec<u8>)>,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    size: i64,
    modified: Option<i64>,
}

impl Stamp {
    fn read(meta: &fs::Metadata) -> Self {
        Self {
            size: meta.len() as i64,
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .and_then(|d| d.as_nanos().try_into().ok()),
        }
    }
}

struct Import {
    prior: Snapshot,
    stamp: Option<Stamp>,
    hash: Option<Vec<u8>>,
    label: Option<String>,
    screen: Option<String>,
}

impl Import {
    fn accept(&self, tx: &Connection, id: &str, through: i64, reserved: usize) -> Result<()> {
        let Self {
            prior,
            stamp,
            hash,
            label,
            screen,
        } = self;
        tx.execute("INSERT OR IGNORE INTO systems(system) VALUES(?)", [id])?;
        browse::dirty(tx, id)?;
        require_one(tx.execute(
            "UPDATE systems SET generation=generation+1+?,xml_state=?,xml_size=?,xml_mtime_ns=?,xml_hash=?,
             alternative_emulator_label=?,launch_on_other_screen=?,published_through=?,prepared_through=NULL,prepared_hash=NULL
             WHERE system=? AND generation=? AND revision=? AND prepared_through IS ?",
            params![reserved as i64, if hash.is_some() {"present"} else {"missing"},stamp.as_ref().map(|s|s.size),
                stamp.as_ref().and_then(|s|s.modified),hash,label,screen,through,id,prior.generation,prior.revision,
                prior.prepared.as_ref().map(|p|p.0)])?)?;
        Ok(())
    }
}

// One system only. A clean import can be rebuilt from disk after any
// interruption. Never defer recovery, a forced reload or an authored edit.
pub(super) struct Listing {
    pub(super) id: String,
    pub(super) list: Arc<Gamelist>,
    import: Option<Import>,
    retry: bool,
    pub(super) scans: Vec<inventory::Scan>,
}

impl Listing {
    pub(super) fn indexed(id: &str, list: Arc<Gamelist>) -> Self {
        Self {
            id: id.to_owned(),
            list,
            import: None,
            retry: false,
            scans: Vec::new(),
        }
    }

    pub(super) fn pending_scan(&self, id: &str) -> Option<(i64, i64)> {
        let prior = &self.import.as_ref()?.prior;
        // Reserve a generation for the import and each completed scan. A
        // slower reader must not undo a newer observation, even after drain.
        (self.id == id).then_some((
            prior.generation.saturating_add(1 + self.scans.len() as i64),
            prior.revision,
        ))
    }

    // If the old system can't be indexed, keep it for an explicit retry
    // (checkpoint or same-system SQL access). Serve other systems uncached
    // rather than retrying a failing transaction on every folder read.
    pub(super) fn try_index(&mut self, db: &mut Connection) -> bool {
        !self.retry && self.index(db).is_ok()
    }

    pub(super) fn evict(slot: &mut Option<Self>, db: &mut Connection) -> bool {
        if let Some(current) = slot
            && !current.try_index(db)
        {
            return false;
        }
        *slot = None;
        true
    }

    pub(super) fn index(&mut self, db: &mut Connection) -> Result<()> {
        let Some(import) = &self.import else {
            return Ok(());
        };
        self.retry = true;
        let tx = db.transaction()?;
        import.accept(&tx, &self.id, import.prior.published, self.scans.len())?;
        projection::replace(&tx, &self.id, &self.list)?;
        for scan in &mut self.scans {
            scan.apply_import(&tx, &self.id)?;
        }
        tx.commit()?;
        self.retry = false;
        self.import = None;
        self.scans.clear();
        Ok(())
    }
}

fn snapshot(db: &Connection, id: &str) -> Result<Option<Snapshot>> {
    Ok(db
        .query_row(
            "SELECT generation,revision,published_through,xml_size,xml_mtime_ns,xml_hash,
            prepared_through,prepared_hash,xml_state='unread' FROM systems WHERE system=?",
            [id],
            |r| {
                let modified = r.get(4)?;
                Ok(Snapshot {
                    unread: r.get(8)?,
                    generation: r.get(0)?,
                    revision: r.get(1)?,
                    published: r.get(2)?,
                    stamp: r
                        .get::<_, Option<i64>>(3)?
                        .map(|size| Stamp { size, modified }),
                    hash: r.get(5)?,
                    prepared: r.get::<_, Option<i64>>(6)?.zip(r.get(7)?),
                })
            },
        )
        .optional()?)
}

fn sync(path: &Path) -> io::Result<()> {
    // Also cover links created by a failed earlier attempt.
    for dir in path.ancestors().skip(1).take(3) {
        platform::sync_directory(dir)?;
    }
    Ok(())
}

fn retire(db: &Connection, id: &str, through: i64) -> Result<()> {
    db.execute(
        "DELETE FROM edits WHERE system=? AND revision<=?",
        params![id, through],
    )?;
    Ok(())
}

impl Store {
    // Caller holds the file gate, not the connection. A generation/revision
    // check discards the import if a listing or activity crossed this read.
    pub(super) fn refresh(&self, catalog: &Catalog, system: &System, mode: Refresh) -> Result<()> {
        // A local transaction can cross even the recovery read after an
        // acknowledgement error. Retry once, without starving other work.
        match self.refresh_once(catalog, system, mode) {
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::WouldBlock) =>
            {
                self.refresh_once(catalog, system, mode)
            }
            result => result,
        }
    }

    fn refresh_once(&self, catalog: &Catalog, system: &System, mode: Refresh) -> Result<()> {
        let id = system.id.as_str();
        // Read the durable base, not a deferred clean import. A forced
        // refresh supersedes that listing only after a successful commit.
        // A racing drain advances generation, causing the usual retry.
        let old = snapshot(&*self.db()?, id)?;
        let (path, meta) = catalog.list_metadata(&Path::new("gamelists").join(id))?;
        let stamp = meta.as_ref().map(Stamp::read);
        // A nomination can create a system before its first gamelist read.
        // No stamp is not confirmed absence for an unread system.
        if let Some(prior) = &old
            && !prior.unread
            && mode != Refresh::Force
            && prior.revision == prior.published
            && prior.stamp == stamp
            && stamp.as_ref().is_none_or(|s| s.modified.is_some())
        {
            return Ok(());
        }
        *catalog.eligibility.lock().unwrap() = None;
        let prior = old.unwrap_or_default();
        let defer = mode == Refresh::Browse
            && prior.revision == prior.published
            && prior.prepared.is_none();
        if defer {
            // Release the old system before allocating another XML index.
            let mut db = self.db()?;
            Listing::evict(&mut self.listing.lock().unwrap(), &mut db);
        }
        let (list, label, screen, hash) = if let Some(info) = &meta {
            let mut input = Checked::new(fs::File::open(&path)?);
            let (list, label, screen) =
                Gamelist::import(info, || Ok(BufReader::new(&mut input)), &system.root)?;
            (
                list,
                label,
                screen,
                Some(input.hash.finalize().as_bytes().to_vec()),
            )
        } else {
            (Gamelist::default(), None, None, None)
        };
        #[cfg(test)]
        if catalog.defers_publication() {
            (catalog.on_save)(SavePoint::Inspecting(&path));
        }
        let mut through = prior.published;
        let mut superseded = std::collections::HashSet::new();
        if let Some((n, expected)) = &prior.prepared {
            if hash.as_ref() != Some(expected) {
                return Err(invalid(
                    "prepared XML is not at destination; manual reconciliation required",
                )
                .into());
            }
            platform::sync_existing(&path)?;
            sync(&path)?;
            through = *n;
        } else if prior.revision > prior.published {
            let patches = journal::reduce(&*self.db()?, id, prior.revision)?;
            superseded = self.superseded(catalog, system, &path, meta.as_ref(), &patches)?;
            if hash == prior.hash && superseded.is_empty() {
                // XML is unchanged, and no new media disqualified a fill.
                return Ok(());
            }
            // Reuse the sparse writer's exact ambiguity and mixed-markup
            // checks before accepting a changed base with pending changes.
            let mut edits = patch_edits(&patches);
            for edit in &mut edits {
                if superseded.contains(edit.path) {
                    edit.fields.retain(|(field, _)| journal::is_activity(field));
                }
            }
            edits.retain(|e| !e.fields.is_empty());
            if !edits.is_empty() {
                metadata::rewrite(
                    meta.as_ref().map(|_| fs::File::open(&path)).transpose()?,
                    &mut io::sink(),
                    &system.root,
                    &mut edits,
                )?;
            }
        }
        self.check(catalog)?;
        let mut db = self.db()?;
        let import = Import {
            prior,
            stamp,
            hash,
            label,
            screen,
        };
        if defer {
            // First use in this session, under the system gate. With no
            // journal to replay the parsed XML is already the working view.
            // A different system may have finished parsing in the meantime.
            let mut listing = self.listing.lock().unwrap();
            if Listing::evict(&mut listing, &mut db) {
                *listing = Some(Listing {
                    import: Some(import),
                    ..Listing::indexed(id, Arc::new(list))
                });
                return Ok(());
            }
        }
        // A forced reload replaces any uncommitted listing. Advance past
        // its reserved generations so an in-flight scan cannot match.
        let reserved = self
            .listing
            .lock()
            .unwrap()
            .as_ref()
            .filter(|l| l.id == id && l.import.is_some())
            .map_or(0, |l| 1 + l.scans.len());
        let tx = db.transaction()?;
        import.accept(&tx, id, through, reserved)?;
        let prior = &import.prior;
        if prior.prepared.is_some() {
            retire(&tx, id, through)?;
        } else if through < prior.revision {
            let mut targets = tx.prepare(
                "SELECT DISTINCT path,kind FROM edits JOIN entries USING(system,entry_id)
                WHERE system=? AND in_xml=1",
            )?;
            let mut rows = targets.query([id])?;
            while let Some(row) = rows.next()? {
                let path = Path::new(row.get_ref(0)?.as_str()?);
                if list
                    .get(path, row.get_ref(1)?.as_str()? == "folder")
                    .is_none()
                {
                    return Err(invalid("pending XML target was deleted").into());
                }
            }
            for path in superseded {
                let entry_id = journal::entry_id(&tx, id, &key(&path)?, false)?;
                tx.execute(
                    "DELETE FROM edits WHERE system=? AND entry_id=? AND operation='fill'",
                    params![id, entry_id],
                )?;
                tx.execute("DELETE FROM pending_art WHERE entry_id=?", [entry_id])?;
            }
        }
        projection::replace(&tx, id, &list)?;
        if prior.prepared.is_some() || import.hash == prior.hash {
            // The suffix was authored on top of precisely this prefix.
            replay(&tx, id)?;
        } else if through < prior.revision {
            journal::rebase(&tx, id)?;
        }
        tx.commit()?;
        self.changed(id);
        Ok(())
    }

    pub(super) fn flush(&self, catalog: &Catalog) -> Result<()> {
        self.check(catalog)?;
        let dirty = {
            let db = self.db()?;
            let mut query = db.prepare(
                "SELECT system FROM systems WHERE revision>published_through ORDER BY system",
            )?;
            query
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if dirty.is_empty() {
            return Ok(());
        }
        let mut roots = HashMap::new();
        for item in fs::read_dir(&catalog.root)? {
            let item = item?;
            if item.file_type()?.is_dir() && item.file_name().to_str().is_some() {
                let system = System::new(item.path(), catalog.data.clone());
                roots.insert(system.id.clone(), system);
            }
        }
        for id in dirty {
            let system = roots
                .get(&id)
                .ok_or_else(|| invalid("dirty system is offline"))?;
            let gate = self.ensure(catalog, system)?;
            let _guard = gate
                .files
                .lock()
                .map_err(|_| invalid("interrupted publication"))?;
            self.publish_prefix(catalog, system, None, None)?;
        }
        Ok(())
    }

    pub(super) fn publish_prefix(
        &self,
        catalog: &Catalog,
        system: &System,
        artwork: Option<(NamedTempFile, PathBuf)>,
        mut receipts: Option<receipts::Batch<'_>>,
    ) -> Result<Gamelist> {
        let id = system.id.as_str();
        let (prior, patches) = {
            let db = self.db()?;
            let prior = snapshot(&db, id)?.ok_or_else(|| invalid("unknown system"))?;
            // Only a fresh synchronous fill can carry a one-shot image.
            if artwork.is_some() && (prior.prepared.is_some() || prior.revision == prior.published)
            {
                return Err(invalid("artwork without a pending fill").into());
            }
            if prior.prepared.is_some() {
                drop(db);
                self.refresh(catalog, system, Refresh::Force)?;
                return Ok(Gamelist::default());
            }
            let patches = journal::reduce(&db, id, prior.revision)?;
            (prior, patches)
        };
        if artwork.is_some()
            && !patches
                .iter()
                .any(|patch| patch.fields.iter().any(|(field, _)| *field == "name"))
        {
            return Err(invalid("artwork without a pending title").into());
        }
        let n = prior.revision;
        if n == prior.published {
            return Ok(Gamelist::default());
        }
        let dir = Path::new("gamelists").join(id);
        let (path, existing) = catalog.list_metadata(&dir)?;
        if existing
            .as_ref()
            .is_some_and(|m| m.permissions().readonly())
        {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        }
        if patches.is_empty()
            || (existing.is_none()
                && patches.iter().all(|p| {
                    p.fields
                        .iter()
                        .all(|(f, v)| *f == "favorite" && v == "false")
                }))
        {
            let mut db = self.db()?;
            let tx = db.transaction()?;
            require_one(tx.execute(
                "UPDATE systems SET generation=generation+1,published_through=?
                WHERE system=? AND generation=? AND prepared_through IS NULL",
                params![n, id, prior.generation],
            )?)?;
            retire(&tx, id, n)?;
            self.commit_descriptions(tx, Vec::new())?;
            return Ok(Gamelist::default());
        }
        catalog.writable_directory(&dir)?;
        let mut edits = patch_edits(&patches);
        let (temp, changes, hash) =
            catalog.stage(&path, existing.as_ref(), &system.root, &mut edits)?;
        if let Some(batch) = &mut receipts {
            batch.stage()?;
        }
        #[cfg(test)]
        (catalog.on_save)(SavePoint::Verified(temp.path()));
        if !catalog.defers_publication() {
            for edit in &edits {
                if edit.fields.iter().any(|(name, _)| *name == "name")
                    && catalog.excluded(system, edit.path)?
                {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
                }
            }
        }
        self.check(catalog)?;
        // A provider may supply an image for an unchanged default title.
        let replace = artwork.is_some() || prior.hash.as_deref() != Some(hash.as_bytes());
        let mut generation = prior.generation;
        if replace {
            require_one(self.db()?.execute(
                "UPDATE systems SET generation=generation+1,prepared_through=?,prepared_hash=?
                    WHERE system=? AND generation=? AND prepared_through IS NULL AND revision>=?",
                params![n, hash.as_bytes(), id, generation, n],
            )?)?;
            generation += 1;
            *catalog.eligibility.lock().unwrap() = None;
            #[cfg(test)]
            (catalog.on_save)(SavePoint::Prepared);
            if let Some(image) = publish(temp, &path, existing.as_ref(), artwork)? {
                sync_directory(image.parent().unwrap());
            }
            #[cfg(feature = "metadata-bench")]
            crate::acquisition_stats::replaced();
            #[cfg(test)]
            (catalog.on_save)(SavePoint::Replaced(&path));
            if catalog.defers_publication() {
                sync(&path)?;
            } else {
                sync_directory(path.parent().unwrap());
            }
        }
        if !catalog.defers_publication() {
            // The rename commits a synchronous edit. Nothing after it can
            // fail and invite a duplicate increment. Reimport on next use.
            if let Some(batch) = receipts {
                batch.commit();
            }
            catalog.invalidate();
            return Ok(changes);
        }
        let stamp = Stamp::read(&path.symlink_metadata()?);
        self.check(catalog)?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        require_one(tx.execute(
            "UPDATE systems SET generation=generation+1,published_through=?,prepared_through=NULL,
            prepared_hash=NULL,xml_state='present',xml_size=?,xml_mtime_ns=?,xml_hash=?
            WHERE system=? AND generation=? AND prepared_through IS ? AND prepared_hash IS ?",
            params![
                n,
                stamp.size,
                stamp.modified,
                hash.as_bytes(),
                id,
                generation,
                replace.then_some(n),
                replace.then_some(hash.as_bytes())
            ],
        )?)?;
        retire(&tx, id, n)?;
        acquisition::clear_installed(&tx)?;
        // Verification kept only edited records. All others are unchanged.
        for edit in edits {
            let found = changes.get(edit.path, edit.folder);
            let path: &str = &key(edit.path)?;
            let kind = if edit.folder { "folder" } else { "game" };
            let (entry_id, in_xml): (i64, bool) = tx
                .prepare_cached(
                    "SELECT entry_id,in_xml FROM entries WHERE system=? AND path=? AND kind=?",
                )?
                .query_row([id, path, kind], |row| Ok((row.get(0)?, row.get(1)?)))?;
            // Adding or removing a record can also add or remove its default name.
            let membership_changed = in_xml != found.is_some();
            if membership_changed {
                require_one(tx.execute(
                    "UPDATE entries SET in_xml=? WHERE entry_id=?",
                    params![found.is_some(), entry_id],
                )?)?;
            }
            let empty = Metadata::empty(edit.folder);
            let verified = found.unwrap_or(&empty);
            let activity_only = edit
                .fields
                .iter()
                .all(|(name, _)| journal::is_activity(name));
            if activity_only && !membership_changed {
                projection::put_activity(&tx, id, path, edit.folder, verified)?;
            } else {
                projection::put(&tx, id, path, edit.folder, verified)?;
            }
        }
        replay(&tx, id)?;
        self.commit_descriptions(tx, Vec::new())?;
        self.changed(id);
        Ok(changes)
    }
}

fn replay(db: &Connection, id: &str) -> Result<()> {
    for patch in journal::reduce(db, id, i64::MAX)? {
        let path: &str = &key(&patch.path)?;
        let base = projection::get(db, id, path, patch.folder)?;
        journal::apply_fields(db, id, path, patch.folder, &base, &patch.fields)?;
    }
    Ok(())
}

fn patch_edits(patches: &[journal::Patch]) -> Vec<Edit<'_>> {
    patches
        .iter()
        .map(|patch| Edit {
            path: &patch.path,
            folder: patch.folder,
            fields: patch.fields.clone(),
            increment: None,
        })
        .collect()
}
