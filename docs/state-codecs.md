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

For a load-dependent layout, compute `checked_size(prefix, count, width)?`
when loading, using trusted dimensions. Enforce the SDK limit (nonzero, at most
64 MiB) and return that fixed length from `state_bytes()` throughout the load.
Use `Reader::new(bytes)` or `Writer::new(bytes)` and call `finish()?` after the
last field, before committing anything. A borrowed block can stay in the input
through validation, then be copied once into live memory.
