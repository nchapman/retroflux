//! Decode adapter output at the trace boundary. The project runner only
//! supplies replay identity and budgets; it does not know any CPU formats.
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use retroflux_core::Location;
use retroflux_trace::investigate::{self, Event, Kind, Target};
use retroflux_trace::sm83::{TraceReader, investigation};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppResult;

pub(crate) struct Window<'a> {
    pub content: Option<&'a Path>,
    pub content_id: &'a str,
    pub divergent: u64,
    pub checksum: &'a str,
    pub frames: u64,
    pub first: u64,
    pub count: u32,
}

pub(crate) fn memory_region(name: &str) -> Option<&'static str> {
    ["system", "vram", "save", "rtc"]
        .into_iter()
        .find(|r| *r == name)
}

pub(crate) enum Stream {
    Bus(Bus),
    Timeline(retroflux_trace::timeline::Reader<BufReader<File>>),
}

pub(crate) struct Bus {
    name: String,
    clock: String,
    events: Box<dyn Iterator<Item = io::Result<Event>>>,
}

// A raw divergence can predate a relevant write by thousands of events.
// Keep the two observations independent, even if the raw comparison matches.
#[derive(Default)]
struct Progress {
    last_frame: u32,
    writes: u64,
    last_write: Option<investigate::Observation>,
    last_fetch: Option<investigate::Observation>,
    fetch_before_write: Option<investigate::Observation>,
}

impl Progress {
    fn track(
        &mut self,
        side: &'static str,
        events: impl Iterator<Item = io::Result<Event>>,
        target: Option<Target>,
        through: u64,
    ) -> impl Iterator<Item = io::Result<Event>> {
        events.enumerate().map(move |(i, event)| {
            let event = event
                .map_err(|e| io::Error::new(e.kind(), format!("{side} event #{}: {e}", i + 1)))?;
            self.observe(i as u64 + 1, event, target, through);
            Ok(event)
        })
    }

    fn observe(&mut self, index: u64, event: Event, target: Option<Target>, through: u64) {
        self.last_frame = event.frame.unwrap_or_default();
        if u64::from(self.last_frame) > through {
            return;
        }
        let item = investigate::Observation { index, event };
        if event.kind == Kind::Fetch {
            self.last_fetch = Some(item);
        }
        if event.kind == Kind::Write && target.is_some_and(|t| t.matches(event)) {
            self.writes += 1;
            self.last_write = Some(item);
            self.fetch_before_write = self.last_fetch;
        }
    }
    fn report(&self, through: u64) -> Value {
        use super::investigate::observation;
        json!({"last_captured_frame":self.last_frame,"through_frame":through,
            "writes":self.writes, "last_write":self.last_write.as_ref().map(observation),
            "fetch_before_write":self.fetch_before_write.as_ref().map(observation)})
    }
}

pub(crate) fn compare(
    a: Stream,
    b: Stream,
    target: Option<Target>,
    history: usize,
    window: &Window<'_>,
) -> AppResult<Value> {
    let (a, b) = match (a, b) {
        (Stream::Timeline(left), Stream::Timeline(right)) => {
            return crate::timeline::for_case(left, right, window, target, history);
        }
        (Stream::Bus(a), Stream::Bus(b)) => (a, b),
        _ => return Err("different capture formats".into()),
    };
    let through = window.divergent;
    if a.name != b.name || a.clock != b.clock {
        return Err("incompatible capture streams or clock units".into());
    }
    let mut left = Progress::default();
    let mut right = Progress::default();
    let result = investigate::compare(
        left.track("reference", a.events, target, through),
        right.track("candidate", b.events, target, through),
        target,
        history,
    )?;
    let mut report = super::investigate::summary(&result);
    report["stream"] = json!(a.name);
    report["clock"] = json!(a.clock);
    report["reference"]["window"] = left.report(through);
    report["candidate"]["window"] = right.report(through);
    report["next"] = json!(
        if u64::from(left.last_frame.min(right.last_frame)) < through {
            "increase_events_or_reduce_lookback"
        } else if target.is_some() && (left.writes == 0 || right.writes == 0) {
            "check_mapping_and_extend_window"
        } else if result.first_difference == Some(1) {
            "increase_lookback"
        } else {
            "inspect_captures"
        }
    );
    Ok(report)
}

pub(crate) fn decode(file: File, window: &Window<'_>, request_id: &str) -> AppResult<Stream> {
    let mut reader = BufReader::new(file);
    if reader.fill_buf()?.starts_with(b"RFXSBUS") {
        return sm83(reader, window).map(Stream::Bus);
    }
    let header = reader
        .fill_buf()?
        .split(|&b| b == b'\n')
        .next()
        .unwrap_or_default();
    if serde_json::from_slice::<Value>(header)?["schema"] == retroflux_trace::timeline::SCHEMA {
        let timeline = retroflux_trace::timeline::Reader::new(reader)?;
        if timeline.header().request_id != request_id || timeline.header().count != window.count {
            return Err("timeline request ID or budget mismatch".into());
        }
        return Ok(Stream::Timeline(timeline));
    }
    portable(reader, window, request_id).map(Stream::Bus)
}

fn cartridge(content: &Path) -> AppResult<Vec<u8>> {
    const MAX: u64 = 8 * 1024 * 1024;
    let rom = if content
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(retroflux_libretro::is_archive_extension)
    {
        retroflux_libretro::read_archive_member_checked(content, &[], |_, size| {
            if size > MAX {
                return Err(std::io::Error::other("SM83 cartridge exceeds 8 MiB"));
            }
            Ok(())
        })?
        .1
    } else {
        let mut rom = Vec::new();
        File::open(content)?.take(MAX + 1).read_to_end(&mut rom)?;
        rom
    };
    if rom.len() as u64 > MAX {
        return Err("SM83 cartridge exceeds 8 MiB".into());
    }
    Ok(rom)
}

// Existing binary traces carry their own recording and cartridge identities.
fn sm83(reader: BufReader<File>, window: &Window<'_>) -> AppResult<Bus> {
    let size = reader.get_ref().metadata()?.len();
    let trace = TraceReader::new(reader, size)?;
    let header = trace.header();
    let input = header
        .recording
        .ok_or("expected recording-driven bus trace")?;
    let content = window.content.ok_or("missing cartridge for SM83 capture")?;
    let rom = cartridge(content)?;
    if header.rom_hash != *blake3::hash(&rom).as_bytes()
        || blake3::Hash::from(retroflux_recording::content_id(Some(rom.as_slice()))?).to_string()
            != window.content_id
        || blake3::Hash::from_bytes(input.checksum).to_string() != window.checksum
        || u64::from(input.frames) != window.frames
        || u64::from(input.first) != window.first
        || header.count != window.count
    {
        return Err("bus trace does not match requested content, recording or window".into());
    }
    Ok(Bus {
        name: format!("sm83.cpu_bus.{:?}", header.model).to_lowercase(),
        clock: "cpu_t_cycles".into(),
        events: Box::new(investigation::events(trace)?),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    schema: String,
    stream: String,
    clock: String,
    request_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Access<'a> {
    ticks: u64,
    frame: u32,
    address: u64,
    value: u8,
    kind: &'a str,
    region: Option<&'a str>,
    offset: Option<u64>,
}

impl Access<'_> {
    fn event(self) -> io::Result<Event> {
        let kind = match self.kind {
            "fetch" => Kind::Fetch,
            "read" => Kind::Read,
            "write" => Kind::Write,
            _ => return Err(io::Error::other("invalid bus operation")),
        };
        let location = match (self.region, self.offset) {
            (None, None) => None,
            (Some(region), Some(offset)) => Some(Location {
                region: memory_region(region)
                    .ok_or_else(|| io::Error::other("unknown memory channel"))?,
                offset,
            }),
            _ => return Err(io::Error::other("region and offset must appear together")),
        };
        Ok(Event {
            kind,
            location,
            frame: Some(self.frame),
            ticks: self.ticks,
            address: self.address,
            value: self.value,
        })
    }
}

fn line(reader: &mut impl BufRead, buf: &mut Vec<u8>) -> io::Result<()> {
    buf.clear();
    let n = reader.take(513).read_until(b'\n', buf)?;
    if n == 0 || n > 512 || buf.last() != Some(&b'\n') {
        return Err(io::Error::other(
            "missing, oversized or unterminated JSON line",
        ));
    }
    Ok(())
}

fn portable(mut reader: BufReader<File>, window: &Window<'_>, id: &str) -> AppResult<Bus> {
    let mut buf = Vec::new();
    line(&mut reader, &mut buf)?;
    let header: Header = serde_json::from_slice(&buf)?;
    if header.schema != "retroflux.bus.v1"
        || header.request_id != id
        || header.stream.is_empty()
        || header.clock.is_empty()
    {
        return Err("invalid bus header or wrong capture request".into());
    }
    let mut previous = window.first;
    let end = window.frames;
    let count = window.count;
    let events = (1..=count).map(move |index| {
        line(&mut reader, &mut buf)?;
        let access: Access = serde_json::from_slice(&buf)?;
        let frame = u64::from(access.frame);
        if frame < previous || frame > end {
            return Err(io::Error::other(
                "frame out of order or outside recording window",
            ));
        }
        previous = frame;
        if index == count && !reader.fill_buf()?.is_empty() {
            return Err(io::Error::other("trailing data after event budget"));
        }
        access.event()
    });
    Ok(Bus {
        name: header.stream,
        clock: header.clock,
        events: Box::new(events),
    })
}

#[test]
fn cartridge_never_hashes_an_invalid_archive_as_raw_content() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["game.gb", "game.ZIP", "game.7Z", "game.gb.zst"] {
        let path = dir.path().join(name);
        std::fs::write(&path, b"raw cartridge").unwrap();
        if name == "game.gb" {
            assert_eq!(cartridge(&path).unwrap(), b"raw cartridge");
        } else {
            assert!(cartridge(&path).is_err(), "{name}");
        }
    }
}
