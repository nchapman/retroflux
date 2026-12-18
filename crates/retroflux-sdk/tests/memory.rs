use retroflux_sdk::{BankWindow, InspectMemory, Location, LogicalAddress, MemoryRegion};

const RAM: MemoryRegion = MemoryRegion {
    name: "system",
    len: 4,
};

struct Machine {
    bank: u64,
    ram: [u8; 4],
}

impl InspectMemory for Machine {
    fn regions(&self) -> &[MemoryRegion] {
        &[RAM]
    }

    fn resolve(&self, address: LogicalAddress<'_>) -> Option<Location> {
        BankWindow::mirrored(cpu(0), 4, 2).resolve(address, RAM, self.bank)
    }

    fn peek(&self, location: Location) -> Option<u8> {
        if location.region != RAM.name {
            return None;
        }
        self.ram
            .get(usize::try_from(location.offset).ok()?)
            .copied()
    }
}

fn cpu(address: u64) -> LogicalAddress<'static> {
    LogicalAddress {
        space: "cpu",
        address,
    }
}

#[test]
fn mirrors_follow_the_bank_but_physical_locations_do_not() {
    let mut machine = Machine {
        bank: 0,
        ram: [0, 1, 2, 3],
    };
    let first = machine.resolve(cpu(1)).unwrap();
    assert_eq!(machine.resolve(cpu(3)), Some(first));
    assert_eq!(machine.peek_logical(cpu(3)), Some(1));
    machine.bank = 1;
    assert_eq!(machine.resolve(cpu(3)), RAM.location(3));
    assert_eq!(machine.peek_logical(cpu(1)), Some(3));
    assert_eq!(machine.peek(first), Some(1));
}

#[test]
fn unknown_names_and_invalid_addresses_do_not_alias_valid_bytes() {
    let machine = Machine {
        bank: 0,
        ram: [0; 4],
    };
    let view: &dyn InspectMemory = &machine;
    assert_eq!(view.regions(), &[RAM]);
    assert_eq!(
        view.peek_logical(LogicalAddress {
            space: "gpu",
            address: 0
        }),
        None
    );
    assert_eq!(
        view.peek(Location {
            region: "video",
            offset: 0
        }),
        None
    );
    for offset in [RAM.len, u64::MAX] {
        assert_eq!(RAM.location(offset), None);
        assert_eq!(
            view.peek(Location {
                region: RAM.name,
                offset
            }),
            None
        );
        assert_eq!(view.peek_logical(cpu(offset)), None);
    }
}

#[test]
fn only_explicit_mirrors_repeat_and_bank_selection_never_wraps() {
    let region = MemoryRegion {
        name: "tiles",
        len: 8,
    };
    let plain = BankWindow::new(cpu(10), 3);
    let repeated = BankWindow::mirrored(cpu(10), 7, 3);
    assert!(!repeated.contains(cpu(9)));
    assert!(!plain.contains(cpu(13)));
    assert_eq!(plain.resolve(cpu(13), region, 1), None);
    for (address, offset) in (10..17).zip([3, 4, 5, 3, 4, 5, 3]) {
        assert!(repeated.contains(cpu(address)));
        assert_eq!(
            repeated.resolve(cpu(address), region, 1),
            region.location(offset)
        );
    }
    assert!(!repeated.contains(cpu(17)));
    assert_eq!(plain.resolve(cpu(11), region, 2), region.location(7));
    assert_eq!(plain.resolve(cpu(12), region, 2), None);
    assert_eq!(plain.resolve(cpu(10), region, 3), None);
}

#[test]
fn wide_windows_check_both_logical_and_physical_arithmetic() {
    let region = MemoryRegion {
        name: "archive",
        len: u64::MAX,
    };
    let width = 1 << 40;
    let start = u64::MAX - (width - 1);
    let window = BankWindow::new(cpu(start), width);
    assert_eq!(
        window.resolve(cpu(u64::MAX), region, 1),
        region.location(2 * width - 1)
    );
    assert_eq!(window.resolve(cpu(start), region, 1 << 24), None);
    let large = BankWindow::new(cpu(0), (1 << 63) + 1);
    assert_eq!(large.resolve(cpu(1 << 63), region, 1), None);
    for invalid in [
        BankWindow::new(cpu(start), width + 1),
        BankWindow::mirrored(cpu(start), 0, 3),
        BankWindow::mirrored(cpu(start), 3, 0),
    ] {
        assert!(!invalid.contains(cpu(start)));
        assert_eq!(invalid.resolve(cpu(start), region, 0), None);
    }
}
