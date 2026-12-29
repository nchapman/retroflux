//! Content used by save ownership and state compatibility, not recordings.

use std::io::{self, Read, Seek, SeekFrom};

use blake3::{Hash, Hasher};

use super::{GameFiles, with_suffix};
use crate::SubsystemIdentity;

/// Reading a whole disc from an SD card takes up to a minute. Sample anything
/// larger than this, which no cartridge up to the GBA's exceeds.
const WHOLE: u64 = 32 * 1024 * 1024;
const SAMPLES: u64 = 64;
const SAMPLE: u64 = 64 * 1024;
const CHD_HEADER: usize = 124;

/// Identifies a game independently of its path and archive. Unlike a recording's
/// content ID this doesn't prove that every byte of a large image is the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentId {
    pub(crate) current: Hash,
    // Tag disc records so a different disc needn't be read in full to
    // distinguish it from a whole-image owner. Leave small games unchanged.
    pub(super) disc: bool,
    // Earlier versions wrote states against the whole image, then samples.
    pub(crate) previous: [Option<Hash>; 2],
}

impl ContentId {
    pub(super) fn single(current: Hash) -> Self {
        Self {
            current,
            disc: false,
            previous: [None; 2],
        }
    }

    /// Use a CHD v5 digest, samples of large images, or every byte otherwise.
    /// Use [GameFiles::identify] when opening existing saves.
    pub fn new(content: Option<impl Read + Seek>) -> io::Result<Self> {
        Self::read(content, None)
    }

    fn read(content: Option<impl Read + Seek>, files: Option<&GameFiles>) -> io::Result<Self> {
        let Some(mut content) = content else {
            return Ok(Self::single(blake3::hash(&[0])));
        };
        let size = content.seek(SeekFrom::End(0))?;
        content.rewind()?;
        let mut header = [0; CHD_HEADER];
        let prefix = &mut header[..size.min(CHD_HEADER as u64) as usize];
        content.read_exact(prefix)?;
        let chd = chd_id(prefix);
        if chd.is_none() && size <= WHOLE {
            return Ok(Self::single(whole(prefix, content, size)?));
        }

        // This is only a hint about which older hashes we may need. Claim
        // checks ownership again under the name lock before opening any save.
        let owner = files.map(GameFiles::owner).transpose()?.flatten();
        let (legacy, copied) = match (files, &owner) {
            (Some(files), Some(Owner::Legacy(id))) if files.exist()? => (Some(*id), false),
            (Some(files), None) => (None, files.states_exist(false)?),
            _ => (None, false),
        };
        let migrate = legacy.is_some() || copied;
        let mut samples = Vec::new();
        let sampled = if size > WHOLE && (chd.is_none() || migrate) {
            Some(sample_id(
                &mut content,
                size,
                prefix,
                migrate.then_some(&mut samples),
            )?)
        } else {
            None
        };
        let current = chd.or(sampled).expect("large image or CHD");
        if let Some(Owner::Known(saved)) = owner
            && saved.current == current
        {
            return Ok(saved);
        }
        let mut id = Self::single(current);
        id.disc = true;
        if !migrate || legacy == Some(current) {
            return Ok(id);
        }
        // A copied state may have used either earlier identity. With an
        // ownership record we only need the one it proves belongs to us.
        if sampled.is_some() && legacy == sampled {
            id.previous[0] = sampled;
            return Ok(id);
        }
        let full = if samples.is_empty() {
            whole(prefix, content, size)?
        } else {
            fill_gaps(content, size, &samples)?
        };
        if copied || legacy == Some(full) {
            id.previous[0] = Some(full);
        }
        if copied && sampled != Some(current) {
            id.previous[1] = sampled;
        }
        Ok(id)
    }

    /// A playlist or disc sheet. These are short texts that players edit, for
    /// example to add a disc or fix a file name, without it being another game.
    /// Two of them with one name are taken to be the same game.
    pub fn sheet() -> Self {
        Self::single(blake3::hash(&[2]))
    }

    pub(super) fn encode(self) -> String {
        if !self.disc {
            return self.current.to_string();
        }
        let mut record = format!("v2 {}", self.current);
        for id in self.previous.into_iter().flatten() {
            record.push(' ');
            record.push_str(&id.to_hex());
        }
        record
    }
}

fn whole(prefix: &[u8], reader: impl Read, size: u64) -> io::Result<Hash> {
    let mut hash = Hasher::new();
    hash.update(&[1]).update(prefix);
    hash_exact(&mut hash, reader, size - prefix.len() as u64)?;
    Ok(hash.finalize())
}

fn hash_exact(hash: &mut Hasher, reader: impl Read, bytes: u64) -> io::Result<()> {
    let mut part = reader.take(bytes);
    hash.update_reader(&mut part)?;
    if part.limit() != 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

fn sample_id(
    content: &mut (impl Read + Seek),
    size: u64,
    prefix: &[u8],
    mut keep: Option<&mut Vec<u8>>,
) -> io::Result<Hash> {
    let mut hash = Hasher::new();
    hash.update(&[3]).update(&size.to_le_bytes());
    let mut sample = vec![0; SAMPLE as usize];
    for start in offsets(size) {
        if start == 0 {
            sample[..prefix.len()].copy_from_slice(prefix);
            content.read_exact(&mut sample[prefix.len()..])?;
        } else {
            content.seek(SeekFrom::Start(start))?;
            content.read_exact(&mut sample)?;
        }
        hash.update(&sample);
        if let Some(samples) = &mut keep {
            samples.extend_from_slice(&sample);
        }
    }
    Ok(hash.finalize())
}

// Only when checking a whole-image owner. Reuse the samples so that even
// this one-time verification never reads any byte twice.
fn fill_gaps(mut content: impl Read + Seek, size: u64, samples: &[u8]) -> io::Result<Hash> {
    let mut hash = Hasher::new();
    hash.update(&[1]);
    let mut end = 0;
    for (start, sample) in offsets(size).zip(samples.as_chunks::<{ SAMPLE as usize }>().0) {
        if start > end {
            content.seek(SeekFrom::Start(end))?;
            hash_exact(&mut hash, &mut content, start - end)?;
        }
        hash.update(sample);
        end = start + SAMPLE;
    }
    Ok(hash.finalize())
}

fn offsets(size: u64) -> impl Iterator<Item = u64> {
    let last = size - SAMPLE;
    (0..SAMPLES).map(move |i| {
        if i == SAMPLES - 1 {
            last
        } else {
            last / (SAMPLES - 1) * i
        }
    })
}

// MAME src/lib/util/chd.h, v5: combined raw data and metadata SHA-1,
// not the raw SHA-1 at 64 or the parent SHA-1 at 104.
fn chd_id(header: &[u8]) -> Option<Hash> {
    if header.len() != CHD_HEADER
        || &header[..8] != b"MComprHD"
        || header[8..12] != (CHD_HEADER as u32).to_be_bytes()
        || header[12..16] != 5u32.to_be_bytes()
    {
        return None;
    }
    let combined = &header[84..104];
    (combined != [0; 20]).then(|| Hasher::new().update(&[4]).update(combined).finalize())
}

impl From<SubsystemIdentity> for ContentId {
    fn from(identity: SubsystemIdentity) -> Self {
        Self::single(identity.content_id().into())
    }
}

pub(super) enum Owner {
    Damaged,
    Legacy(Hash),
    Known(ContentId),
}

impl Owner {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.trim_ascii();
        let Some(record) = bytes.strip_prefix(b"v2 ") else {
            return Hash::from_hex(bytes).ok().map(Self::Legacy);
        };
        let mut fields = record.split(|&byte| byte == b' ');
        let mut id = ContentId::single(Hash::from_hex(fields.next()?).ok()?);
        id.disc = true;
        for (index, field) in fields.enumerate() {
            *id.previous.get_mut(index)? = Some(Hash::from_hex(field).ok()?);
        }
        Some(Self::Known(id))
    }
}

impl GameFiles {
    /// Identify the content once for ownership and states, including saves made
    /// before the frontend could identify a disc without reading every byte.
    pub fn identify(&self, content: Option<impl Read + Seek>) -> io::Result<ContentId> {
        ContentId::read(content, Some(self))
    }

    pub(super) fn owner(&self) -> io::Result<Option<Owner>> {
        match std::fs::read(with_suffix(&self.save_record, "game")) {
            Ok(bytes) => Ok(Some(Owner::parse(&bytes).unwrap_or(Owner::Damaged))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}
