use std::fs::File;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use crate::CoreError;

/// An opened read-only image. Keep the handle for the lifetime of the machine;
/// never reopen by name or include a host path in a snapshot.
pub struct PathContent {
    pub file: File,
    pub size: u64,
    /// Original absolute path for metadata only. This need not be UTF-8 and
    /// grants no authority to reopen the image or access companion files.
    pub source: PathBuf,
}

impl PathContent {
    pub(crate) fn open(path: &Path, extensions: &[&str]) -> Result<Self, CoreError> {
        if !path.is_absolute() {
            return Err("content path must be absolute".into());
        }
        let extension = path.extension().and_then(|ext| ext.to_str());
        if !extensions.is_empty()
            && !extension.is_some_and(|ext| extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)))
        {
            return Err("unsupported content extension".into());
        }
        // Reject special files before opening (notably blocking FIFOs), then
        // derive both length and identity from the handle we actually deliver.
        if !path.metadata()?.is_file() {
            return Err("expected regular content file".into());
        }
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        let size = metadata.len();
        if !metadata.is_file() || size == 0 {
            return Err("expected nonempty regular content file".into());
        }
        Ok(Self {
            file,
            size,
            source: path.to_owned(),
        })
    }

    /// The Retroflux recording identity: BLAKE3 of the content marker `0x01`
    /// followed by the entire image. This reads all of it, which takes a slow
    /// disk half a minute for a large disc, so ask only if a snapshot or save
    /// needs it. The handle is rewound even on a read error, if seeking succeeds.
    ///
    /// # Errors
    /// If the image cannot be read, or its length changes meanwhile.
    pub fn content_id(&mut self) -> Result<[u8; 32], CoreError> {
        self.file.rewind()?;
        let result = self.hash_image();
        self.file.rewind()?;
        result
    }

    fn hash_image(&mut self) -> Result<[u8; 32], CoreError> {
        // Match retroflux_recording::content_id(Some(reader)) without linking
        // recording codecs into a core or hashing unbounded concurrent appends.
        let mut hash = blake3::Hasher::new();
        hash.update(&[1])
            .update_reader(self.file.by_ref().take(self.size))?;
        if hash.count() - 1 != self.size || self.file.read(&mut [0])? != 0 {
            return Err("content length changed while hashing".into());
        }
        Ok(*hash.finalize().as_bytes())
    }
}
