//! Ordered, opt-in observations on one shared clock. A physical mapping is
//! copied at the access, never inferred from subsequent machine state.
use std::collections::BTreeMap;
use std::io::{self, BufRead, Read, Write};

use retroflux_core::Location;
use serde::{Deserialize, Serialize};

pub const SCHEMA: &str = "retroflux.timeline.v1";
pub const MAX_RECORDS: u32 = 1_000_000;
const LINE_BYTES: u64 = 2048;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub schema: String,
    /// Observation contract, including clock origin and event semantics.
    pub stream: String,
    pub clock: String,
    /// Shared identity of the content, machine configuration and mapping layout.
    pub domain: String,
    pub request_id: String,
    pub count: u32,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Physical {
    pub region: String,
    pub offset: u64,
}

impl From<Location> for Physical {
    fn from(value: Location) -> Self {
        Self {
            region: value.region.to_owned(),
            offset: value.offset,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Fetch,
    Read,
    Write,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    /// The (component, activity) pair is the explicit correlation key.
    Execution {
        component: String,
        activity: u64,
        action: crate::execution::Action,
    },
    /// The component clock changed; record timestamps remain in the common
    /// timeline clock and are never retrospectively rescaled.
    Rate {
        component: String,
        hz_numerator: u64,
        hz_denominator: u64,
    },
    Bus {
        space: String,
        kind: Kind,
        address: u64,
        value: u8,
        location: Option<Physical>,
    },
    Hardware {
        component: String,
        event: String,
        #[serde(default)]
        fields: BTreeMap<String, i64>,
    },
    Point {
        component: String,
        point: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub frame: u32,
    pub ticks: u64,
    pub event: Event,
}

/// Synchronous observation boundary. Implementations may write to a file,
/// collect coverage or stop retaining history without changing the machine.
pub trait Sink {
    fn observe(&mut self, record: &Record) -> io::Result<()>;
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub(crate) fn label(s: &str) -> bool {
    (1..=128).contains(&s.len()) && !s.trim().is_empty() && !s.chars().any(char::is_control)
}

struct Order {
    remaining: u32,
    frame: u32,
    ticks: u64,
}
impl Order {
    fn new(header: &Header) -> io::Result<Self> {
        if header.schema != SCHEMA
            || !(1..=MAX_RECORDS).contains(&header.count)
            || ![
                &header.domain,
                &header.stream,
                &header.clock,
                &header.request_id,
            ]
            .into_iter()
            .all(|s| label(s))
        {
            return Err(invalid("invalid timeline header or budget"));
        }
        Ok(Self {
            remaining: header.count,
            frame: 1,
            ticks: 0,
        })
    }
    fn accept(&mut self, item: &Record) -> io::Result<()> {
        if self.remaining == 0 || item.frame < self.frame || item.ticks < self.ticks {
            return Err(invalid(
                "timeline frame, ticks or count outside ordered range",
            ));
        }
        let valid = match &item.event {
            Event::Execution {
                component, action, ..
            } => label(component) && action.valid(),
            Event::Rate {
                component,
                hz_numerator,
                hz_denominator,
            } => label(component) && *hz_numerator > 0 && *hz_denominator > 0,
            Event::Bus {
                space, location, ..
            } => label(space) && location.as_ref().is_none_or(|p| label(&p.region)),
            Event::Hardware {
                component,
                event,
                fields,
            } => {
                label(component)
                    && label(event)
                    && fields.len() <= 16
                    && fields.keys().all(|s| label(s))
            }
            Event::Point { component, point } => label(component) && label(point),
        };
        if !valid {
            return Err(invalid("invalid timeline event labels or field count"));
        }
        self.remaining -= 1;
        self.frame = item.frame;
        self.ticks = item.ticks;
        Ok(())
    }
}

/// Streaming encoder. Only publish the output after `finish` succeeds.
pub struct Writer<W> {
    output: W,
    order: Order,
    failed: bool,
}
fn write_line(out: &mut impl Write, item: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(item)?;
    if bytes.len() as u64 >= LINE_BYTES {
        return Err(invalid("oversized timeline line"));
    }
    out.write_all(&bytes)?;
    out.write_all(b"\n")
}
impl<W: Write> Writer<W> {
    pub fn new(mut output: W, header: &Header) -> io::Result<Self> {
        let order = Order::new(header)?;
        write_line(&mut output, header)?;
        Ok(Self {
            output,
            order,
            failed: false,
        })
    }
    pub fn finish(mut self) -> io::Result<W> {
        if self.failed || self.order.remaining != 0 {
            return Err(invalid("incomplete timeline"));
        }
        self.output.flush()?;
        Ok(self.output)
    }
}
impl<W: Write> Sink for Writer<W> {
    fn observe(&mut self, record: &Record) -> io::Result<()> {
        if self.failed {
            return Err(invalid("timeline writer failed"));
        }
        self.failed = true;
        self.order.accept(record)?;
        write_line(&mut self.output, record)?;
        self.failed = false;
        Ok(())
    }
}

/// Consume to completion, even after finding an interesting event. The final
/// record is withheld until the reader has verified exact EOF.
pub struct Reader<R> {
    input: R,
    header: Header,
    order: Order,
    buf: Vec<u8>,
}
fn line<T: serde::de::DeserializeOwned>(
    input: &mut impl BufRead,
    buf: &mut Vec<u8>,
) -> io::Result<T> {
    buf.clear();
    input.take(LINE_BYTES).read_until(b'\n', buf)?;
    if buf.last() != Some(&b'\n') {
        return Err(invalid("missing, oversized or unterminated timeline line"));
    }
    Ok(serde_json::from_slice(buf)?)
}
impl<R: BufRead> Reader<R> {
    pub fn new(mut input: R) -> io::Result<Self> {
        let mut buf = Vec::new();
        let header = line(&mut input, &mut buf)?;
        let order = Order::new(&header)?;
        Ok(Self {
            input,
            header,
            order,
            buf,
        })
    }
    pub fn header(&self) -> &Header {
        &self.header
    }
    fn read(&mut self) -> io::Result<Record> {
        let item = line(&mut self.input, &mut self.buf)?;
        self.order.accept(&item)?;
        if self.order.remaining == 0 && !self.input.fill_buf()?.is_empty() {
            return Err(invalid("trailing timeline data"));
        }
        Ok(item)
    }
}
impl<R: BufRead> Iterator for Reader<R> {
    type Item = io::Result<Record>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.order.remaining == 0 {
            return None;
        }
        let result = self.read();
        if result.is_err() {
            self.order.remaining = 0;
        }
        Some(result)
    }
}
