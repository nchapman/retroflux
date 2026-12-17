//! Independently decodable Zstandard blocks. Both allocation bounds come from
//! the format, never from a length or window advertised by a compressed frame.
use std::io::{self, Read, Write};

use super::{FRAME_BYTES, invalid};

const STEPS: usize = 4096;
const RAW: usize = STEPS * FRAME_BYTES;
const MAX_ENCODED: usize = 192 * 1024;

pub(super) struct Encoder {
    codec: zstd::bulk::Compressor<'static>,
    raw: Vec<u8>,
}

impl Encoder {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            codec: zstd::bulk::Compressor::new(3)?,
            raw: Vec::with_capacity(RAW),
        })
    }

    pub fn push(&mut self, file: &mut impl Write, frame: &[u8; FRAME_BYTES]) -> io::Result<()> {
        self.raw.extend_from_slice(frame);
        if self.raw.len() == RAW {
            self.flush(file)?;
        }
        Ok(())
    }

    pub fn flush(&mut self, file: &mut impl Write) -> io::Result<()> {
        if !self.raw.is_empty() {
            let encoded = self.codec.compress(&self.raw)?;
            if encoded.len() > MAX_ENCODED {
                return Err(invalid("compressed recording block too large"));
            }
            file.write_all(&(encoded.len() as u32).to_le_bytes())?;
            file.write_all(&encoded)?;
            self.raw.clear();
        }
        Ok(())
    }
}

pub(super) struct Decoder {
    codec: zstd::bulk::Decompressor<'static>,
    encoded: Vec<u8>,
    raw: Vec<u8>,
    offset: usize,
}

impl Decoder {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            codec: zstd::bulk::Decompressor::new()?,
            encoded: Vec::new(),
            raw: Vec::new(),
            offset: 0,
        })
    }

    pub fn block(&mut self, file: &mut impl Read, remaining: u64) -> io::Result<&[u8]> {
        let mut length = [0; 4];
        file.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        if !(1..=MAX_ENCODED).contains(&length) {
            return Err(invalid("invalid recording block length"));
        }
        self.encoded.resize(length, 0);
        file.read_exact(&mut self.encoded)?;
        if zstd::zstd_safe::find_frame_compressed_size(&self.encoded) != Ok(length) {
            return Err(invalid("expected one Zstandard frame per recording block"));
        }
        let expected = remaining.min(STEPS as u64) as usize * FRAME_BYTES;
        self.raw.resize(expected, 0);
        let actual = self
            .codec
            .decompress_to_buffer(&self.encoded, self.raw.as_mut_slice())
            .map_err(|_| invalid("invalid compressed recording block"))?;
        if actual != expected {
            return Err(invalid("recording block does not match step count"));
        }
        self.offset = 0;
        Ok(&self.raw)
    }

    pub fn read(&mut self, file: &mut impl Read, remaining: u64) -> io::Result<[u8; FRAME_BYTES]> {
        if self.offset == self.raw.len() {
            self.block(file, remaining)?;
        }
        let start = self.offset;
        self.offset += FRAME_BYTES;
        Ok(self.raw[start..self.offset].try_into().unwrap())
    }
}
