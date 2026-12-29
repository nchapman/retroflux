//! CHD v3-v5 preflight and guarded decoder. The allocation-sensitive fields
//! must not be fetched a second time from a possibly changing file.
use crate::{FRAME_BYTES, Track, invalid, track};
use chd::map::{CompressionTypeLegacy as Legacy, CompressionTypeV5 as V5, MapEntry};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Validated geometry, before a core applies its own acceptance limits.
#[derive(Clone, Debug)]
pub struct Header {
    pub version: u32,
    pub file_bytes: u64,
    pub frames: u32,
    pub hunk_bytes: u32,
    pub hunks: u32,
    /// Exact file prefix, including digest fields, for existing state IDs.
    pub prefix: [u8; 124],
}

struct Snapshot {
    header: [u8; 124],
    map: Option<(u64, [u8; 16])>,
}

struct Input<R> {
    reader: BufReader<R>,
    position: u64,
    opening: Option<Snapshot>,
    // chd 0.4.0 discards the I/O kind. Never retain reader-supplied text.
    io_failure: Option<io::ErrorKind>,
}

impl<R: Read + Seek> Input<R> {
    fn read_payload(&mut self, buf: &mut [u8]) -> io::Result<()> {
        // chd 0.4.0 (chdfile.rs, read_compressed_in/read_uncompressed)
        // calls read only once. Complete short reads and retry Interrupted.
        if self.reader.buffer().len() >= buf.len() {
            return self.reader.read_exact(buf);
        }
        if !self.reader.buffer().is_empty() {
            // Refill from the payload start, not partway through it.
            self.reader.seek(SeekFrom::Start(self.position))?;
        }
        if buf.len() < self.reader.capacity() {
            if self.reader.read_exact(buf).is_ok() {
                return Ok(());
            }
            // A refill may have failed beyond this payload, even after
            // consuming a prefix. Retry only the requested range.
            self.reader.seek(SeekFrom::Start(self.position))?;
        }
        // Bypass lookahead for the entire raw read, including short tails.
        self.reader.get_mut().read_exact(buf)
    }
}

impl<R: Read + Seek> Seek for Input<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        // chd 0.4.0 seeks before every payload, even contiguous ones. Keep
        // unread bytes on that exact seek, not across jumps or retries.
        if to != SeekFrom::Start(self.position) || self.reader.buffer().is_empty() {
            self.position = self
                .reader
                .seek(to)
                .inspect_err(|err| self.io_failure = Some(err.kind()))?;
        }
        Ok(self.position)
    }
}

impl<R: Read + Seek> Read for Input<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(snapshot) = &self.opening {
            // No speculative reads until the header and map are validated.
            let n = self.reader.get_mut().read(buf)?;
            let mut overlay = |start: u64, bytes: &[u8]| {
                let first = self.position.max(start);
                let end = (self.position + n as u64).min(start + bytes.len() as u64);
                if first < end {
                    let dst = (first - self.position) as usize;
                    let src = (first - start) as usize;
                    let count = (end - first) as usize;
                    buf[dst..dst + count].copy_from_slice(&bytes[src..src + count]);
                }
            };
            overlay(0, &snapshot.header);
            if let Some((at, data)) = &snapshot.map {
                overlay(*at, data);
            }
            self.position += n as u64;
            return Ok(n);
        }
        self.read_payload(buf)
            .inspect_err(|err| self.io_failure = Some(err.kind()))?;
        self.position += buf.len() as u64;
        Ok(buf.len())
    }
}

pub(super) struct Decoder<R: Read + Seek> {
    image: chd::Chd<Input<R>>,
    compressed: Vec<u8>,
}

fn guard<T>(run: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| Err(invalid("CHD decoder panicked")))
}

fn codec(err: chd::Error) -> io::Error {
    invalid(format!("CHD: {err}"))
}

impl<R: Read + Seek> Decoder<R> {
    pub(super) fn open(mut reader: R) -> io::Result<(Self, Header, Vec<Track>)> {
        guard(|| {
            let (header, tracks, snapshot) = inspect(&mut reader)?;
            let input = Input {
                // Smaller than one frame, so raw hunks bypass the buffer.
                reader: BufReader::with_capacity(2048, reader),
                position: 0,
                opening: Some(snapshot),
                io_failure: None,
            };
            let mut image = chd::Chd::open(input, None).map_err(codec)?;
            image.inner().opening = None;
            let decoder = Self {
                image,
                compressed: Vec::new(),
            };
            for index in 0..header.hunks {
                decoder
                    .resolve(index, &header)
                    .map_err(|err| invalid(format!("CHD hunk {index}: {err}")))?;
            }
            Ok((decoder, header, tracks))
        })
    }

    // Never enter chd-rs's recursive self-hunk path, even on a valid chain.
    fn resolve(&self, mut index: u32, header: &Header) -> io::Result<u32> {
        for _ in 0..=64 {
            let entry = self
                .image
                .map()
                .get_entry(index as usize)
                .ok_or_else(|| invalid("CHD reference outside map"))?;
            let (at, len, raw) = match entry {
                MapEntry::V5Uncompressed(e) => {
                    if e.block_offset() == 0 {
                        return Ok(index);
                    }
                    (e.block_offset(), e.block_size(), true)
                }
                MapEntry::V5Compressed(e) => match e.hunk_type().map_err(codec)? {
                    V5::CompressionSelf => {
                        index = target(e.block_offset())?;
                        continue;
                    }
                    V5::CompressionNone => (e.block_offset(), e.block_size(), true),
                    V5::CompressionType0
                    | V5::CompressionType1
                    | V5::CompressionType2
                    | V5::CompressionType3 => (e.block_offset(), e.block_size(), false),
                    _ => return Err(invalid("unsupported CHD hunk or parent")),
                },
                MapEntry::LegacyEntry(e) => match e.hunk_type().map_err(codec)? {
                    Legacy::SelfHunk => {
                        index = target(e.block_offset())?;
                        continue;
                    }
                    Legacy::Mini => return Ok(index),
                    Legacy::Uncompressed => (e.block_offset(), e.block_size(), true),
                    Legacy::Compressed => (e.block_offset(), e.block_size(), false),
                    _ => return Err(invalid("unsupported legacy CHD hunk or parent")),
                },
            };
            if len == 0
                || len > header.hunk_bytes
                || (raw && len != header.hunk_bytes)
                || at < u64::from(self.image.header().len())
                || at > header.file_bytes.saturating_sub(len.into())
            {
                return Err(invalid("invalid CHD hunk extent"));
            }
            return Ok(index);
        }
        Err(invalid("cyclic or deep CHD hunk reference"))
    }

    pub(super) fn decode(&mut self, index: u32, header: &Header, out: &mut [u8]) -> io::Result<()> {
        let mut resolved = index;
        guard(|| {
            resolved = self.resolve(index, header)?;
            let read = self
                .image
                .hunk(resolved)
                .and_then(|mut hunk| hunk.read_hunk_in(&mut self.compressed, out))
                .map_err(|err| invalid(format!("codec: {err}")))?;
            if read != out.len() {
                return Err(invalid(format!(
                    "short decode: {read} of {} bytes",
                    out.len()
                )));
            }
            // Match chd 0.4.0's verify_block_crc on the resolved physical hunk,
            // including padding. Its byte-at-a-time CRC dominates fast codecs.
            const CRC16: crc::Crc<u16, crc::Table<16>> =
                crc::Crc::<u16, crc::Table<16>>::new(&crc::CRC_16_IBM_3740);
            let entry = self
                .image
                .map()
                .get_entry(resolved as usize)
                .ok_or_else(|| invalid("CHD reference outside map"))?;
            let (bits, expected, actual) = match entry {
                MapEntry::LegacyEntry(e) => {
                    let Some(crc) = e.hunk_crc() else {
                        return Ok(());
                    };
                    (32, crc, crc32fast::hash(out))
                }
                MapEntry::V5Compressed(e) => {
                    (16, u32::from(e.hunk_crc()), u32::from(CRC16.checksum(out)))
                }
                MapEntry::V5Uncompressed(_) => return Ok(()),
            };
            if actual != expected {
                return Err(invalid(format!(
                    "CRC-{bits} mismatch (expected {expected:#x}, got {actual:#x})"
                )));
            }
            Ok(())
        })
        .map_err(|err| {
            let context = format!("CHD hunk {index} (resolved to {resolved})");
            match self.image.inner().io_failure.take() {
                // A hunk shorter than its validated extent is an invalid image,
                // not an end-of-stream notification to the drive.
                Some(io::ErrorKind::UnexpectedEof) => {
                    invalid(format!("{context}: truncated payload"))
                }
                Some(kind) => io::Error::new(kind, format!("{context}: I/O: {kind}")),
                None => invalid(format!("{context}: {err}")),
            }
        })
    }
}

fn target(offset: u64) -> io::Result<u32> {
    u32::try_from(offset).map_err(|_| invalid("oversize CHD reference"))
}

fn inspect(reader: &mut (impl Read + Seek)) -> io::Result<(Header, Vec<Track>, Snapshot)> {
    let size = reader.seek(SeekFrom::End(0))?;
    if !(124..=1 << 32).contains(&size) {
        return Err(invalid("unsupported CHD file length"));
    }
    reader.rewind()?;
    let mut prefix = [0; 124];
    reader.read_exact(&mut prefix)?;
    let word = |i| u32::from_be_bytes(prefix[i..i + 4].try_into().unwrap());
    let wide = |i| u64::from_be_bytes(prefix[i..i + 8].try_into().unwrap());
    let version = word(12);
    if &prefix[..8] != b"MComprHD" || !matches!((version, word(8)), (3, 120) | (4, 108) | (5, 124))
    {
        return Err(invalid("expected CHD v3, v4 or v5"));
    }
    let header_len = u64::from(word(8));
    let (logical, meta, hunk) = match version {
        5 => {
            if word(60) != FRAME_BYTES as u32
                || prefix[104..].iter().any(|&v| v != 0)
                || prefix[16..32]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|id| id == b"avhu")
            {
                return Err(invalid("unsupported CHD units, codec or parent"));
            }
            (wide(32), wide(48), word(56))
        }
        _ => {
            if word(16) & 1 != 0 || word(20) > 2 {
                return Err(invalid("unsupported legacy CHD codec or parent"));
            }
            (wide(28), wide(36), word(if version == 3 { 76 } else { 44 }))
        }
    };
    if !(1..=2_000_000_000).contains(&logical)
        || !logical.is_multiple_of(FRAME_BYTES as u64)
        || !(1..=1024 * 1024).contains(&hunk)
        || !hunk.is_multiple_of(FRAME_BYTES as u32)
    {
        return Err(invalid("unsupported CHD geometry"));
    }
    let hunks = logical.div_ceil(u64::from(hunk));
    let mut snapshot = Snapshot {
        header: prefix,
        map: None,
    };
    if version < 5 {
        if u64::from(word(24)) != hunks || header_len + (hunks + 1) * 16 > size {
            return Err(invalid("invalid legacy CHD map size"));
        }
        // We read metadata ourselves. Hide it from the legacy unit-size
        // heuristic, which walks the whole list and may allocate HD metadata.
        snapshot.header[36..44].fill(0);
    } else {
        let map = wide(40);
        if !(header_len..size).contains(&map) {
            return Err(invalid("invalid CHD map offset"));
        }
        if word(16) == 0 {
            if size - map < 4 * hunks {
                return Err(invalid("truncated CHD map"));
            }
        } else {
            let mut data = [0; 16];
            reader.seek(SeekFrom::Start(map))?;
            reader.read_exact(&mut data)?;
            let len = u64::from(u32::from_be_bytes(data[..4].try_into().unwrap()));
            if len == 0
                || len > 12 * hunks + 256
                || len + 16 > size - map
                || data[12] > 24
                || data[13] > 32
                || data[14] > 32
            {
                return Err(invalid("invalid compressed CHD map header"));
            }
            snapshot.map = Some((map, data));
        }
    }
    let frames = (logical / FRAME_BYTES as u64) as u32;
    let tracks = track::tracks(reader, meta, header_len, size, frames)?;
    Ok((
        Header {
            version,
            file_bytes: size,
            frames,
            hunk_bytes: hunk,
            hunks: hunks as u32,
            prefix,
        },
        tracks,
        snapshot,
    ))
}
