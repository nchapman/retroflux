# Live memory and address maps

Use `Emulator::system_ram` and `video_ram` for occasional observation. Native
callers borrow the slice; libretro callers get an independent snapshot (up to
16 MiB per view) and must query again for each read. Neither path copies RAM on
every frame. Keep using `InspectMemory` for debugger-specific banks and peeks.

Use `LiveMemory` instead when a host needs to **keep a pointer**. Store it in
the machine and make it the actual backing storage, not a copy made during
load. For example, allocate `ram: LiveMemory::new(0x800)` when constructing
the machine, then implement this hook inside `impl Emulator`:

```rust
fn memory_layout(&self) -> MemoryLayout {
    MemoryLayout {
        system: Some(self.ram.clone()),
        descriptors: vec![MemoryDescriptor {
            source: MemorySource::Live(self.ram.clone()),
            flags: MemoryFlags { system_ram: true, ..Default::default() },
            start: 0,
            select: 0xe000,
            disconnect: 0x1800,
            len: 0x800,
            ..Default::default()
        }],
        achievements: Some(true),
        ..Default::default()
    }
}
```

The types above come from `retroflux_sdk`. Write with
`self.ram.cells()[index].set(value)` and read with `.get()`. Cloning a handle
shares the bytes. These handles are single-threaded. The SDK validates the
layout at load and when requested. Return the same handles on each query. **Never replace the
allocation** on reset, media changes, option changes or restore. Save the bytes
as part of the machine state and restore into the same cells. Replacing the
handle leaves the host holding a valid but stale allocation. The same rules
apply to `video`. Live views take precedence for libretro, native compare,
seek and conformance. The native `session.system_ram()` and `video_ram()`
methods still call only the legacy hooks.

## Restoring without invalidating a host pointer

For raw RAM followed by a bank number, validate the bank first. This restores
directly into the retained allocation without allocating a scratch buffer:

```rust
fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
    let (&bank, ram) = bytes.split_last().ok_or("missing bank")?;
    if bank > 1 {
        return Err("invalid bank".into());
    }
    self.ram.copy_from_slice(ram)?;
    self.bank = bank;
    Ok(())
}
```

`copy_from_slice` checks the exact length before writing any cells. With
multiple buffers, check **all** lengths and other fallible conditions before
the first write. If decoding needs scratch space, use `ram.snapshot()` for
independent bytes or `ram.detached_copy()` for independent cells. A normal
`clone()` **shares** RAM, even if decoding fails. Set `ATOMIC_RESTORE`
only if every rejection leaves the whole machine unchanged. The
[native fixture](../crates/retroflux-sdk/tests/live_memory.rs) checks that a
bad trailing bank leaves retained RAM and serialized state untouched, then
restores a valid state through the same handle.

## Reading and describing the bus

Keep a validated map for each load. It replaces the old native
`session.memory_layout()?` API; the **core's** `Emulator::memory_layout`
hook is unchanged. Borrow a view between steps:

```rust
let map = session.memory_map()?;
let view = map.view(&session)?;
assert_eq!(view.read("", 0x1805), view.read("", 0x0005)); // Mirrored byte 5
let ram = view.system_ram().bytes(); // Cow: snapshot live cells, borrow legacy bytes
```

A view rejects a different load, even one of the same core and content.
Reacquire it after stepping; keep the map. Use `view.video_ram()` the same way.
Both RAM views expose lengths without copying. `map.resolve(space, address)`
returns the first matching descriptor and allocation index, **already including**
`offset`. For a descriptor at index `i` in `map.layout().descriptors`,
`view.backing(i)` returns the full allocation before the offset, or `None`
for a hole or an invalid index. A native client can also clone a live handle
from the layout and inspect its cells between steps.

- Use `MemorySource::Live` for RAM, ROM or a separate mapped buffer. Clone the
  same handle for aliases. `SaveRam` and `Rtc` refer to the session's existing
  persistent storage. `Unmapped` creates a hole that stops lookup; omit flags
  and offset. A descriptor alone does not create persistent storage.
- With zero `select`, use a naturally aligned power-of-two length and zero
  `disconnect`. Otherwise `address & select` must equal `start`. From the
  relative address, remove disconnected bits, pack the remaining bits and
  discard high bits until the index fits `len`. Add the backing offset last.
  A masked length of zero is inferred at load from the common bus width (the
  highest bit used by any select mask or linear range), select and disconnect.
  Use an unmapped descriptor with all bus bits selected to declare a wider bus.
- Names are case-sensitive, empty by default, and at most eight ASCII letters,
  digits, underscores or hyphens. A name cannot be another name plus one
  uppercase hex digit (`RAM` and `RAM0` conflict). Invalid names, masks, empty
  live views and out-of-bounds backing ranges fail load.
- `MemoryFlags` describes constant data, byte order, RAM uses, alignment and
  minimum access width (`MemoryWidth`). Flags describe the guest; they don't
  transform bytes or enforce immutability.

## Export contract and verification

Before the first frame the exporter sends `SET_MEMORY_MAPS` for a nonempty
map. `achievements: None` sends **no** support command. `Some(false)` opts out;
`Some(true)` explicitly opts in and requires live memory. Neither declaration
is inferred from the map. Unsupported optional commands do not fail load.
With no descriptors, `Some(true)` rejects nonempty legacy system or video RAM
unless the corresponding live view is supplied. A live battery cannot keep a
separate observation snapshot current. Supply `MemoryLayout::system` or
`video`, provide a suitable map, or explicitly opt out. A live view bypasses
the corresponding observation hook during validation and export.

Advertise support only if the game really exposes the addresses the host needs.
Copy the map header during the callback. The descriptor array, names and live
buffers last until unload or deinit. Read only within bounds, on the owner
thread between calls, never concurrently with emulation.

The [vendored ABI](../crates/retroflux-libretro-sys/libretro.h) defines the
commands, flags and descriptor contract. In RetroArch
`69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576`, `runloop.c` shallow-copies the
map and infers masks. `cheevos/cheevos.c` passes descriptors to
`deps/rcheevos/src/rc_libretro.c`, which retains regions:

- For a console with known regions, **any nonempty map replaces standard
  memory IDs**. Missing ranges get null filler, not a fallback to live system
  or save RAM. If the log says `Could not map region starting at`, check the
  console's real addresses and cover all required regions, or omit the map
  and provide live standard views. The SDK cannot validate console coverage.
- Without a map, known regions use system, video and save IDs. Without known
  regions, rcheevos uses system followed by save RAM even if a map exists.
  Keep the standard system view live for these hosts too.
- Selected-region lookup checks the reduced index against length rather than
  folding arbitrary non-power-of-two tails. Prefer explicit disconnected pins
  and power-of-two chips for portable mirrors.

At that same revision `cheat_manager.c` scans `len` bytes from `ptr` for each
`SYSTEM_RAM` descriptor, **ignoring `offset`**. A search can therefore inspect
or modify the wrong bytes even when achievements read correctly. The exporter
warns through the optional frontend logger. For cheat search, prefer a separate
zero-offset allocation or flag only the whole buffer. Do not rebase individual
pointers: the ABI requires descriptors sharing a byte to share a base pointer.
Nonzero offsets are valid and exported unchanged.

Run the native and generated-ABI fixtures with:

```sh
mise exec -- cargo test --release -p retroflux-sdk -p retroflux-libretro-export --test live_memory
```

These test the SDK and exporter, not a loader, an achievement service or a
Lab address-map consumer. Existing Lab observation reads are not a test of
retained pointers.
