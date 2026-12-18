# Mapping and transferring storage

These SDK helpers are optional. Use `BankWindow` for regular banks or mirrors
and the `FrameContext` copy methods when a machine works with byte slices.
Neither helper defines a bus, owns memory or changes the save format.

## Map a logical byte to physical storage

Suppose a display can select one of three 30-byte tile banks. Its 90-byte
window shows the selected bank three times:

```rust
use retroflux_sdk::{BankWindow, LogicalAddress, MemoryRegion};

let tiles = MemoryRegion { name: "tiles", len: 90 };
let display = |address| LogicalAddress { space: "display", address };
let window = BankWindow::mirrored(display(100), 90, 30);
let bank = 2; // Selected by the machine.
assert_eq!(window.resolve(display(104), tiles, bank), tiles.location(64));
assert_eq!(window.resolve(display(134), tiles, bank), tiles.location(64));
assert!(!window.contains(display(190)));
assert_eq!(window.resolve(display(104), tiles, 3), None);
```

Use `BankWindow::new(display(100), 30)` for a single, unmirrored view.
`contains` checks the address space and logical range, not device enablement
or physical storage. `resolve` adds the offset within the bank to the selected
bank's base and checks the resulting byte against the region. It never wraps
bank numbers. Zero lengths, overflowing ranges or arithmetic, and missing bytes
return no location. A window may end at `u64::MAX`.

The machine still decides which device responds and how registers select banks.
For irregular mappings, use `MemoryRegion::location` directly. In `InspectMemory`,
resolve again after a bank change; a previously returned `Location` still names
its original physical byte. Inspection must not trigger a bus read.

## Copy persistent bytes during a frame

If your machine already uses `frame.save_ram()` and `frame.rtc()` cells directly,
keep doing so. For a machine with its own byte buffers, a typical `run_frame`
sequence is:

```rust
frame.copy_save_ram_into(&mut self.ram)?;
frame.copy_rtc_into(&mut self.clock)?;
self.advance();
frame.copy_save_ram_from(&self.ram)?;
frame.copy_rtc_from(&self.clock)?;
```

`into` reads host storage; `from` replaces it. Each call copies exactly one
region without allocating. A length mismatch returns an error before changing
any destination byte. An absent region matches an empty slice. Separate calls
are independent, not a transaction.

Size the buffers to match `save_ram_bytes()` and `rtc_bytes()` at configured
load. Use `init_save_ram` and `init_rtc` for power-on defaults only. Read the
host bytes before using local copies, including on the first frame: a restored
save can legitimately contain only zeroes. Reset and snapshot restore do not
reinitialize persistent storage. Keep these copies out of machine snapshots.
