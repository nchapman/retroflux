//! Game Boy instruction and CPU bus traces. All integers are little-endian on disk.
//! V1 uses neutral controls. V2 records the frontend step for recording-driven captures.

use std::fmt;
use std::io::{self, Read, Write};

pub mod bus;
pub mod investigation;
pub mod recording;

const BUS_MAGIC: &[u8; 8] = b"RFXSBUS\x01";
const INSTRUCTION_MAGIC: &[u8; 8] = b"RFXSM83\x01";
const HEADER_BYTES: u64 = 8 + 1 + 4 + 32;
const INSTRUCTION_BYTES: usize = 22;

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
        let mut bytes = [0; INSTRUCTION_BYTES];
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
pub struct Writer<W>(TraceWriter<W>);

impl<W: Write> Writer<W> {
    /// Use a buffered destination for long runs.
    pub fn new(out: W, model: Model, rom: &[u8], instructions: u32) -> io::Result<Self> {
        let header = TraceHeader::new(Format::Instructions, model, rom, instructions);
        TraceWriter::new(out, header).map(Self)
    }

    pub fn push(&mut self, instruction: Instruction) -> io::Result<()> {
        self.0.push(Record::Instruction(instruction))
    }

    pub fn finish(self) -> io::Result<W> {
        self.0.finish()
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

    fn trace_header(&self) -> TraceHeader {
        TraceHeader {
            format: Format::Instructions,
            model: self.model,
            count: self.instructions,
            recording: None,
            rom_hash: self.rom_hash,
        }
    }

    pub fn file_size(&self) -> u64 {
        self.trace_header().file_size()
    }

    pub fn write_to(&self, out: impl Write) -> io::Result<()> {
        self.trace_header().write_to(out)
    }
}

/// Instruction-only reader. Use [`TraceReader`] to accept either format.
pub struct Reader<R>(TraceReader<R>);

impl<R: Read> Reader<R> {
    pub fn new(input: R, file_size: u64) -> io::Result<Self> {
        let reader = TraceReader::new(input, file_size)?;
        if reader.header.format != Format::Instructions || reader.header.recording.is_some() {
            return Err(invalid("not an SM83 v1 instruction trace"));
        }
        Ok(Self(reader))
    }

    pub fn header(&self) -> Header {
        let header = self.0.header;
        Header {
            model: header.model,
            instructions: header.count,
            rom_hash: header.rom_hash,
        }
    }

    pub fn read(&mut self) -> io::Result<Option<Instruction>> {
        match self.0.read()? {
            Some(Record::Instruction(instruction)) => Ok(Some(instruction)),
            Some(Record::Bus(_)) => unreachable!("checked instruction header"),
            None => Ok(None),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Instructions,
    Bus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceHeader {
    pub format: Format,
    pub recording: Option<recording::Window>,
    pub model: Model,
    pub count: u32,
    pub rom_hash: [u8; 32],
}

impl TraceHeader {
    pub fn new(format: Format, model: Model, rom: &[u8], count: u32) -> Self {
        Self {
            format,
            model,
            count,
            recording: None,
            rom_hash: *blake3::hash(rom).as_bytes(),
        }
    }

    pub fn file_size(&self) -> u64 {
        let size = match self.format {
            Format::Instructions => INSTRUCTION_BYTES,
            Format::Bus => bus::RECORD_BYTES,
        };
        let base = HEADER_BYTES + u64::from(self.count) * size as u64;
        if self.recording.is_some() {
            base + 40 + 4 * u64::from(self.count)
        } else {
            base
        }
    }

    pub fn write_to(&self, mut out: impl Write) -> io::Result<()> {
        if self.count == 0 {
            return Err(invalid("empty trace budget"));
        }
        let mut magic = match self.format {
            Format::Instructions => *INSTRUCTION_MAGIC,
            Format::Bus => *BUS_MAGIC,
        };
        if let Some(window) = self.recording {
            window.validate()?;
            magic[7] = 2;
        }
        out.write_all(&magic)?;
        out.write_all(&[match self.model {
            Model::Dmg => 0,
            Model::Cgb => 1,
        }])?;
        out.write_all(&self.count.to_le_bytes())?;
        out.write_all(&self.rom_hash)?;
        if let Some(window) = self.recording {
            out.write_all(&window.checksum)?;
            out.write_all(&window.first.to_le_bytes())?;
            out.write_all(&window.frames.to_le_bytes())?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Record {
    Instruction(Instruction),
    Bus(bus::Event),
}

impl Record {
    pub fn ticks(&self) -> u64 {
        match self {
            Self::Instruction(i) => i.ticks,
            Self::Bus(e) => e.ticks,
        }
    }

    fn validate(&self, previous: Option<u64>, after_preroll: bool) -> io::Result<()> {
        match self {
            Self::Instruction(i)
                if i.opcode == 0xcb || (i.opcode > 0xff && i.opcode >> 8 != 0xcb) =>
            {
                return Err(invalid("expected a base opcode or 0xcbxx"));
            }
            Self::Bus(e) if !after_preroll && previous.is_none() && e.kind != bus::Kind::Fetch => {
                return Err(invalid("first bus event must be an opcode fetch"));
            }
            _ => {}
        }
        match previous {
            None if (self.ticks() == 0) == after_preroll => {
                return Err(invalid(
                    "initial T-cycles must be zero at power-on and positive after pre-roll",
                ));
            }
            Some(last) if self.ticks() <= last => {
                return Err(invalid("T-cycles must increase at every record"));
            }
            _ => {}
        }
        Ok(())
    }
}

impl fmt::Display for Record {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Instruction(i) => i.fmt(out),
            Self::Bus(e) => e.fmt(out),
        }
    }
}

#[derive(Default)]
struct Position {
    ticks: Option<u64>,
    frame: Option<u32>,
}

impl Position {
    fn advance(
        &mut self,
        header: &TraceHeader,
        frame: Option<u32>,
        record: Record,
    ) -> io::Result<()> {
        if !matches!(
            (header.format, record),
            (Format::Bus, Record::Bus(_)) | (Format::Instructions, Record::Instruction(_))
        ) {
            return Err(invalid("record does not match trace format"));
        }
        if let Some(window) = header.recording {
            let step = frame.ok_or_else(|| invalid("missing recording frame"))?;
            if self.frame.is_none() && window.first == 1 && step != 1 {
                return Err(invalid("power-on trace must start at recording frame 1"));
            }
            if step < self.frame.unwrap_or(window.first) || step > window.frames {
                return Err(invalid("frame out of order or outside the input recording"));
            }
        }
        record.validate(
            self.ticks,
            header.recording.is_some_and(|window| window.first > 1),
        )?;
        self.ticks = Some(record.ticks());
        self.frame = frame;
        Ok(())
    }
}

struct TraceWriter<W> {
    out: W,
    header: TraceHeader,
    remaining: u32,
    position: Position,
}

impl<W: Write> TraceWriter<W> {
    fn new(mut out: W, header: TraceHeader) -> io::Result<Self> {
        header.write_to(&mut out)?;
        Ok(Self {
            out,
            header,
            remaining: header.count,
            position: Position::default(),
        })
    }

    fn push(&mut self, record: Record) -> io::Result<()> {
        self.push_frame(None, record)
    }

    fn push_frame(&mut self, frame: Option<u32>, record: Record) -> io::Result<()> {
        if self.remaining == 0 {
            return Err(invalid("trace budget exceeded"));
        }
        self.position.advance(&self.header, frame, record)?;
        if let Some(step) = frame {
            self.out.write_all(&step.to_le_bytes())?;
        }
        match record {
            Record::Instruction(i) => i.write_to(&mut self.out)?,
            Record::Bus(e) => e.write_to(&mut self.out)?,
        }
        self.remaining -= 1;
        Ok(())
    }

    fn finish(mut self) -> io::Result<W> {
        if self.remaining != 0 {
            return Err(invalid("incomplete trace"));
        }
        self.out.flush()?;
        Ok(self.out)
    }
}

pub struct TraceReader<R> {
    input: R,
    header: TraceHeader,
    remaining: u32,
    position: Position,
}

impl<R: Read> TraceReader<R> {
    /// Detect the format and check the complete file size before streaming records.
    pub fn new(mut input: R, file_size: u64) -> io::Result<Self> {
        let mut magic = [0; 8];
        let mut model = [0];
        let mut count = [0; 4];
        let mut rom_hash = [0; 32];
        input.read_exact(&mut magic)?;
        let replay = magic[7] == 2;
        if replay {
            magic[7] = 1;
        }
        let format = match &magic {
            INSTRUCTION_MAGIC => Format::Instructions,
            BUS_MAGIC => Format::Bus,
            _ => return Err(invalid("not an SM83 instruction or bus trace")),
        };
        input.read_exact(&mut model)?;
        let model = match model[0] {
            0 => Model::Dmg,
            1 => Model::Cgb,
            _ => return Err(invalid("unknown hardware model")),
        };
        input.read_exact(&mut count)?;
        let count = u32::from_le_bytes(count);
        input.read_exact(&mut rom_hash)?;
        let recording = if replay {
            let mut checksum = [0; 32];
            let mut first = [0; 4];
            let mut frames = [0; 4];
            input.read_exact(&mut checksum)?;
            input.read_exact(&mut first)?;
            input.read_exact(&mut frames)?;
            let window = recording::Window {
                checksum,
                first: u32::from_le_bytes(first),
                frames: u32::from_le_bytes(frames),
            };
            window.validate()?;
            Some(window)
        } else {
            None
        };
        let header = TraceHeader {
            recording,
            format,
            model,
            count,
            rom_hash,
        };
        if count == 0 || file_size != header.file_size() {
            return Err(invalid("trace length does not match its record budget"));
        }
        Ok(Self {
            input,
            header,
            remaining: count,
            position: Position::default(),
        })
    }

    pub fn header(&self) -> TraceHeader {
        self.header
    }

    /// The last successfully read record's one-based recording frame, if applicable.
    pub fn frame(&self) -> Option<u32> {
        self.position.frame
    }

    pub fn read(&mut self) -> io::Result<Option<Record>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let frame = if self.header.recording.is_some() {
            let mut bytes = [0; 4];
            self.input.read_exact(&mut bytes)?;
            Some(u32::from_le_bytes(bytes))
        } else {
            None
        };
        let record = match self.header.format {
            Format::Instructions => Record::Instruction(Instruction::read_from(&mut self.input)?),
            Format::Bus => Record::Bus(bus::Event::read_from(&mut self.input)?),
        };
        self.position.advance(&self.header, frame, record)?;
        self.remaining -= 1;
        Ok(Some(record))
    }
}
