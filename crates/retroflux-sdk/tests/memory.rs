use retroflux_sdk::{InspectMemory, Location, LogicalAddress, MemoryRegion};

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
        match (address.space, address.address) {
            ("cpu", byte @ 0..=3) => RAM.location(self.bank * 2 + byte % 2),
            _ => None,
        }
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
