# Loading libretro subsystems

A subsystem lets a core load an ordered set of files together, for example
linked cartridges. Use a **trusted core** and its documented subsystem identifier
and slot order. Supply one `--component` per slot instead of positional content.
Use `-` for an omitted optional slot, including at the end. For a file literally
named `-`, use `./-`.

For example, the [diagnostic core](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core/src/subsystem.rs) declares
`link` with a cartridge, an optional adapter and a second cartridge:

```sh
RETROFLUX_SCENARIO=save-subsystem retroflux run --headless --core "$CORE" \
  --subsystem link --component left.cart --component - --component right.rom \
  --frames 60 --save-dir saves
```

Use `--frames 0` to check a load without running or restoring battery data.
An unknown identifier, wrong slot count, missing required component, invalid
extension or rejected load fails the launch. There is no retry as an ordinary
game. Use playlists and disc control, not subsystems, for multi-disc games.

## Contract and ownership

The [libretro header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L1423-L1476)
requires registration during `retro_set_environment`. The loader copies the
[descriptors](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L5701-L5813), including
strings and per-ROM memory. A malformed replacement leaves the last valid
table intact. Retroflux accepts up to 20 subsystems, each with 1–10 ROM slots
and up to 32 memory descriptors per slot. Identifiers use `a`–`z`; identifiers
and numeric subsystem IDs must be unique. Save extensions must be 1–32 ASCII
letters or digits. Two present slots cannot independently restore the same
memory ID: the memory exports take only an ID, not a slot number.

`LibretroCore::start_with_subsystem` takes an identifier and `&[Option<&Path>]`.
Each slot uses its own extensions, archive policy and full-path requirement.
Content overrides apply to the selected extension, including an extracted
member. The first matching override wins. Both the ordinary descriptor array
passed to `retro_load_game_special` and the [extended array](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L2297-L2314)
returned by `GET_GAME_INFO_EXT` preserve slot order and zero out absent slots.
The first ROM's special status for categorization does **not** shorten either
array. The session owns buffers and temporary extractions through deinit.

`LibretroSession::subsystems` exposes copied registrations; `subsystem` gives
the selected one. Use `component_readers` for identity, not `content_reader`.
`subsystem_memory` lists only present slots. The session checks declarations
before querying, reading or restoring a region. This is host support for
third-party libretro cores. [SDK cores and their exports](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/sdk-subsystems.md)
can publish and load these modes. Library launch, handheld and Android hosts
and Lab workloads do not select them. `info` remains a metadata query, not a registration pass.

## Identity and persistence

[SubsystemIdentity](../crates/retroflux-runtime/src/subsystem.rs) hashes the
identifier and ordered presence markers with the digest of each present
component's selected bytes. Paths and archive metadata do not participate.
Changing even a secondary ROM or moving a gap changes the recording identity
and selects a different set of saves and state slots. Keep full-path files
unchanged while loaded. Save keys additionally include the core name; state
compatibility still checks version and platform. Ordinary saves are unchanged.

Only declared, nonempty regions are restored before stepping, including any
explicitly declared save RAM or RTC IDs. Registration rejects other IDs below
`0x100`, including system and video RAM. Custom IDs at or above `0x100` are
normal for subsystems. As with standard saves, the [unsafe loader contract](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader.rs)
requires trusted cores to provide exclusively writable storage for every
declared save region during restore. Neither a numeric ID nor a non-null
pointer proves writability. Don't load cores that violate this contract.
Files use
`<key>-<zero-based-slot>-<memory-id>.<extension>` under `--save-dir`, and
states go in `States/<key>/`. They have the
same locks, size checks, recovery and atomic replacement as ordinary battery
files. A failed restore prevents play. A failed capture stops further core
reads; earlier captures can still publish after successful teardown. Headless
runs save on clean exit, not on a timer. `--no-save-ram`, zero frames and
recording/replay skip battery persistence. Explicit states remain separate.

## Reference and verification

Compared with RetroArch 1.22.2 (`69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576`):
[registration](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L412-L503),
[slot validation and attributes](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_content.c#L1147-L1236),
[parallel descriptors](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_content.c#L421-L440),
[special dispatch](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L7907-L7912)
[per-ROM saves](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L4142-L4202)
and [restoring those regions](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/save.c#L344-L384).
Unlike RetroArch's partial copy, Retroflux requires an exact size match.
Retroflux rejects oversized tables rather than truncating them, retains the
memory declarations and uses content keys instead of ROM stems. The
[CLI tests](../apps/retroflux/tests/subsystems.rs) run the trusted diagnostic
core in separate processes. This is a source comparison and a host test,
not a paired RetroArch run or a claim about commercial games.
