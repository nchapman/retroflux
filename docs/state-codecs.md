# Fixed-width machine snapshots

[retroflux-state](../crates/retroflux-state/src/lib.rs) is an optional Rust
library for ports that want to define their own bytes. It has no dependencies
and doesn't change the [SDK snapshot contract](../CORE_SDK.md). From a core
under `cores/`, add `retroflux-state = { path = "../../crates/retroflux-state" }`
under `[dependencies]`.

Run the [sequencer example](../crates/retroflux-state/examples/sequencer.rs):

```sh
cargo run -p retroflux-state --example sequencer
```

A voice owns its mode, enable flag and two signed levels. Its parent chooses
where the voice appears, adds a version and stores the current step. The track
length belongs to the loaded content, not the snapshot. The example rejects a
step outside that track without changing even the earlier voice fields.

## Choose the bytes

Implement `State` for each record. Sum field widths in `const SIZE`, not with
`size_of` on a Rust struct. Write fields with `w.write(&field)?` and construct
a fresh value with `r.read()?` in the same order. Each typed operation is
bounded by the record's declared width and must use every byte.

- Fixed-width integers and `f32`/`f64` use little-endian bytes. Floats preserve
  bits; reject non-finite values yourself if the machine requires it. Booleans
  accept only `0` and `1`. Assign stable enum codes and implement `TryFrom<u8>`
  for `r.tag("mode")?`. Don't persist pointers, native widths or Rust layout.
- `[T; N]` stores consecutive elements with no count (`T: State + Default`).
  For large memory blocks use `w.bytes(slice)?` and `r.bytes(len)?` instead of
  constructing large arrays on the stack. The reader borrows the input.
- `w.zeros(n)?` writes exactly `n` zero bytes, even on a reused buffer. It
  checks the whole range before writing. For fixed-capacity queues, validate
  the count and write the live elements before padding the unused slots.
  Keep the read policy local: GB skips unused PCM slots with `r.bytes(n)?`,
  PSX checks those bytes are zero, and Dreamcast's AICA queue has no padding.
- `section(name, width, ...)` bounds a group and adds error context, **not**
  bytes. Errors report absolute offsets, e.g. `voice: byte 3: invalid bool: 2`.
  Use `Error::new(r.position(), Kind::Invariant(...))` at a field boundary for
  port-specific checks.
- No envelope is required. `w.version(1)?` explicitly adds a little-endian
  `u16`; `r.version(1)?` requires that exact value. For migrations, read the
  number yourself and dispatch to a supported layout. The port decides which
  versions, content and settings are compatible. A version alone can't detect
  corruption. Keep inspectable debug views separate from this wire format.

## Use the SDK buffer

For a fixed record set `Emulator::STATE_BYTES` to `Snapshot::SIZE` with `State`
in scope. The SDK supplies exact slices. Inside the two `Emulator` methods,
`?` converts codec errors to `CoreError`:

```rust
fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
    retroflux_state::encode(&self.live, bytes)?;
    Ok(())
}

fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
    let next: Snapshot = retroflux_state::decode(bytes)?;
    self.validate_for_loaded_content(&next)?;
    self.live = next;
    Ok(())
}
```

Check cross-component invariants and prepare derived caches **before** the
first live mutation. Commit only infallible assignments or copies. Don't let
restoring a snapshot replace loaded content, AV settings or SDK-managed RAM
and RTC. On a codec error discard the cursor and any partial output.

For a load-dependent layout, compute the size once from trusted dimensions
using checked multiplication and addition. Enforce the SDK limit (nonzero, at most
256 MiB) and return that fixed length from `state_bytes()` throughout the load.

Write a layout version first and change it whenever the state layout changes.
The frontend offers a core the states that its earlier versions saved. Only the
core can tell whether it still understands them, and it must refuse those it
doesn't before changing live memory.
Use `Reader::new(bytes)` or `Writer::new(bytes)` and call `finish()?` after the
last field, before committing anything. A borrowed block can stay in the input
through validation, then be copied once into live memory.

## Decode into a preallocated candidate

To generate a local trait with scalar and array implementations, use
`retroflux_state::state_fields!(pub(crate) Field, Error, const SIZE, save, load)`.
Use `fn size` instead of `const SIZE` for variable widths and
[`state_slice!`](../crates/retroflux-state/src/fields.rs) for preallocated
buffers. The port still defines index widths, optional fields and tags.

If a port already has an in-place field trait, `state_record!` and `state_tags!`
can implement it without converting the machine into owned `State` records.
The header names the local trait, error type, size member, write method and
read method. Both methods take the corresponding `retroflux_state` cursor by
mutable reference and return `Result<(), PortError>`. The tag adapter needs
`PortError: From<retroflux_state::Error>`.

For **constant widths**, a port can wrap the header once and keep declarations
next to private fields:

```rust
macro_rules! record {
    ($($layout:tt)*) => {
        retroflux_state::state_record!($crate::state::Field, retroflux_state::Error,
            const SIZE, save, load; $($layout)*);
    };
}
retroflux_state::state_tags!(crate::state::Field, retroflux_state::Error,
    const SIZE, save, load; Mode { Idle = 2, Active = 9 });
record!(Channel { index, mode } skip { cache, #[cfg(test)] trace });
```

For **load-dependent widths**, keep the same field order for `size()`, `put`
and `read_field`. The check sees the candidate after all listed fields have
been read. Supply the port's own error for a failed check or an unknown tag:

```rust
retroflux_state::state_record!(crate::state::Field, retroflux_sdk::CoreError,
    fn size, put, read_field;
    Track { position, mode, samples } skip { scratch }
    check |t| t.position < t.samples.len() => "invalid position".into());
retroflux_state::state_tags!(crate::state::Field, retroflux_sdk::CoreError,
    fn size, put, read_field;
    Mode { Idle = 2, Active = 9 } invalid "unknown mode".into());
```

- The record list is exhaustive by default. Skipped fields need no codec and
  keep their candidate values. Use `skip { .. }` only to opt out explicitly,
  for example on a tuple `(Mode, usize) { 0, 1 } skip { .. }`.
- Tags occupy one byte, independent of Rust discriminants. By default unknown
  codes report the enum name, byte value and absolute offset.
- The port supplies leaf implementations, including checked conversions of
  `usize` to its existing wire width (for example `u8` or `u32`). For byte
  buffers pair `w.bytes(slice)?` with `r.bytes_into(slice)?`; neither operation
  reads or writes a length. Bound runtime sizes at load time, not from input.
- The macros add no framing or cursor checks around a port's methods. Verify
  the expected total length and call `finish()` before commit. On **any**
  failure discard the candidate, even if a check failed only at the end.

See the [tested layouts](../crates/retroflux-state/tests/layout.rs) for both
trait signatures, exact bytes and rejection cases.
