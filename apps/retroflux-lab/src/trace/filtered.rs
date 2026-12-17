use std::collections::VecDeque;
use std::fmt;
use std::io::Read;

use clap::{Arg, ArgMatches};
use retroflux_trace::sm83::{
    Format, Record, TraceReader,
    bus::{Event, Kind},
};

use super::AppResult;

pub(super) fn address_arg() -> Arg {
    Arg::new("address")
        .long("address")
        .value_parser(parse_address)
        .help("Select bus events at a 16-bit CPU address in decimal or 0x-prefixed hexadecimal")
}

pub(super) fn kind_arg() -> Arg {
    Arg::new("kind")
        .long("kind")
        .value_parser(["fetch", "read", "write"])
        .help("Select only this bus access kind (default: all)")
}

fn parse_address(value: &str) -> Result<u16, &'static str> {
    let parsed = match value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        Some(hex) => u16::from_str_radix(hex, 16),
        None => value.parse(),
    };
    parsed.map_err(|_| "expected a 16-bit CPU address in decimal or 0x-prefixed hexadecimal")
}

#[derive(Clone, Copy)]
pub(super) struct Filter {
    address: Option<u16>,
    kind: Option<Kind>,
}

impl Filter {
    pub(super) fn from_args(args: &ArgMatches) -> Self {
        let kind = args
            .get_one::<String>("kind")
            .map(|name| match name.as_str() {
                "fetch" => Kind::Fetch,
                "read" => Kind::Read,
                "write" => Kind::Write,
                _ => unreachable!("validated by clap"),
            });
        Self {
            address: args.get_one::<u16>("address").copied(),
            kind,
        }
    }

    pub(super) fn active(self) -> bool {
        self.address.is_some() || self.kind.is_some()
    }

    fn matches(self, event: Event) -> bool {
        self.address.is_none_or(|a| a == event.address) && self.kind.is_none_or(|k| k == event.kind)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Observation {
    index: u32,
    pub(super) frame: Option<u32>,
    event: Event,
}

impl fmt::Display for Observation {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "#{} ", self.index)?;
        if let Some(step) = self.frame {
            write!(out, "frame={step} ")?;
        }
        self.event.fmt(out)
    }
}

pub(super) fn selected(
    mut reader: TraceReader<impl Read>,
    side: &'static str,
    filter: Filter,
) -> impl Iterator<Item = AppResult<Observation>> {
    (1..=reader.header().count).filter_map(move |index| {
        let event = match reader.read() {
            Ok(Some(Record::Bus(event))) => event,
            Ok(_) => unreachable!("checked bus format and record budget"),
            Err(e) => return Some(Err(format!("{side} #{index}: {e}").into())),
        };
        filter.matches(event).then_some(Ok(Observation {
            index,
            frame: reader.frame(),
            event,
        }))
    })
}

pub(super) fn compare(
    reference: TraceReader<impl Read>,
    candidate: TraceReader<impl Read>,
    filter: Filter,
    history: usize,
    timing: bool,
) -> AppResult<bool> {
    let header = reference.header();
    if header.format != Format::Bus {
        return Err("--kind and --address require bus traces".into());
    }
    println!(
        "Filtered bus comparison ({:?}; raw event budgets: reference {}, candidate {})",
        header.model,
        header.count,
        candidate.header().count
    );
    if let Some(kind) = filter.kind {
        println!("  kind: {kind:?}");
    }
    if let Some(address) = filter.address {
        println!("  address: 0x{address:04X}");
    }
    let mut reference = selected(reference, "reference", filter);
    let mut candidate = selected(candidate, "candidate", filter);
    let mut previous = VecDeque::with_capacity(history);
    let mut matched = 0u32;
    let (left, right) = loop {
        let left = reference.next().transpose()?;
        let right = candidate.next().transpose()?;
        let (Some(a), Some(b)) = (left, right) else {
            if left.is_some() || right.is_some() {
                break (left, right);
            }
            if matched == 0 {
                return Err("filtered comparison: no selected bus events in either trace".into());
            }
            let plural = if matched == 1 { "" } else { "s" };
            println!("Matched {matched} filtered bus event{plural}");
            return Ok(true);
        };
        let mut comparable = b.event;
        if !timing {
            comparable.ticks = a.event.ticks;
        }
        if a.frame != b.frame || a.event != comparable {
            break (left, right);
        }
        matched += 1;
        if history != 0 {
            if previous.len() == history {
                previous.pop_front();
            }
            previous.push_back(a);
        }
    };

    // A malformed tail must not masquerade as a difference in selected lengths.
    for result in reference.chain(candidate) {
        result?;
    }
    println!("First difference at filtered bus event #{}", matched + 1);
    for observation in previous {
        println!("  {observation}");
    }
    for (side, observation) in [("reference", left), ("candidate", right)] {
        match observation {
            Some(event) => println!("{side}: {event}"),
            None => println!("{side}: no more selected events"),
        }
    }
    if let (Some(a), Some(b)) = (left, right) {
        super::differences(Record::Bus(a.event), Record::Bus(b.event), timing);
    }
    Ok(false)
}
