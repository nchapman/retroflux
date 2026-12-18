//! Normalize SM83 CPU-bus traces for offline investigation. No core is loaded.

use std::io::{self, Read};

use retroflux_core::Location;

use super::{Format, Model, Record, TraceReader, bus, invalid};
use crate::investigate::{Event, Kind};

/// Resolve only WRAM mappings guaranteed by the trace's hardware model.
/// The legacy bus format records attempted writes, not whether the memory
/// controller accepted them. In particular, we cannot reconstruct SVBK from
/// writes to FF70, nor assume its initial value after a late capture.
pub fn system_location(model: Model, address: u16) -> Option<Location> {
    let offset = match address {
        0xc000..=0xdfff => address - 0xc000,
        0xe000..=0xfdff => address - 0xe000,
        _ => return None,
    };
    if model == Model::Cgb && offset >= 0x1000 {
        return None;
    }
    Some(Location {
        region: "system",
        offset: u64::from(offset),
    })
}

/// Retain the original bus order, CPU T-cycles and optional input step.
pub fn events<R: Read>(
    mut trace: TraceReader<R>,
) -> io::Result<impl Iterator<Item = io::Result<Event>>> {
    let header = trace.header();
    if header.format != Format::Bus {
        return Err(invalid("investigate requires bus traces"));
    }
    Ok((0..header.count).map(move |_| {
        let Some(Record::Bus(event)) = trace.read()? else {
            return Err(invalid("missing bus event"));
        };
        Ok(Event {
            ticks: event.ticks,
            frame: trace.frame(),
            address: u64::from(event.address),
            kind: match event.kind {
                bus::Kind::Fetch => Kind::Fetch,
                bus::Kind::Read => Kind::Read,
                bus::Kind::Write => Kind::Write,
            },
            value: event.data,
            location: system_location(header.model, event.address),
        })
    }))
}
