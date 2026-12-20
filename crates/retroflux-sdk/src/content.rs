use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use crate::CoreError;

/// An opened read-only image and its Retroflux recording identity.
/// The handle is rewound after hashing. Keep it for the lifetime of the machine;
/// never reopen by name or include a host path in a snapshot.
pub struct PathContent {
    pub file: File,
    pub size: u64,
    /// BLAKE3 of the content marker `0x01` followed by the entire image.
    pub content_id: [u8; 32],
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
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;
        let size = metadata.len();
        if !metadata.is_file() || size == 0 {
            return Err("expected nonempty regular content file".into());
        }
        // Match retroflux_recording::content_id(Some(reader)) without linking
        // recording codecs into a core or hashing unbounded concurrent appends.
        let mut hash = blake3::Hasher::new();
        hash.update(&[1]).update_reader(file.by_ref().take(size))?;
        if hash.count() - 1 != size || file.read(&mut [0])? != 0 {
            return Err("content length changed while hashing".into());
        }
        file.rewind()?;
        Ok(Self {
            file,
            size,
            content_id: *hash.finalize().as_bytes(),
        })
    }
}
