//! Path-independent identity for an ordered, possibly sparse content set.
use std::io::{self, Read};

use blake3::{Hash, Hasher};

use crate::{SaveFile, SaveFolders, StateSlots};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubsystemIdentity(Hash);

impl SubsystemIdentity {
    /// Hash each selected component independently so boundaries, order and
    /// absent slots are significant. Never hash a temporary extraction path.
    pub fn new<R: Read>(
        ident: &str,
        slots: impl IntoIterator<Item = io::Result<Option<R>>>,
    ) -> io::Result<Self> {
        let mut key = Hasher::new_derive_key("retroflux subsystem content v1");
        key.update(&(ident.len() as u64).to_le_bytes());
        key.update(ident.as_bytes());
        for slot in slots {
            if let Some(reader) = slot? {
                let mut component = Hasher::new();
                component.update_reader(reader)?;
                key.update(&[1]);
                key.update(component.finalize().as_bytes());
            } else {
                key.update(&[0]);
            }
        }
        Ok(Self(key.finalize()))
    }

    /// Like a single-file recording, this identity is independent of core build.
    pub fn content_id(self) -> [u8; 32] {
        *self.0.as_bytes()
    }

    pub(crate) fn save_key(self, core: &str) -> Hash {
        let mut key = Hasher::new_derive_key("retroflux subsystem saves v1");
        key.update(self.0.as_bytes());
        key.update(core.as_bytes());
        key.finalize()
    }

    /// Several files have no single name to share, so name states by content.
    pub fn states(
        self,
        folders: &SaveFolders,
        core: &str,
        version: &str,
    ) -> io::Result<StateSlots> {
        let key = self.save_key(core).to_hex();
        StateSlots::open(
            folders.states.join(key.as_str()),
            folders.private.join("states").join(key.as_str()),
            core,
            version,
            self.into(),
        )
    }

    /// The same extension can occur on multiple components or regions.
    pub fn open_memory(
        self,
        folders: &SaveFolders,
        core: &str,
        slot: usize,
        id: u32,
        extension: &str,
        size: usize,
    ) -> io::Result<SaveFile> {
        if extension.is_empty()
            || extension.len() > 32
            || !extension.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(io::Error::other("invalid subsystem save extension"));
        }
        let key = self.save_key(core).to_hex();
        let name = format!("{key}-{slot}-{id}.{extension}");
        SaveFile::open(
            folders.saves.join(&name),
            &folders.private.join("saves").join(&name),
            size,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsystem_identity_separates_order_gaps_boundaries_and_platforms() {
        let hash = |name, slots: &[Option<&[u8]>]| {
            SubsystemIdentity::new(name, slots.iter().copied().map(Ok)).unwrap()
        };
        let original = hash("link", &[Some(b"a"), None, Some(b"bc")]);
        for other in [
            hash("link", &[Some(b"ab"), None, Some(b"c")]),
            hash("link", &[Some(b"bc"), None, Some(b"a")]),
            hash("link", &[Some(b"a"), Some(b"bc"), None]),
            hash("link", &[Some(b"a"), Some(b""), Some(b"bc")]),
            hash("link", &[Some(b"a"), Some(b"bc")]),
            hash("other", &[Some(b"a"), None, Some(b"bc")]),
        ] {
            assert_ne!(original, other);
        }
        assert_ne!(original.save_key("a"), original.save_key("b"));
        let dir = tempfile::tempdir().unwrap();
        let folders = SaveFolders::within(dir.path());
        let states = |core| original.states(&folders, core, "1").unwrap().path(0);
        assert_ne!(states("a"), states("b"));
        assert!(
            original
                .open_memory(&folders, "a", 0, 0, "../sav", 1)
                .is_err()
        );
    }
}
