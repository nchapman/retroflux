use retroflux_cpu::decoder;
use std::cell::RefCell;

thread_local! {
    static EVENTS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

fn hit(index: usize) {
    EVENTS.with_borrow_mut(|events| events.push(index));
}

#[decoder(8, specialize, identify = identify, profile(test, "cpu.byte", BYTE, hit))]
fn execute(op: u8) -> Option<u8> {
    match op {
        Load("00 value:b6") => Some(value),
        Halt(0xff) => {
            assert_eq!(EVENTS.with_borrow(|events| events.last().copied()), Some(1));
            None
        }
        _ => None,
    }
}

#[test]
fn specialization_counts_source_rows_once_including_the_shared_fallback() {
    assert_eq!(
        BYTE,
        [
            "dist.cpu.byte.Load",
            "dist.cpu.byte.Halt",
            "dist.cpu.byte._"
        ]
    );
    for op in 0..=255 {
        let expected = match op {
            0..=63 => 0,
            255 => 1,
            _ => 2,
        };
        assert_eq!(identify(op).is_some(), expected != 2);
        assert_eq!(execute(op), (op < 64).then_some(op));
        assert_eq!(EVENTS.take(), [expected]);
    }
}

#[decoder(32, group = 1, profile(test, "cpu.wide", WIDE, crate::hit))]
fn grouped(op: u32) -> u32 {
    match op {
        High("1 value:u31") => value,
        Low("0 value:u31") => value,
    }
}

#[test]
fn grouping_preserves_source_order_even_when_groups_are_sorted() {
    assert_eq!(WIDE, ["dist.cpu.wide.High", "dist.cpu.wide.Low"]);
    assert_eq!(grouped(5), 5);
    assert_eq!(grouped(u32::MAX), i32::MAX as u32);
    assert_eq!(EVENTS.take(), [1, 0]);
}

#[test]
fn grouped_guards_count_source_rows_not_sorted_prefixes() {
    #[decoder(16, group = 1, identify = label, profile(test, "cpu.map", MAP, hit))]
    fn decode(op: u16) -> u16 {
        match op {
            LowOdd("00 ............. 1") => 1,
            Upper("1 ...............") => 2,
            Even("0 .............. 0") => 3,
            HighOdd("01 ............. 1") => 4,
        }
    }

    for op in 0..=u16::MAX {
        let (index, name) = match op {
            0x8000.. => (1, "Upper"),
            _ if op & 1 == 0 => (2, "Even"),
            ..=0x3fff => (0, "LowOdd"),
            _ => (3, "HighOdd"),
        };
        assert_eq!(label(op), Some(name), "{op:04x}");
        assert_eq!(decode(op), index as u16 + 1, "{op:04x}");
        assert_eq!(EVENTS.take(), [index], "{op:04x}");
        assert_eq!(MAP[index].strip_prefix("dist.cpu.map."), Some(name));
    }
}

#[test]
fn identification_and_profiling_share_raw_identifier_names() {
    #[decoder(8, identify = label, profile(test, "cpu.raw", RAW, hit))]
    fn run(op: u8) {
        match op {
            r#move(0x42) => (),
            _ => (),
        }
    }

    run(0x42);
    assert_eq!(EVENTS.take(), [0]);
    assert_eq!(RAW[0], "dist.cpu.raw.move");
    assert_eq!(label(0x42), Some("move"));
}

#[test]
fn specialized_coverage_distinguishes_reserved_rows_from_unclaimed_bytes() {
    #[decoder(8, specialize, identify = row, profile(any(), "cpu.off", UNUSED, missing::hit))]
    const fn decode(op: u8) -> Option<u8> {
        match op {
            Load("0 value:b7") => Some(value),
            Reserved(0xff) => None,
            _ => None,
        }
    }

    retroflux_cpu::assert_byte_map!(row, except 0x80..=0xfe);
    const RESULTS: [Option<u8>; 3] = [decode(1), decode(0x80), decode(0xff)];
    assert_eq!(RESULTS, [Some(1), None, None]);
    assert_eq!(row(0x80), None);
    assert_eq!(row(0xff), Some("Reserved"));
}

#[decoder(16, profile(any(), "cpu.off", UNUSED, missing::hit))]
const fn disabled(op: u16) -> u32 {
    match op {
        Take("value:u16") => value,
    }
}

#[test]
fn disabled_hook_requires_no_callback_or_storage_and_allows_const_evaluation() {
    const VALUE: u32 = disabled(37);
    assert_eq!(VALUE, 37);
}
