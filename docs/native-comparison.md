# Compare two native emulators

Use `retroflux-compare` in a Rust test or porting tool to find the first
divergent step of a [recording](recordings.md). Unlike [Lab diff](diff.md),
this runs **trusted** SDK emulators in the same process. It needs no libretro
export, window, device, save directory or child process. There is no sandbox,
timeout or protection against a core that panics or corrupts shared state.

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
`compare` checks its content identity before either load. Supply the actual
uncompressed bytes, or `Content::None` for a no-content machine (distinct from
an empty file). The function constructs both `NativeSession`s itself because
an already-loaded session does not expose the identity of its content. The last
two arguments are separate reference and candidate option overrides such as
`&[("pulse_stride", "2")]`; `&[]` selects SDK defaults. The same emulator type
may be used twice. The comparison neither restores nor persists user saves.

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
  keep `replay.frames` before the call and check `result.frame` against it.
- Invalid requests, recording failures, failed SDK calls and invalid captures
  return `Err`, never a match or divergence. Machine and memory errors identify
  the side and frame. Reports contain no recording or content paths; treat
  emulator-supplied error text and recorded inputs as potentially sensitive.
