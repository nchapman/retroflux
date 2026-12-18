//! Generated ROM-only cartridge; no game, boot ROM or private assets needed.
use retroflux_gb::{GameBoy, Model, ModelPreference};
use retroflux_sdk::{Emulator, InspectMemory, Location, LogicalAddress, MemoryRegion};

const WRAM: MemoryRegion = MemoryRegion {
    name: "system",
    len: 0x8000,
};

// Only for a CGB with the full physical WRAM view. No mapper guesses or
// attempts to identify banks by comparing byte values.
struct CgbWram<'a>(&'a GameBoy);

impl InspectMemory for CgbWram<'_> {
    fn regions(&self) -> &[MemoryRegion] {
        &[WRAM]
    }

    fn resolve(&self, address: LogicalAddress<'_>) -> Option<Location> {
        if address.space != "cpu" || !(0xc000..=0xfdff).contains(&address.address) {
            return None;
        }
        // $E000-$FDFF mirrors $C000-$DDFF. SVBK zero selects bank one.
        let bank = if address.address & 0x1000 == 0 {
            0
        } else {
            (self.0.peek_raw(0xff70) & 7).max(1)
        };
        WRAM.location(u64::from(bank) * 0x1000 + (address.address & 0xfff))
    }

    fn peek(&self, location: Location) -> Option<u8> {
        if location.region != WRAM.name {
            return None;
        }
        self.0
            .system_ram()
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

fn snapshot(gb: &GameBoy) -> Vec<u8> {
    let mut bytes = vec![0; GameBoy::SAVE_STATE_BYTES];
    gb.save_state(&mut bytes).unwrap();
    bytes
}

fn check(gb: &GameBoy, bank: u64, value: u8) {
    let base = bank * 0x1000;
    let offset = base + 0x123;
    let before = snapshot(gb);
    let view = CgbWram(gb);
    assert_eq!(view.regions(), &[WRAM]);
    for address in [0xd123, 0xf123] {
        assert_eq!(view.resolve(cpu(address)), WRAM.location(offset));
        assert_eq!(view.peek_logical(cpu(address)), Some(value));
        assert_eq!(gb.peek_raw(address as u16), value);
    }
    assert_eq!(view.resolve(cpu(0xe123)), WRAM.location(0x123));
    assert_eq!(view.resolve(cpu(0xfdff)), WRAM.location(base + 0xdff));
    assert_eq!(view.peek(WRAM.location(0x1123).unwrap()), Some(0x51));
    for address in [0, 0x8000, 0xbfff, 0xfe00, 0xff70, 0x1d123, u64::MAX] {
        assert_eq!(view.resolve(cpu(address)), None);
        assert_eq!(view.peek_logical(cpu(address)), None);
    }
    assert_eq!(
        view.resolve(LogicalAddress {
            space: "ppu",
            address: 0xd123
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
    assert_eq!(
        view.peek(Location {
            region: "system",
            offset: WRAM.len
        }),
        None
    );
    assert!(before == snapshot(gb), "inspection changed machine state");
    println!(
        "cpu:D123 = cpu:F123 -> system:{offset:04X} = {value:02X}; unsupported: None; snapshot unchanged"
    );
}

fn main() {
    let mut rom = vec![0; 0x8000];
    rom[0x143] = 0xc0; // CGB only
    rom[0x14d] = 0x27; // header checksum
    let code = [
        0x3e, 0, 0xe0, 0x70, // SVBK = 0 (bank 1)
        0x3e, 0x51, 0xea, 0x23, 0xd1, // [$D123] = $51
        0x3e, 3, 0xe0, 0x70, // SVBK = 3
        0x3e, 0x73, 0xea, 0x23, 0xf1, // [$F123] = $73 via echo
        0x76, // HALT
    ];
    rom[0x100..0x100 + code.len()].copy_from_slice(&code);
    let mut gb = GameBoy::new(&rom, ModelPreference::Auto).unwrap();
    assert_eq!(gb.model(), Model::Cgb);
    assert_eq!(gb.system_ram().len() as u64, WRAM.len);
    for _ in 0..4 {
        gb.run_cycles(1); // one complete instruction per call
    }
    check(&gb, 1, 0x51);
    gb.run_cycles(100);
    assert!(gb.cpu().halted);
    check(&gb, 3, 0x73);
}
