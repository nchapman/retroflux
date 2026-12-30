# Load multiple components with the SDK

Use a subsystem for content that operates together, such as two linked
cartridges. Keep BIOS files in `Emulator::FIRMWARE` and use disc controls for
swappable media. Use `Emulator::load` for ordinary byte, file and no-content loads.

## Declare a mode

Put the main image first. Each slot has its own content flags, independent of
`Emulator::NEED_FULLPATH` and `BLOCK_EXTRACT`. For example, add these items to
an `impl Emulator` with the corresponding `retroflux_sdk` types in scope:

```rust
const SUBSYSTEMS: &'static [Subsystem] = &[Subsystem {
    id: 42,
    ident: "pair",
    description: "Paired cartridges",
    slots: &[
        SubsystemSlot {
            description: "Left cartridge",
            extensions: &["rom", "bin"],
            required: true,
            need_fullpath: false,
            block_extract: false,
            memory: &[
                SubsystemMemory { id: 300, extension: "sav" },
                SubsystemMemory { id: 301, extension: "rtc" },
            ],
        },
        SubsystemSlot {
            description: "Right cartridge",
            extensions: &["img"],
            required: false,
            need_fullpath: true,
            block_extract: false,
            memory: &[SubsystemMemory { id: 302, extension: "sav2" }],
        },
    ],
}];

fn load_subsystem(
    id: u32,
    content: Vec<SubsystemContent<'_>>,
    config: LoadConfig<'_>,
) -> Result<Self, CoreError> {
    let mut slots = content.into_iter();
    let (42, Some(SubsystemContent::Bytes(left))) = (id, slots.next()) else {
        return Err("expected left cartridge".into());
    };
    let right = match slots.next() {
        Some(SubsystemContent::Path(image)) => Some(image),
        Some(SubsystemContent::Missing) => None,
        _ => return Err("invalid right cartridge".into()),
    };
    Self::boot_pair(left, right, config)
}

fn subsystem_memory_bytes(&self, id: u32) -> usize {
    match id {
        300 | 302 => 8192,
        301 => 16,
        _ => 0,
    }
}
```

`boot_pair` is your constructor. Validate the image formats there. Borrowed
bytes last only through load; keep the owned `PathContent` for random access.
The SDK opens a nonempty regular file at an absolute path, checking its
extension if listed. Read from `file`; `source` is metadata only.
Native hosts handle archive extraction themselves.

`Subsystem::validate_all` checks the entire table: up to 20 modes, each with a
unique number and lowercase ASCII letter identifier, 1–10 slots and up to 32
regions per slot. Use distinct memory IDs starting at `0x100` within a mode,
even for optional slots. Save extensions are 1–30 ASCII letters or digits,
without a dot, and must be unique within a slot ignoring case. Invalid tables
cannot be advertised or loaded as subsystems. The exporter reports the first
error to the frontend logger or stderr at registration. A memory error names
the subsystem, zero-based slot, memory ID, extension and reason.

[RetroArch at 69a4f0ea](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L4165-L4200)
uses a 32-byte buffer including the dot and terminator. It names saves by
component filename and extension, not memory ID. Slots may reuse an extension,
but if two components have the same filename stem and share a save directory,
one save can overwrite the other. Use distinct extensions across such slots.

## Load and persist

A native host passes one entry per slot, including `SubsystemInput::Missing`
for an empty optional position. Empty bytes are not a missing slot.

```rust
let inputs = [
    SubsystemInput::Bytes(&left_rom),
    SubsystemInput::Path(right_path), // absolute PathBuf
];
let files: &[(&str, &[u8])] = &[("boot.bin", &boot)];
let load = Load::subsystem(42, &inputs)
    .options(&[("link", "on")])
    .firmware(files);
let session = NativeSession::<Pair>::load(load)?;
for (id, cells) in session.subsystem_memory() {
    let bytes: Vec<u8> = cells.iter().map(std::cell::Cell::get).collect();
    // Save `bytes` under the component and region identified by `id`.
}
```

Options resolve to declared values and firmware is validated as for
ordinary loads. The SDK asks for each present component's region sizes
once, skips zeros and limits the total to 16 MiB. Override
`init_subsystem_memory(id, bytes)` to change zeroed power-on contents. Restore
saved bytes with `Cell::set` before stepping, after checking lengths. During
emulation use `frame.subsystem_memory(id)` to access the same cells. Native
iteration follows slot then region declaration order. These regions are
separate from ordinary battery RAM, RTC and the emulator's machine snapshot;
include them when checkpointing all mutable storage.

## Export and verify

`export_core!` registers a terminated `SET_SUBSYSTEM_INFO` table during
`retro_set_environment`. As specified by [libretro.h](../crates/retroflux-libretro-sys/libretro.h),
call `retro_load_game_special` with the numeric mode ID and a `retro_game_info`
array in slot order. Zero the entire entry for each missing optional slot. Use
a non-null buffer for a supplied byte slot and a live absolute UTF-8 path for a
full-path slot. The exporter retains nested metadata through deinit because
[RetroArch's runloop at 69a4f0ea](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2747-L2799)
shallow-copies the outer table. Read or write `retro_get_memory_data(id)` only
between calls, within `retro_get_memory_size(id)` and before unload. Inactive
IDs return null and zero.

The [native fixture](../crates/retroflux-sdk/tests/subsystems.rs) and
[export fixture](../crates/retroflux-libretro-export/tests/subsystems.rs)
exercise these APIs directly, not a frontend or Lab launch route:

```sh
mise exec -- cargo test --release -p retroflux-sdk -p retroflux-libretro-export --test subsystems
```
