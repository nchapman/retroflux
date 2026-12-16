//! Fetch-boundary Game Boy CPU traces. All integers are little-endian on disk.
//! A capture starts at the first post-boot fetch with neutral controls.

use std::fmt;
use std::io::{self, Read, Write};

const MAGIC: &[u8; 8] = b"RFXSM83\x01";
const HEADER_BYTES: u64 = 8 + 1 + 4 + 32;
const RECORD_BYTES: usize = 22;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Model {
    Dmg,
    Cgb,
}

/// Register state immediately before fetching the instruction at `pc`.
/// Use the bytes already fetched by the CPU; do not perform diagnostic reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Instruction {
    /// CPU T-cycles since first fetch, including idle time and interrupt entry.
    pub ticks: u64,
    pub pc: u16,
    /// First opcode byte, or 0xcb00 | extension for a prefixed instruction.
    pub opcode: u16,
    pub sp: u16,
    pub a: u8,
    pub f: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub h: u8,
    pub l: u8,
}

impl Instruction {
    /// Emit a single raw adapter record, without the file header.
    pub fn write_to(&self, mut out: impl Write) -> io::Result<()> {
        out.write_all(&self.ticks.to_le_bytes())?;
        out.write_all(&self.pc.to_le_bytes())?;
        out.write_all(&self.opcode.to_le_bytes())?;
        out.write_all(&self.sp.to_le_bytes())?;
        out.write_all(&[
            self.a, self.f, self.b, self.c, self.d, self.e, self.h, self.l,
        ])
    }

    /// Read one raw adapter record. An incomplete record is an error.
    pub fn read_from(mut input: impl Read) -> io::Result<Self> {
        let mut bytes = [0; RECORD_BYTES];
        input.read_exact(&mut bytes)?;
        let word = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let [a, f, b, c, d, e, h, l] = bytes[14..].try_into().unwrap();
        Ok(Self {
            ticks: u64::from_le_bytes(bytes[..8].try_into().unwrap()),
            pc: word(8),
            opcode: word(10),
            sp: word(12),
            a,
            f,
            b,
            c,
            d,
            e,
            h,
            l,
        })
    }

    fn validate(&self, previous: Option<u64>) -> io::Result<()> {
        if self.opcode == 0xcb || (self.opcode > 0xff && self.opcode >> 8 != 0xcb) {
            return Err(invalid("expected a base opcode or 0xcbxx"));
        }
        if !previous.map_or(self.ticks == 0, |last| self.ticks > last) {
            return Err(invalid(
                "T-cycles must start at zero and increase at every fetch",
            ));
        }
        Ok(())
    }
}

impl fmt::Display for Instruction {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "t={} PC={:04X} op={:02X} SP={:04X} AF={:02X}{:02X} BC={:02X}{:02X} DE={:02X}{:02X} HL={:02X}{:02X}",
            self.ticks,
            self.pc,
            self.opcode,
            self.sp,
            self.a,
            self.f,
            self.b,
            self.c,
            self.d,
            self.e,
            self.h,
            self.l
        )
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// A file declares its exact instruction budget, so a short or interrupted
/// capture cannot look like a successful match of a common prefix.
pub struct Writer<W> {
    out: W,
    remaining: u32,
    previous: Option<u64>,
}

impl<W: Write> Writer<W> {
    /// Use a buffered destination for long runs.
    pub fn new(mut out: W, model: Model, rom: &[u8], instructions: u32) -> io::Result<Self> {
        Header::new(model, rom, instructions).write_to(&mut out)?;
        Ok(Self {
            out,
            remaining: instructions,
            previous: None,
        })
    }

    pub fn push(&mut self, instruction: Instruction) -> io::Result<()> {
        if self.remaining == 0 {
            return Err(invalid("instruction budget exceeded"));
        }
        instruction.validate(self.previous)?;
        instruction.write_to(&mut self.out)?;
        self.previous = Some(instruction.ticks);
        self.remaining -= 1;
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        if self.remaining != 0 {
            return Err(invalid("incomplete instruction trace"));
        }
        self.out.flush()?;
        Ok(self.out)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub model: Model,
    pub instructions: u32,
    pub rom_hash: [u8; 32],
}

impl Header {
    pub fn new(model: Model, rom: &[u8], instructions: u32) -> Self {
        Self {
            model,
            instructions,
            rom_hash: *blake3::hash(rom).as_bytes(),
        }
    }

    pub fn file_size(&self) -> u64 {
        HEADER_BYTES + u64::from(self.instructions) * RECORD_BYTES as u64
    }

    pub fn write_to(&self, mut out: impl Write) -> io::Result<()> {
        if self.instructions == 0 {
            return Err(invalid("empty instruction budget"));
        }
        out.write_all(MAGIC)?;
        out.write_all(&[match self.model {
            Model::Dmg => 0,
            Model::Cgb => 1,
        }])?;
        out.write_all(&self.instructions.to_le_bytes())?;
        out.write_all(&self.rom_hash)
    }
}

pub struct Reader<R> {
    input: R,
    header: Header,
    remaining: u32,
    previous: Option<u64>,
}

impl<R: Read> Reader<R> {
    /// Check the complete file size before streaming any records.
    pub fn new(mut input: R, file_size: u64) -> io::Result<Self> {
        let mut magic = [0; 8];
        let mut model = [0];
        let mut count = [0; 4];
        let mut rom_hash = [0; 32];
        input.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(invalid("not an SM83 v1 instruction trace"));
        }
        input.read_exact(&mut model)?;
        let model = match model[0] {
            0 => Model::Dmg,
            1 => Model::Cgb,
            _ => return Err(invalid("unknown hardware model")),
        };
        input.read_exact(&mut count)?;
        let instructions = u32::from_le_bytes(count);
        input.read_exact(&mut rom_hash)?;
        let header = Header {
            model,
            instructions,
            rom_hash,
        };
        if instructions == 0 || file_size != header.file_size() {
            return Err(invalid(
                "trace length does not match its instruction budget",
            ));
        }
        Ok(Self {
            input,
            header,
            remaining: instructions,
            previous: None,
        })
    }

    pub fn header(&self) -> Header {
        self.header
    }

    pub fn read(&mut self) -> io::Result<Option<Instruction>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let instruction = Instruction::read_from(&mut self.input)?;
        instruction.validate(self.previous)?;
        self.previous = Some(instruction.ticks);
        self.remaining -= 1;
        Ok(Some(instruction))
    }
}
