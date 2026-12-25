//! Path-independent identity for an ordered, possibly sparse content set.
use std::io::{self, Read};
use std::path::Path;

use blake3::{Hash, Hasher};

use crate::SaveFile;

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

    /// The same extension can occur on multiple components or regions.
    pub fn open_memory(
        self,
        directory: &Path,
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
        let path = directory
            .canonicalize()?
            .join(format!("{key}-{slot}-{id}.{extension}"));
        SaveFile::open_path(path, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StateSlots;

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
        let slots = StateSlots::for_subsystem(dir.path(), "a", "1", original).unwrap();
        let ordinary =
            StateSlots::new(dir.path(), "a", "1", Some(&original.content_id()[..])).unwrap();
        assert_ne!(slots.path(0), ordinary.path(0));
        assert!(
            original
                .open_memory(dir.path(), "a", 0, 0, "../sav", 1)
                .is_err()
        );
    }
}
