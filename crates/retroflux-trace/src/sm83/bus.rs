//! CPU-originated accesses only. DMA and PPU accesses are not CPU bus events.

use std::fmt;
use std::io::{self, Read, Write};

use super::{Format, Model, TraceHeader, invalid};

pub(super) const RECORD_BYTES: usize = 13;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Kind {
    /// Includes both opcode bytes of a CB-prefixed instruction.
    Fetch = 0,
    /// Includes immediate operands.
    Read = 1,
    Write = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event {
    /// CPU T-cycles since the first post-boot fetch, including idle time.
    pub ticks: u64,
    pub address: u16,
    pub data: u8,
    pub kind: Kind,
}

impl Event {
    /// Emit a single raw adapter record, without the file header.
    pub fn write_to(&self, mut out: impl Write) -> io::Result<()> {
        out.write_all(&self.ticks.to_le_bytes())?;
        out.write_all(&self.address.to_le_bytes())?;
        out.write_all(&[self.data, self.kind as u8, 0])
    }

    pub(super) fn read_from(mut input: impl Read) -> io::Result<Self> {
        let mut bytes = [0; RECORD_BYTES];
        input.read_exact(&mut bytes)?;
        if bytes[12] != 0 {
            return Err(invalid("reserved bus byte must be zero"));
        }
        Ok(Self {
            ticks: u64::from_le_bytes(bytes[..8].try_into().unwrap()),
            address: u16::from_le_bytes([bytes[8], bytes[9]]),
            data: bytes[10],
            kind: match bytes[11] {
                0 => Kind::Fetch,
                1 => Kind::Read,
                2 => Kind::Write,
                _ => return Err(invalid("unknown bus event kind")),
            },
        })
    }
}

impl fmt::Display for Event {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "t={} {:?} address={:04X} data={:02X}",
            self.ticks, self.kind, self.address, self.data
        )
    }
}

/// A complete trace of exactly `events` CPU accesses, not instructions.
pub struct Writer<W>(super::TraceWriter<W>);

impl<W: Write> Writer<W> {
    pub fn new(out: W, model: Model, rom: &[u8], events: u32) -> io::Result<Self> {
        let header = TraceHeader::new(Format::Bus, model, rom, events);
        super::TraceWriter::new(out, header).map(Self)
    }

    pub fn push(&mut self, event: Event) -> io::Result<()> {
        self.0.push(super::Record::Bus(event))
    }

    pub fn finish(self) -> io::Result<W> {
        self.0.finish()
    }
}
