//! Sparse byte-register coverage. Callers bound the address space, resolve
//! aliases and byte lanes, and decide which bus accesses to count. No events
//! are retained. Counts saturate at `u64::MAX`; masks continue to accumulate.
use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

/// Observations in one direction. Each mask marks the bits observed with
/// that value at least once; a bit can occur in both masks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Access {
    pub count: u64,
    pub seen_zero: u8,
    pub seen_one: u8,
}

impl Access {
    /// Record one byte, including repeated values.
    pub fn observe(&mut self, value: u8) {
        self.count = self.count.saturating_add(1);
        self.seen_zero |= !value;
        self.seen_one |= value;
    }

    fn merge(&mut self, other: &Self) {
        self.count = self.count.saturating_add(other.count);
        self.seen_zero |= other.seen_zero;
        self.seen_one |= other.seen_one;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Register {
    pub reads: Access,
    pub writes: Access,
}

/// One entry per observed address, in address order.
pub type Rows<A> = BTreeMap<A, Register>;

/// Record a byte read at the supplied logical address.
pub fn read<A: Ord>(rows: &mut Rows<A>, address: A, value: u8) {
    rows.entry(address).or_default().reads.observe(value);
}

/// Record a byte write at the supplied logical address.
pub fn write<A: Ord>(rows: &mut Rows<A>, address: A, value: u8) {
    rows.entry(address).or_default().writes.observe(value);
}

/// Add a capture to the total. Merging the same capture twice counts it twice.
pub fn merge<A: Copy + Ord>(total: &mut Rows<A>, capture: &Rows<A>) {
    for (&address, row) in capture {
        let combined = total.entry(address).or_default();
        combined.reads.merge(&row.reads);
        combined.writes.merge(&row.writes);
    }
}

/// Return Lab's sorted JSON array of `{address, reads, writes}` objects.
pub fn report<A: Copy + Into<u64>>(rows: &Rows<A>) -> Value {
    Value::Array(
        rows.iter()
            .filter(|(_, row)| row.reads.count != 0 || row.writes.count != 0)
            .map(|(&address, row)| {
                json!({"address": address.into(), "reads": row.reads, "writes": row.writes})
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_orders_observed_addresses_and_separates_directions() {
        let mut rows = Rows::<u16>::new();
        rows.entry(0xff01).or_default();
        assert_eq!(report(&rows), json!([]));
        write(&mut rows, 0xffff, 0);
        read(&mut rows, 0xff00, 0x81);
        read(&mut rows, 0xff00, 0x01);
        write(&mut rows, 0xff00, 0xff);
        assert_eq!(
            report(&rows),
            json!([
                {"address":65280,"reads":{"count":2,"seen_zero":254,"seen_one":129},
                 "writes":{"count":1,"seen_zero":0,"seen_one":255}},
                {"address":65535,"reads":{"count":0,"seen_zero":0,"seen_one":0},
                 "writes":{"count":1,"seen_zero":255,"seen_one":0}}
            ])
        );
    }

    #[test]
    fn merging_repeated_captures_matches_observing_every_byte() {
        let mut capture = Rows::<u32>::new();
        read(&mut capture, 0x04000000, 0xaa);
        write(&mut capture, 0x04000000, 0x01);
        write(&mut capture, 0x04000001, 0);
        let mut total = Rows::new();
        read(&mut total, 0x04000000, 0x55);
        write(&mut total, 0x04000000, 0x80);
        let mut expected = total.clone();
        for _ in 0..2 {
            merge(&mut total, &capture);
            read(&mut expected, 0x04000000, 0xaa);
            write(&mut expected, 0x04000000, 0x01);
            write(&mut expected, 0x04000001, 0);
        }
        assert_eq!(total, expected);
    }

    #[test]
    fn saturated_counts_still_collect_evidence() {
        let mut rows = Rows::new();
        read(&mut rows, u64::MAX, 0);
        rows.get_mut(&u64::MAX).unwrap().reads.count = u64::MAX;
        read(&mut rows, u64::MAX, 1);
        let mut more = Rows::new();
        read(&mut more, u64::MAX, 2);
        merge(&mut rows, &more);
        let result = report(&rows);
        assert_eq!(result[0]["address"], u64::MAX);
        assert_eq!(
            result[0]["reads"],
            json!({"count":u64::MAX,"seen_zero":255,"seen_one":3})
        );
    }
}
