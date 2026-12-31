# Disc control for SDK cores

A drive has two independent pieces of state: whether the tray is open and
which image is selected. Opening the tray doesn't clear the selection. A
closed tray can be empty. The emulator owns the playlist, media and guest
hardware behavior; the SDK checks host requests between frames.

## Expose a drive

Add these items to your `Emulator` implementation with `retroflux_sdk::DiscControl`
in scope if `self.drive` implements
[`DiscDrive`](../crates/retroflux-sdk/src/session/discs.rs):

```rust
const DISC_CONTROL: DiscControl = DiscControl::Fixed;

fn disc_drive(&mut self) -> Option<&mut dyn retroflux_sdk::DiscDrive> {
    Some(&mut self.drive)
}
```

Return `None` for a load without a drive, such as a cartridge. The constant
lets `export_core!` advertise support before it knows which content will load.
Leave it at the default `DiscControl::None` for cores without disc support.

- Start closed on slot zero if available. `selected()` returns a zero-based
  index or `None` for an empty tray, including while open. `set_initial`
  establishes the startup selection without simulating a guest tray cycle.
- `count()` includes reserved slots. `image(i)` returns `None` for a missing
  or unfilled slot. For populated slots return `Some(DiscImage { path, label })`;
  either field may be `None`. Use a stable host path to support restoring the
  last disc and a friendly label for display. Don't put host paths in snapshots.
- `set_ejected` and `select` may refuse a request, for example while the
  drive is busy. Leave state unchanged on error. Preserve AV and storage
  sizes; changing AV outside a frame fails the session.
- To allow edits, use `DiscControl::Editable` instead of `Fixed` and implement `add`, `replace`
  and `remove` on `DiscDrive`. Append an unfilled slot on `add`. On removal,
  compact the list and adjust the selection, clearing it if the selected
  image was removed. Copy any
  borrowed bytes or strings needed after `replace` returns. For `NEED_FULLPATH`
  retain the opened `DiscContent::File(image)` handle rather than reopening its path.

## Keep paths for startup selection

For `NEED_FULLPATH` loads, both adapters pass `LoadContent::Path(content)`
to `Emulator::load` alongside the resolved `LoadConfig`.

Read the descriptor from `content.file`. Use the original absolute path in
`content.source` only for metadata, for example to name each validated
playlist entry relative to the playlist's parent. Keep native `PathBuf`s
and use `path.to_str()` for `DiscImage::path`: a non-UTF-8 path gives `None`
without preventing playback. Never reopen the descriptor by name or use its
path to grant access to other files. Resolve companions through
[RelativeFile](../crates/retroflux-disc/README.md#sets-and-cue).

The [fixture](../tests/support/discs.rs) reads a synthetic list of names
without opening companions. The SDK doesn't parse playlists or discover files.

## Use a native session

Call `set_initial_disc` after load, before the first step or successful
state restore. Restoring a checkpoint resumes its drive state even in a
fresh session. Reset doesn't reopen this startup window. An out-of-range
index or changed path falls back to slot zero if available. The saved path
is a comparison key, never an instruction to open a file.

```rust
use retroflux_sdk::{CoreError, Emulator, NativeSession};

fn resume<E: Emulator>(session: &mut NativeSession<E>, saved: (u32, &str))
    -> Result<(), CoreError>
{
    if session.disc_drive().is_some() {
        session.set_initial_disc(saved.0, saved.1)?;
    }
    Ok(())
}

fn swap<E: Emulator>(session: &mut NativeSession<E>, next: Option<u32>)
    -> Result<(), CoreError>
{
    session.set_disc_ejected(true)?;
    session.select_disc(next)?; // None leaves the tray empty.
    session.set_disc_ejected(false)
}
```

Inspect `session.disc_drive()` again after a refusal. For example, if closing
fails, the tray remains open with the requested selection. Repeating the
current tray state or the open tray's current selection is a successful no-op.

Use `session.supports_disc_edits()` to check for an active, editable drive
without changing the playlist or tray. It returns false for fixed lists,
loads without a drive and ended sessions. Fixed lists reject add, replace
and remove even if the drive implements those methods.

To append, call `add_disc()` for a new index, then with the tray open call
`replace_disc(index, bytes, optional_path)` or `replace_disc_path(index, path)`
according to the core's load mode. Native file replacements accept
`impl AsRef<Path>` and use the same absolute path, extension and nonempty
regular-file checks as native file loads.
Select the new index and close the tray. If population fails, retry or use
`remove_disc(index)` with the tray open to discard the reservation. Adding
alone doesn't select anything and doesn't require opening the tray.

## Libretro behavior and evidence

The [pinned ABI](../crates/retroflux-libretro-sys/libretro.h#L7261-L7548)
defines the callback semantics. The exporter registers during `retro_init`.
It tries the extended table for version 1 or later and falls back to the
legacy table if the query fails, reports zero or registration is declined.
Only the extended table supports initial selection and path/label queries.
The exporter copies the initial request for the next load attempt only and
checks it against the loaded drive before the first frame. Text queries
require space for the complete UTF-8 value and trailing NUL; failure writes
nothing. An index at or above the count selects an empty tray. A null
replacement removes a slot, not just the disc in the tray.

Source observations from RetroArch `69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576`:

- [runloop.c](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2194-L2225)
  reports version 1 and routes both registrations; the [disc interface](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L65-L115)
  copies the callback pointers.
- The [header](../crates/retroflux-libretro-sys/libretro.h#L7460-L7548) marks
  add and replace as required in both tables. RetroArch instead [checks both
  pointers](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L155-L163)
  before [showing Append](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/menu/menu_displaylist.c#L5478-L5492).
  The exporter supplies both required callbacks. RetroArch may therefore
  offer Append even for fixed playlists; the callbacks return false without
  modifying the list. Native callers can check `session.supports_disc_edits()` instead.
- [Startup](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L700-L812)
  requests a remembered nonzero index before loading and verifies index and
  path afterward. [Append](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L573-L665)
  reserves a slot, supplies a path, selects it and restores the tray state.
  Use file delivery for that workflow. A byte core receives an empty slice
  for a zero-size replacement. The fixture rejects it and leaves the reserved
  slot counted but unselectable until a valid replacement arrives. RetroArch
  tries to restore the old selection on failure but does not remove the slot.

Run the native and generated-ABI fixtures with:

```sh
mise exec -- cargo test --release -p retroflux-sdk -p retroflux-libretro-export \
  --test discs --test disc_files --test disc_fixed --test fullpath
```

These tests exercise the SDK and exported symbols, not a RetroArch binary,
frontend menus, Lab replay or any specific emulator port. This API doesn't
add playlist editing to the Retroflux loader or frontend.
