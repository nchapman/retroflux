use super::*;
use receipts::Receipt;
use std::collections::HashSet;

/// Next action for a physical game. A recovered path is untrusted; validate
/// it against the provider's static image rules again before fetching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetadataNeed {
    Present,
    Identify,
    Artwork(String),
}

enum Inspection {
    Preflight,
    Publication,
}

struct Row<'a> {
    relative: &'a Path,
    receipt: Receipt,
    need: MetadataNeed,
}

struct Batch<'a> {
    path: PathBuf,
    existing: Option<fs::Metadata>,
    rows: Vec<Row<'a>>,
}

impl Catalog {
    /// Inspect one system in input order. `state` must be a private, existing
    /// directory dedicated to this library, outside both portable trees.
    /// As with `needs_metadata`, populated snapshots can decline a lookup,
    /// never authorize one. Pending images always use the current gamelist.
    pub fn metadata_needs(&self, games: &[Game], state: &Path) -> io::Result<Vec<MetadataNeed>> {
        let Some(first) = games.first() else {
            return Ok(Vec::new());
        };
        #[cfg(feature = "sqlite-catalog")]
        if let Some(store) = &self.working {
            return store.needs(self, games);
        }
        let _writer = self.lock_writer()?;
        #[cfg(feature = "sqlite-bench")]
        if let Some(store) = &self.sweep {
            return store.needs(self, games);
        }
        let batch =
            self.inspect_batch(&first.system, games.iter(), state, Inspection::Preflight)?;
        Ok(batch.rows.into_iter().map(|row| row.need).collect())
    }

    // Called only under the shared writer, including when an image finishes.
    fn inspect_batch<'a>(
        &self,
        system: &System,
        games: impl Iterator<Item = &'a Game>,
        state: &Path,
        inspection: Inspection,
    ) -> io::Result<Batch<'a>> {
        let pending = receipts::check(state)?;
        self.check_system(system)?;
        let physical = self
            .root
            .canonicalize()?
            .join(system.root.file_name().unwrap());
        let (path, existing) = self.list_metadata(&Path::new("gamelists").join(&system.id))?;
        let mut populated = matches!(inspection, Inspection::Preflight) && existing.is_some();
        // A bare selection may be missing the description that discovery
        // already loaded. A display hit can only veto, never approve work.
        let listing = if populated {
            let generation = self.ownership()?.generation.load(Ordering::Acquire);
            self.cache
                .lock()
                .unwrap()
                .as_ref()
                .filter(|entry| {
                    existing
                        .as_ref()
                        .is_some_and(|meta| entry.matches(generation, system, meta))
                })
                .map(|entry| entry.list.clone())
        } else {
            None
        };
        let mut rows = Vec::new();
        for game in games {
            if *game.system != *system {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let relative = Self::game_path(game)?;
            let receipt = Receipt::new(state, &physical.join(relative));
            populated = populated
                && listing
                    .as_ref()
                    .map_or(Some(&game.metadata), |list| list.get(relative, false))
                    .is_some_and(|metadata| metadata.curated_for(relative))
                && (!pending || !receipt.exists()?);
            rows.push(Row {
                relative,
                receipt,
                need: MetadataNeed::Present,
            });
        }
        // A discovery cursor already holds the listing. Avoid hashing a
        // multi-MiB file for every 16 populated rows on coarse filesystems.
        // Never skip a pending receipt, a mixed batch or a publication.
        if populated {
            return Ok(Batch {
                path,
                existing,
                rows,
            });
        }
        let present = directory(&system.root)?;
        let paths: Vec<_> = rows.iter().map(|row| row.relative).collect();
        let probes = self.inspect(&path, existing.as_ref(), &system.root, &paths)?;
        let mut excluded = self.exclusions(system);
        for (row, probe) in rows.iter_mut().zip(probes) {
            let blocked = probe.blocked
                || !present
                || regular(&system.root, row.relative)?.is_none()
                || excluded(row.relative)?;
            row.need =
                if let Some(remote) = row.receipt.recover(probe.saved.filter(|_| !blocked))? {
                    MetadataNeed::Artwork(remote)
                } else if !blocked && probe.eligible() {
                    MetadataNeed::Identify
                } else {
                    MetadataNeed::Present
                };
        }
        Ok(Batch {
            path,
            existing,
            rows,
        })
    }

    /// Commit eligible text together. `Enrichment::artwork` must be absent;
    /// optional remote paths have already been validated by the provider.
    pub fn publish_metadata(
        &self,
        updates: &[(Game, Enrichment, Option<String>)],
        state: &Path,
    ) -> io::Result<Vec<Game>> {
        let Some((first, _, _)) = updates.first() else {
            return Ok(Vec::new());
        };
        #[cfg(feature = "sqlite-catalog")]
        if let Some(store) = &self.working {
            return store.publish(self, updates);
        }
        let _writer = self.lock_writer()?;
        #[cfg(feature = "sqlite-bench")]
        if let Some(store) = &self.sweep {
            return store.publish(self, updates);
        }
        let system = &first.system;
        let batch = self.inspect_batch(
            system,
            updates.iter().map(|u| &u.0),
            state,
            Inspection::Publication,
        )?;
        let mut seen = HashSet::new();
        let mut edits = Vec::new();
        let mut selected = Vec::new();
        for ((game, data, remote), row) in updates.iter().zip(batch.rows) {
            let Row {
                relative,
                receipt,
                need,
            } = row;
            if need != MetadataNeed::Identify || !seen.insert(relative) {
                continue;
            }
            if data.artwork.is_some() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            edits.push(data.edit(relative)?);
            selected.push((game, receipt, remote.as_deref()));
        }
        if edits.is_empty() {
            return Ok(Vec::new());
        }
        let existing = batch.existing.as_ref();
        if existing.is_some_and(|m| m.permissions().readonly()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.writable_directory(&Path::new("gamelists").join(&system.id))?;
        let (temp, changes, _) = self.stage(&batch.path, existing, &system.root, &mut edits)?;
        let mut committed = Vec::with_capacity(selected.len());
        let mut pending = Vec::new();
        for ((game, receipt, remote), edit) in selected.into_iter().zip(&edits) {
            let metadata = changes.get(edit.path, false).expect("verified game name");
            if let Some(remote) = remote {
                pending.push((receipt, metadata.description_hash(), remote));
            }
            committed.push(Game::with_metadata(
                game.path.clone(),
                system.clone(),
                metadata.clone(),
            ));
        }
        receipts::save_all(state, &pending)?;
        #[cfg(test)]
        (self.on_save)(SavePoint::Verified(temp.path()));
        let mut excluded = self.exclusions(system);
        for edit in &edits {
            if excluded(edit.path)? {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
        self.publish_list(system, temp, &batch.path, existing, None)?;
        Ok(committed)
    }

    /// Install caller-validated image bytes only for this still-pending path.
    pub fn publish_artwork(
        &self,
        game: &Game,
        remote: &str,
        bytes: &[u8],
        state: &Path,
    ) -> io::Result<bool> {
        if bytes.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(feature = "sqlite-catalog")]
        if let Some(store) = &self.working {
            return store.artwork(self, game, remote, bytes);
        }
        let _writer = self.lock_writer()?;
        #[cfg(feature = "sqlite-bench")]
        if let Some(store) = &self.sweep {
            return store.artwork(self, game, remote, bytes);
        }
        let batch = self.inspect_batch(
            &game.system,
            std::iter::once(game),
            state,
            Inspection::Publication,
        )?;
        let Row {
            relative,
            receipt,
            need,
        } = &batch.rows[0];
        if !matches!(need, MetadataNeed::Artwork(path) if path == remote) {
            return Ok(false);
        }
        if !self.install_artwork(game, relative, bytes)? {
            receipt.clear()?;
            return Ok(false);
        }
        // The image is committed. If cleanup fails, the next inspection will
        // retire the receipt on seeing existing media, as after a crash.
        let _ = receipt.clear();
        Ok(true)
    }

    pub(super) fn install_artwork(
        &self,
        game: &Game,
        relative: &Path,
        bytes: &[u8],
    ) -> io::Result<bool> {
        let (file, destination) = self.stage_artwork(game, relative, bytes)?;
        if self.excluded(&game.system, relative)? {
            return Ok(false);
        }
        match persist_new(file, &destination) {
            Ok(()) => sync_directory(destination.parent().unwrap()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
            Err(e) => return Err(e),
        }
        Ok(true)
    }
}
