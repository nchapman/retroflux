//! Logical bus observations only. Execution metadata can describe the same access.
use std::collections::BTreeMap;

use clap::ArgMatches;
use retroflux_trace::timeline::Kind;
use serde_json::{Value, json};

use super::AppResult;

const MAX_ADDRESSES: u64 = 4096;
const MAX_ROWS: usize = 8192;

fn address(text: &str) -> Result<u64, &'static str> {
    let (digits, radix) = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => (hex, 16),
        None => (text, 10),
    };
    if digits.starts_with('+') {
        return Err("unexpected sign in I/O address");
    }
    u64::from_str_radix(digits, radix).map_err(|_| "expected a decimal or 0x address")
}

pub(super) fn range(text: &str) -> Result<(u64, u64), &'static str> {
    let (start, end) = text.split_once('-').unwrap_or((text, text));
    let (start, end) = (address(start)?, address(end)?);
    if start > end {
        return Err("I/O range ends before it starts");
    }
    Ok((start, end))
}

#[derive(Default)]
struct Access {
    count: u64,
    seen_zero: u8,
    seen_one: u8,
}

impl Access {
    fn report(&self) -> Value {
        json!({"count":self.count, "seen_zero":self.seen_zero, "seen_one":self.seen_one})
    }
}

#[derive(Default)]
struct Register {
    reads: Access,
    writes: Access,
}

type Rows = BTreeMap<u64, Register>;

fn report(rows: &Rows) -> Value {
    let rows = rows.iter().map(|(address, register)| {
        json!({
            "address": address,
            "reads": register.reads.report(),
            "writes": register.writes.report(),
        })
    });
    Value::Array(rows.collect())
}

pub(super) struct Registers {
    space: String,
    ranges: Vec<(u64, u64)>,
    file: Rows,
    total: Rows,
    reported: usize,
}

impl Registers {
    pub(super) fn from_args(args: &ArgMatches) -> AppResult<Option<Self>> {
        let Some(space) = args.get_one::<String>("io-space") else {
            return Ok(None);
        };
        if space.trim().is_empty() || space.len() > 128 || space.chars().any(char::is_control) {
            return Err(
                "expected a nonblank timeline space of at most 128 bytes without controls".into(),
            );
        }
        let mut ranges: Vec<_> = args
            .get_many::<(u64, u64)>("io-range")
            .expect("required by io-space")
            .copied()
            .collect();
        ranges.sort_unstable();
        let mut remaining = MAX_ADDRESSES;
        let mut previous = None;
        for &(start, end) in &ranges {
            if previous.is_some_and(|last| start <= last) {
                return Err("overlapping I/O ranges".into());
            }
            if end - start >= remaining {
                return Err("more than 4096 I/O addresses".into());
            }
            remaining -= end - start + 1;
            previous = Some(end);
        }
        Ok(Some(Self {
            space: space.clone(),
            ranges,
            file: Rows::new(),
            total: Rows::new(),
            reported: 0,
        }))
    }

    pub(super) fn observe(&mut self, space: &str, address: u64, kind: Kind, value: u8) {
        if space != self.space || kind == Kind::Fetch {
            return;
        }
        let index = self.ranges.partition_point(|&(_, end)| end < address);
        if self
            .ranges
            .get(index)
            .is_none_or(|&(start, _)| address < start)
        {
            return;
        }
        for rows in [&mut self.file, &mut self.total] {
            let register = rows.entry(address).or_default();
            let access = if kind == Kind::Read {
                &mut register.reads
            } else {
                &mut register.writes
            };
            access.count += 1;
            access.seen_zero |= !value;
            access.seen_one |= value;
        }
    }

    pub(super) fn finish_file(&mut self) -> AppResult<Value> {
        self.reported += self.file.len();
        if self.reported > MAX_ROWS {
            return Err("more than 8192 per-file register rows".into());
        }
        let rows = report(&self.file);
        self.file.clear();
        Ok(rows)
    }

    pub(super) fn summary(&self) -> Value {
        json!({"space":self.space, "ranges":self.ranges, "registers":report(&self.total)})
    }
}
