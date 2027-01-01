use super::*;
/// Next action for a physical game. A recovered path is untrusted; validate
/// it against the provider's static image rules again before fetching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetadataNeed {
    Present,
    Identify,
    Artwork(String),
}

impl Catalog {
    /// Inspect one system in input order. `state` must be a private, existing
    /// directory dedicated to this library, outside both portable trees.
    /// As with `needs_metadata`, populated snapshots can decline a lookup,
    /// never authorize one. Pending images always use the current gamelist.
    pub fn metadata_needs(&self, games: &[Game], state: &Path) -> io::Result<Vec<MetadataNeed>> {
        if games.is_empty() {
            return Ok(Vec::new());
        }
        self.with_store(|store| store.needs(self, games, self.receipt_dir(state)))
    }

    // In-memory catalogs have no persistent database for crash recovery.
    // Keep their image receipts in the caller's private state directory.
    fn receipt_dir<'a>(&self, state: &'a Path) -> Option<&'a Path> {
        (!self.defers_publication()).then_some(state)
    }

    /// Commit eligible text together. `Enrichment::artwork` must be absent;
    /// optional remote paths have already been validated by the provider.
    pub fn publish_metadata(
        &self,
        updates: &[(Game, Enrichment, Option<String>)],
        state: &Path,
    ) -> io::Result<Vec<Game>> {
        if updates.is_empty() {
            return Ok(Vec::new());
        }
        self.with_store(|store| store.publish(self, updates, self.receipt_dir(state)))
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
        self.with_store(|store| store.artwork(self, game, remote, bytes, self.receipt_dir(state)))
    }
}
