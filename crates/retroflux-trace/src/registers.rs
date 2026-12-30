//! Sparse byte-register coverage. Callers bound the address space, resolve
//! aliases and byte lanes, and decide which bus accesses to count. No events
//! are retained. Counts saturate at `u64::MAX`; masks continue to accumulate.
use std::cell::RefCell;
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

/// Synchronous capture for bus hooks that don't take an explicit `Rows`.
/// Keep a separate thread-local instance in each port, outside machine state.
/// The port still decides which addresses and byte lanes to report.
#[derive(Default)]
pub struct Capture {
    rows: RefCell<Option<Rows<u32>>>,
}

impl Capture {
    pub const fn new() -> Self {
        Self {
            rows: RefCell::new(None),
        }
    }

    /// Collect accesses during `run` only. Unwinding discards partial evidence.
    ///
    /// # Panics
    /// Panics if another capture is already active on this instance.
    pub fn run<T>(&self, run: impl FnOnce() -> T) -> (T, Rows<u32>) {
        struct Reset<'a>(&'a Capture);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.rows.take();
            }
        }

        assert!(!self.active(), "nested register capture");
        self.rows.replace(Some(Rows::new()));
        let _reset = Reset(self);
        let result = run();
        (result, self.rows.take().expect("capture active"))
    }

    /// Check before using a fast path that skips individual bus transactions.
    pub fn active(&self) -> bool {
        self.rows.borrow().is_some()
    }

    pub fn read(&self, address: u32, value: u8) {
        if let Some(rows) = self.rows.borrow_mut().as_mut() {
            read(rows, address, value);
        }
    }

    pub fn write(&self, address: u32, value: u8) {
        if let Some(rows) = self.rows.borrow_mut().as_mut() {
            write(rows, address, value);
        }
    }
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
    fn captures_are_isolated_and_inactive_outside_the_scope() {
        let a = Capture::new();
        let b = Capture::new();
        a.read(1, 0);
        let ((result, other), rows) = a.run(|| {
            assert!(a.active());
            assert!(!b.active());
            b.run(|| {
                a.read(3, 0x81);
                a.read(3, 0x01);
                b.write(3, 0xff);
                42
            })
        });
        assert_eq!(result, 42);
        assert_eq!(rows.len(), 1);
        let access = rows[&3].reads;
        assert_eq!(
            (access.count, access.seen_zero, access.seen_one),
            (2, 254, 129)
        );
        assert_eq!(rows[&3].writes.count, 0);
        assert_eq!(other[&3].reads.count, 0);
        assert_eq!(other[&3].writes.count, 1);
        assert!(!a.active());
        assert!(!b.active());
    }

    #[test]
    fn nested_capture_panics_and_unwinding_discards_the_partial_run() {
        let capture = Capture::new();
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            capture.run(|| {
                capture.write(1, 0xff);
                capture.run(|| ());
            })
        }));
        assert!(failed.is_err());
        assert!(!capture.active());
        assert!(capture.run(|| ()).1.is_empty());
    }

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
