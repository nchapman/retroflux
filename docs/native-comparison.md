# Compare two native emulators

Use `retroflux-compare` in a Rust test or porting tool to find the first
divergent step of a [recording](recordings.md). Unlike [Lab diff](diff.md),
this runs **trusted** SDK emulators in the same process. It needs no libretro
export, window, device, save directory or child process. There is no sandbox,
timeout or protection against a core that panics or corrupts shared state.

To test the ABI of one core instead, [compare its native and exported sessions](#test-a-native-core-against-its-export).

Add `retroflux-compare`, `retroflux-recording` and `retroflux-sdk` as workspace
dependencies of the caller. With `A` as the reference and `B` as the candidate:

```rust
use std::path::Path;
use retroflux_compare::{Channel, Comparison, compare};
use retroflux_recording::Replay;
use retroflux_sdk::{Content, Emulator};

fn check_route<A: Emulator, B: Emulator>(
    route: &Path,
    rom: &[u8],
) -> Result<Comparison, retroflux_compare::Error> {
    let replay = Replay::open(route)?;
    let channels = [Channel::Video, Channel::Audio, Channel::Av];
    let result = compare::<A, B>(replay, Content::Bytes(rom), &channels, &[], &[])?;
    if !result.matched() {
        eprintln!("first difference at step {}", result.frame);
        if result.reference_shutdown != result.candidate_shutdown {
            eprintln!("shutdown: {} vs {}", result.reference_shutdown, result.candidate_shutdown);
        }
        for diff in &result.differences {
            eprintln!("{:?}: {}", diff.channel, diff.detail);
        }
    }
    Ok(result)
}
```

Pass a **freshly opened, unread** `Replay`. Opening verifies the recording;
`compare` checks its content identity before either load. Native sessions can't
apply libretro controller pins, so comparison rejects `--single-pad` recordings.
Supply the uncompressed bytes, or `Content::None` for a no-content machine
(distinct from an empty file). The function constructs both `NativeSession`s
itself because an already-loaded session does not expose the identity of its
content. The last two arguments are separate reference and candidate option
overrides such as
`&[("pulse_stride", "2")]`; `&[]` selects SDK defaults. The same emulator type
may be used twice. The comparison neither restores nor persists user saves.

## Choose the clock before comparing

`Channel::Rtc` observes persistent bytes. It doesn't set the time. Neither
`compare` nor `compare_with_firmware` injects a [session clock](time.md).
If a core asks for wall time, even two loads of the same core can see
different seconds. Omitting `Rtc` doesn't prevent a guest clock read from
changing RAM, video or audio.

Pass deterministic startup options on **both** sides when supported.
For example, use `&[("retroflux_gb_rtc", "Emulated")]` for GB. That clock
advances with the machine; it isn't a frozen timestamp. On Retroflux Neo
Geo, `retroflux_ng_clock=verification` starts the calendar on June 1, 2018
to match the [patched FBNeo reference](https://github.com/nchapman/retroflux-ng/blob/37254d0fe549c69fe2868aa869aa3e52787a894a/docs/reference.md#private-verification-build).
It doesn't configure FBNeo. The Neo Geo core exposes no RTC memory region
to compare.

To test elapsed time across a power-off, load the native session yourself
with `Load::clock` and restore the saved RTC bytes before stepping. Don't
assume that a native clock override also reaches an exported core.

## Supply firmware per side

`compare` supplies no firmware. For cores that [declare firmware](authoring-patterns.md#load-firmware-separately-from-game-content),
append two slices of `(filename, bytes)` to the same arguments, reference first.
For example, if only `A` needs `boot.bin` and `boot` is a borrowed `&[u8]`:

```rust
let result = retroflux_compare::compare_with_firmware::<A, B>(
    replay, Content::Bytes(rom), &channels, &[], &[],
    &[("boot.bin", boot)], &[],
)?;
```

Neither side inherits the other's files. Pass the same slice twice to share
inputs. Each SDK load checks exact names and sizes against its own declarations.
Optional files may be absent. Missing required files, undeclared or duplicate
names and wrong sizes are `Error::Machine` at frame 0 on the offending side,
not differences. Validation errors don't dump the supplied bytes. There is no
file lookup, and the recording's content check doesn't authenticate firmware;
pin revisions separately and keep private files out of Git.

## Boundaries and results

- **Frame 0** observes the loaded AV mode and power-on memory, with neutral
  input, before either session steps. Thereafter each step consumes exactly
  one `Frame`, shared across both machines, including four players and both
  sticks. `Comparison.input` is that full frame, not just player one's mask.
- Choose at least one channel with no duplicates. `Video` compares presentation
  count, dimensions and the last visible RGBA image, ignoring padding, packing
  and unused bits. A repeat counts; a skipped presentation does not. `Audio`
  compares signed stereo samples in order within the step regardless of batching.
  `Av` compares complete current geometry and rates. These use the same capture
  and detail code as Lab.
- Select `Channel::Rumble` to accept `FrameContext::set_rumble` on ports 0–3.
  Otherwise the host declines motor writes, as does export parity. No physical
  devices are used. As in [Lab](diff.md), motors start at zero and hold the
  last raw strength until changed. A pulse that ends at the previous level
  within a step doesn't differ. `Difference.rumble` reports the first unequal
  motor in port order (weak before strong) and both `u16` strengths. Native
  cores need no interface handshake: a core that never writes stays silent.
- `System`, `Vram`, `Save` and `Rtc` compare raw system RAM, video RAM, battery
  and clock bytes respectively. Select only comparable layouts. A missing,
  empty, oversized (over 16 MiB) or changing-size view on either side is an
  error, even if both lack it or another channel already differs. Different
  **stable** lengths across sides are a difference. `Difference.byte` holds
  the first unequal offset and values when present; a length-only difference
  has no unequal byte. Offsets, pixel coordinates and sample indices start at 0.
- Comparison stops at the first differing boundary, either shutdown, or replay
  end. `differences` lists every selected mismatch there in selection order.
  Use `matched()`, not just `differences.is_empty()`: one-sided shutdown is a
  mismatch even with identical channels. Simultaneous early shutdown with equal
  channels matches **through that boundary only**. To require a complete run,
  keep `replay.frames()` before the call and check `result.frame` against it.
- Invalid requests, recording failures, failed SDK calls and invalid captures
  return `Err`, never a match or divergence. Machine and memory errors identify
  the side and frame. Reports contain no recording or content paths; treat
  emulator-supplied error text and recorded inputs as potentially sensitive.

## Test a native core against its export

Use `retroflux_compare::parity::Parity` as a **test dependency** to check that
input, output and state survive the export boundary. This tests the adapter,
not emulation accuracy. No recording is required. For a runnable, ROM-free
example see the [Pulse test](../apps/retroflux/tests/pulse.rs):

```sh
cargo test --locked -p retroflux --test pulse exported_pulse_matches_native_frame_by_frame
```

If the export sets [video bounds or a nominal viewport](../CORE_SDK.md#export-variable-video-geometry),
pass the **same unscaled** `retroflux_sdk::VideoGeometry` to
`Parity::start_with_geometry(native, geometry, start)`. This applies the declared
bounds and base axes only to native AV negotiation. The export must report the
expected base, timing and aspect ratio. The actual frame dimensions, pixels and
presentation counts must still match. `Parity::start` expects exact geometry.

The harness pairs a fresh SDK `NativeSession` with any `retroflux_core::Session`
that configures AV on the supplied host at startup. It never loads a library.
The caller must open **only a trusted build**, respect the loader's one-core
per process rule, keep temporary directories alive, and supply the same
content, options and firmware on both sides. Unlike `compare`, this API cannot
verify their identity. For example, given an already opened `LibretroCore`, a
probe exposing system RAM, battery and deterministic save states can use:

```rust
use std::path::Path;
use retroflux_compare::{Channel, parity::{Frame, Parity, buttons}};
use retroflux_libretro::{Directories, LibretroCore, LibretroSession, MemoryRegion};
use retroflux_sdk::{Button, Content, CoreError, Emulator, NativeSession};

fn check_export<E: Emulator>(
    core: LibretroCore, probe: &Path, dirs: Directories,
) -> Result<(), CoreError> {
    let native = NativeSession::<E>::load(Content::Bytes(&std::fs::read(probe)?))?;
    let mut pair = Parity::start(native, |host| core.start(host, Some(probe), dirs))?;
    pair.battery()?; // compare power-on values
    pair.step(buttons(&[(0, Button::A), (1, Button::Start)]))?;
    pair.memory(Channel::System, |s, h| s.read_memory(h, MemoryRegion::SystemRam))?;
    let checkpoint = pair.checkpoint()?;
    pair.step(Frame::default())?;
    let live = pair.battery()?;
    pair.restore(&checkpoint)?;
    assert_eq!(pair.battery()?, live); // machine state must not rewind the battery
    pair.step(Frame::default())?;
    pair.reset(LibretroSession::reset)?;
    pair.step(Frame::default())?;
    pair.close(LibretroSession::close)?;
    Ok(())
}
```

- `step` gives each side an independent copy of one four-player `Frame`. It
  requires both to continue. Load, step, reset and restore compare normalized
  video, audio and current AV exactly, in that order, as [above](#boundaries-and-results).
  A match can include two skipped presentations or two empty audio batches.
  Use the returned export `Output` to require specific pixels, sample counts or
  AV configuration counts. `pair.native` and `pair.export` allow direct option
  changes and probe-specific assertions.
- Memory checks are explicit: call `memory` at each boundary you care about,
  pairing `System`, `Vram`, `Save` or `Rtc` with the corresponding export read.
  Both views must be nonempty and at most 16 MiB. `battery()` uses `SaveRam`
  directly; `restore_battery(bytes)` installs the same host bytes on both sides
  and checks readback. Use `rtc()` and `restore_rtc(bytes)` for the live clock
  image. Check that restoring a checkpoint leaves a newer image intact
  **before** reinstalling an earlier image to test exact continuation.
  Omit these calls on machines without those regions.
- For atomic cores, `rejects_corruption(corrupt, rejected, input)` takes a
  format-aware byte edit and a predicate recognizing the export's decoder
  refusal. It checks both refusals, state and persistent bytes, then compares
  continuation with an uninterrupted control. This counts two inputs and
  advances the machines by one step. Don't assume arbitrary imports are atomic.
- `checkpoint()` compares both `SaveState` images byte for byte and keeps one
  copy. `restore()` sends those identical bytes through both restore paths,
  not a battery or clock snapshot. To check exact continuation, also restore
  any required host state. Use only compatible checkpoints from this pair.
- Propagate the first `parity::Error` and stop. `Divergence` includes the frame
  and `Difference` (native is reference); `State` reports the first differing
  offset and lengths. `Shutdown` identifies both step results and `Machine`
  identifies the side and operation. Frame 0 is load. `pair.frame()` counts
  inputs across resets and restores, not the machine's internal time.
