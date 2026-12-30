//! Opt-in, fixed-width little-endian snapshots. No implicit header or padding.
//! Use [`encode`] and [`decode`] at the buffer boundary. Implement [`State`]
//! for owned snapshot values. Use [`state_fields!`] and [`state_record!`] to
//! read into a preallocated candidate instead.

mod fields;
mod layout;

use std::fmt;

/// A port-defined record. Both methods must consume exactly `SIZE` bytes.
/// Compose sizes with constant arithmetic so overflow is a compile error.
pub trait State: Sized {
    const SIZE: usize;

    fn encode(&self, writer: &mut Writer<'_>) -> Result<()>;
    fn decode(reader: &mut Reader<'_>) -> Result<Self>;
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Overflow,
    Invariant(&'static str),
    Short { needed: usize, remaining: usize },
    Trailing(usize),
    Invalid { field: &'static str, value: u8 },
    Version { expected: u16, found: u16 },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Error {
    pub offset: usize,
    pub kind: Kind,
    sections: Vec<&'static str>,
}

impl Error {
    pub fn new(offset: usize, kind: Kind) -> Self {
        Self {
            offset,
            kind,
            sections: Vec::new(),
        }
    }

    fn in_section(mut self, name: &'static str) -> Self {
        self.sections.push(name);
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for name in self.sections.iter().rev() {
            write!(f, "{name}: ")?;
        }
        write!(f, "byte {}: ", self.offset)?;
        match self.kind {
            Kind::Overflow => write!(f, "state size overflow"),
            Kind::Invariant(reason) => f.write_str(reason),
            Kind::Short { needed, remaining } => write!(f, "need {needed} bytes, {remaining} left"),
            Kind::Trailing(n) => write!(f, "{n} unused bytes"),
            Kind::Invalid { field, value } => write!(f, "invalid {field}: {value}"),
            Kind::Version { expected, found } => {
                write!(f, "expected version {expected}, found {found}")
            }
        }
    }
}

impl std::error::Error for Error {}

/// Reject wrong buffer lengths before writing. Discard output on codec errors.
pub fn encode<T: State>(value: &T, bytes: &mut [u8]) -> Result<()> {
    let mut writer = Writer::new(bytes);
    writer.exact(T::SIZE)?;
    writer.write(value)
}

/// Decode a complete candidate. Check port-specific invariants before installing it.
pub fn decode<T: State>(bytes: &[u8]) -> Result<T> {
    let mut reader = Reader::new(bytes);
    reader.exact(T::SIZE)?;
    reader.read()
}

pub type Reader<'a> = Cursor<&'a [u8]>;
pub type Writer<'a> = Cursor<&'a mut [u8]>;

/// A bounded view. Positions are absolute, even inside nested sections.
pub struct Cursor<B> {
    bytes: B,
    base: usize,
    pos: usize,
}

impl<B: AsRef<[u8]>> Cursor<B> {
    pub fn new(bytes: B) -> Self {
        Self {
            bytes,
            base: 0,
            pos: 0,
        }
    }

    pub fn position(&self) -> usize {
        self.base + self.pos
    }

    fn end(&self, size: usize) -> Result<usize> {
        let end = self
            .pos
            .checked_add(size)
            .ok_or_else(|| Error::new(self.position(), Kind::Overflow))?;
        let remaining = self.bytes.as_ref().len() - self.pos;
        if size > remaining {
            return Err(Error::new(
                self.position(),
                Kind::Short {
                    needed: size,
                    remaining,
                },
            ));
        }
        Ok(end)
    }

    fn exact(&self, size: usize) -> Result<()> {
        let end = self.end(size)?;
        let extra = self.bytes.as_ref().len() - end;
        if extra != 0 {
            return Err(Error::new(self.base + end, Kind::Trailing(extra)));
        }
        Ok(())
    }

    /// Reject unused bytes after manual field-by-field processing.
    pub fn finish(self) -> Result<()> {
        self.exact(0)
    }
}

impl<'a> Reader<'a> {
    pub fn bytes(&mut self, size: usize) -> Result<&'a [u8]> {
        let end = self.end(size)?;
        let bytes = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    /// Fill existing candidate storage, consuming exactly its loaded length.
    /// No length prefix is read. On a short input the destination is untouched.
    pub fn bytes_into(&mut self, destination: &mut [u8]) -> Result<()> {
        destination.copy_from_slice(self.bytes(destination.len())?);
        Ok(())
    }

    fn scoped<T>(
        &mut self,
        size: usize,
        read: impl FnOnce(&mut Reader<'a>) -> Result<T>,
    ) -> Result<T> {
        let base = self.position();
        let mut child = Cursor {
            base,
            ..Reader::new(self.bytes(size)?)
        };
        let value = read(&mut child)?;
        child.finish()?;
        Ok(value)
    }

    pub fn read<T: State>(&mut self) -> Result<T> {
        self.scoped(T::SIZE, T::decode)
    }

    /// Bound and label a record without adding any bytes to the format.
    pub fn section<T>(
        &mut self,
        name: &'static str,
        size: usize,
        read: impl FnOnce(&mut Reader<'a>) -> Result<T>,
    ) -> Result<T> {
        self.scoped(size, read).map_err(|e| e.in_section(name))
    }

    /// Read a byte discriminant through the port's `TryFrom<u8>` implementation.
    pub fn tag<T: TryFrom<u8>>(&mut self, field: &'static str) -> Result<T> {
        let offset = self.position();
        let value = self.read()?;
        T::try_from(value).map_err(|_| Error::new(offset, Kind::Invalid { field, value }))
    }

    pub fn version(&mut self, expected: u16) -> Result<()> {
        let offset = self.position();
        let found = self.read()?;
        if found != expected {
            return Err(Error::new(offset, Kind::Version { expected, found }));
        }
        Ok(())
    }
}

impl Writer<'_> {
    fn take(&mut self, size: usize) -> Result<&mut [u8]> {
        let end = self.end(size)?;
        let start = self.pos;
        self.pos = end;
        Ok(&mut self.bytes[start..end])
    }

    pub fn bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.take(bytes.len())?.copy_from_slice(bytes);
        Ok(())
    }

    /// Write exactly `size` zero bytes without a length prefix. If they don't
    /// fit, leave the buffer and cursor unchanged.
    pub fn zeros(&mut self, size: usize) -> Result<()> {
        self.take(size)?.fill(0);
        Ok(())
    }

    fn scoped(
        &mut self,
        size: usize,
        write: impl FnOnce(&mut Writer<'_>) -> Result<()>,
    ) -> Result<()> {
        let base = self.position();
        let mut child = Cursor {
            base,
            ..Writer::new(self.take(size)?)
        };
        write(&mut child)?;
        child.finish()
    }

    pub fn write<T: State>(&mut self, value: &T) -> Result<()> {
        self.scoped(T::SIZE, |w| value.encode(w))
    }

    /// Bound and label a record without adding any bytes to the format.
    pub fn section(
        &mut self,
        name: &'static str,
        size: usize,
        write: impl FnOnce(&mut Writer<'_>) -> Result<()>,
    ) -> Result<()> {
        self.scoped(size, write).map_err(|e| e.in_section(name))
    }

    pub fn version(&mut self, version: u16) -> Result<()> {
        self.write(&version)
    }
}

macro_rules! primitives {
    ($($ty:ty),*) => {$(
        impl State for $ty {
            const SIZE: usize = size_of::<Self>();

            fn encode(&self, writer: &mut Writer<'_>) -> Result<()> {
                writer.bytes(&self.to_le_bytes())
            }

            fn decode(reader: &mut Reader<'_>) -> Result<Self> {
                let mut bytes = [0; Self::SIZE];
                bytes.copy_from_slice(reader.bytes(Self::SIZE)?);
                Ok(Self::from_le_bytes(bytes))
            }
        }
    )*};
}

primitives!(u8, i8, u16, i16, u32, i32, u64, i64, u128, i128, f32, f64);

impl State for bool {
    const SIZE: usize = 1;

    fn encode(&self, writer: &mut Writer<'_>) -> Result<()> {
        writer.write(&u8::from(*self))
    }

    fn decode(reader: &mut Reader<'_>) -> Result<Self> {
        let offset = reader.position();
        match reader.read::<u8>()? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(Error::new(
                offset,
                Kind::Invalid {
                    field: "bool",
                    value,
                },
            )),
        }
    }
}

impl<T: State + Default, const N: usize> State for [T; N] {
    const SIZE: usize = N * T::SIZE;

    fn encode(&self, writer: &mut Writer<'_>) -> Result<()> {
        for item in self {
            writer.write(item)?;
        }
        Ok(())
    }

    fn decode(reader: &mut Reader<'_>) -> Result<Self> {
        let mut items = std::array::from_fn(|_| T::default());
        for item in &mut items {
            *item = reader.read()?;
        }
        Ok(items)
    }
}
