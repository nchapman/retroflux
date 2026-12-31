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
    pub fn metadata_needs(&self, games: &[Game], state: &Path) -> io::Result<Vec<MetadataNeed>> {
        let Some(first) = games.first() else {
            return Ok(Vec::new());
        };
        let _writer = self.writer.lock().unwrap();
        let batch = self.inspect_batch(&first.system, games.iter(), state)?;
        Ok(batch.rows.into_iter().map(|row| row.need).collect())
    }

    // Called only under the shared writer, including when an image finishes.
    fn inspect_batch<'a>(
        &self,
        system: &System,
        games: impl Iterator<Item = &'a Game>,
        state: &Path,
    ) -> io::Result<Batch<'a>> {
        receipts::check(state)?;
        self.check_system(system)?;
        let physical = self
            .root
            .canonicalize()?
            .join(system.root.file_name().unwrap());
        let mut paths = Vec::new();
        for game in games {
            if *game.system != *system {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            paths.push(Self::game_path(game)?);
        }
        let present = directory(&system.root)?;
        let (path, existing) = self.list_metadata(&Path::new("gamelists").join(&system.id))?;
        let probes = metadata::inspect(&path, existing.as_ref(), &system.root, &paths)?;
        let mut rows = Vec::with_capacity(paths.len());
        for (relative, probe) in paths.into_iter().zip(probes) {
            let blocked = probe.blocked
                || !present
                || regular(&system.root, relative)?.is_none()
                || self.excluded(system, relative)?;
            let receipt = Receipt::new(state, &physical.join(relative));
            let need = if let Some(remote) = receipt.recover(probe.saved.filter(|_| !blocked))? {
                MetadataNeed::Artwork(remote)
            } else if !blocked && probe.eligible() {
                MetadataNeed::Identify
            } else {
                MetadataNeed::Present
            };
            rows.push(Row {
                relative,
                receipt,
                need,
            });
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
        let _writer = self.writer.lock().unwrap();
        let system = &first.system;
        let batch = self.inspect_batch(system, updates.iter().map(|u| &u.0), state)?;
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
        let (temp, changes) = self.stage(&batch.path, existing, &system.root, &mut edits)?;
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
        for edit in &edits {
            if self.excluded(system, edit.path)? {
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
        let _writer = self.writer.lock().unwrap();
        let batch = self.inspect_batch(&game.system, std::iter::once(game), state)?;
        let Row {
            relative,
            receipt,
            need,
        } = &batch.rows[0];
        if !matches!(need, MetadataNeed::Artwork(path) if path == remote) {
            return Ok(false);
        }
        let (file, destination) = self.stage_artwork(game, relative, bytes)?;
        if self.excluded(&game.system, relative)? {
            receipt.clear()?;
            return Ok(false);
        }
        match persist_new(file, &destination) {
            Ok(()) => sync_directory(destination.parent().unwrap()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                receipt.clear()?;
                return Ok(false);
            }
            Err(e) => return Err(e),
        }
        // The image is committed. If cleanup fails, the next inspection will
        // retire the receipt on seeing existing media, as after a crash.
        let _ = receipt.clear();
        Ok(true)
    }
}
