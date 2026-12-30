# Seek inside a native replay

Use [`retroflux_test_host::seek`](../crates/retroflux-test-host/src/seek.rs)
when investigating many frames of one [recording](recordings.md) with the same trusted Rust `Emulator`.
It runs the entire route once, then restores private in-memory checkpoints to
avoid rerunning long prefixes. For a single observation, run from power-on.
This optional library doesn't change the CLI, libretro or **cold acceptance**.
Always reproduce a finding from power-on before treating it as evidence.

## Inspect several frames

Add `retroflux-test-host` and `retroflux-sdk` as dependencies. Pass the actual
loaded content bytes (or `Content::None`) and the same startup choices you
want for every query. For instance, in a native diagnostic tool:

```rust
use std::path::Path;
use retroflux_sdk::{Content, CoreError, Emulator};
use retroflux_test_host::seek::{Limits, SeekIndex};

fn inspect<E: Emulator>(route: &Path, rom: &[u8]) -> Result<(), CoreError> {
    let mut index = SeekIndex::<E>::build(
        route, Content::Bytes(rom), &[], Limits::default(),
    )?;
    let build = index.stats();
    println!("indexed {} steps, {} checkpoints, {} bytes",
             build.steps, build.checkpoints, build.retained_bytes);
    for frame in [901, 899, 900] {
        let hit = index.seek(frame)?;
        println!("{frame}: ran {}, skipped {}, first RAM byte {:?}",
                 hit.executed, hit.skipped, hit.diagnostic.system_ram.first());
    }
    Ok(())
}
```

For a firmware-dependent workload, use
`SeekIndex::<E>::build_with_firmware(route, content, options, firmware, limits)`.
Pass the same slice of (name, bytes) pairs as for a native session. The index
borrows those inputs for both the initial run and every fresh load; `build`
supplies an empty slice. As with content, the cache budget excludes these bytes.

If the machine reads wall time, pin it for the initial run and every fresh
load, including steps after a checkpoint restore:

```rust
use retroflux_sdk::{FixedClock, UnixNanos};

let clock = FixedClock(UnixNanos(1_700_000_000_000_000_000));
let mut index = SeekIndex::<E>::build_with_clock(
    route, content, options, firmware, Some(clock), limits,
)?;
```

`None`, `build` and `build_with_firmware` use system time. The fixed clock
never advances; the machine's RTC bytes are still captured and restored.

Frames are **one-based**: the result for 901 shows the machine **after**
input 901. `Diagnostic` owns the input, final AV mode and step status,
snapshots of system RAM, video RAM, save RAM and RTC, and a local output digest.
An empty snapshot means the machine exposes no bytes there. No live core,
mutable timeline or checkpoint payload leaves the index.

Every query creates a fresh native load. It chooses the nearest checkpoint
**strictly before** the target so even a boundary query tests real playback.
Without one it runs from power-on. For an effective interval of 120, seeking
901 restores after 840 and runs 61 steps. Seeking 840 restores after 720 and
runs 120. Over a batch compare `sum(frame)` for cold replays with
`build.steps + sum(hit.executed)` for indexed queries. The difference can be
negative. Counts measure emulated steps, not wall time: loading, snapshot
copies, hashing and validation also cost time.

For an instrumented machine, `index.observe(first, last, &mut sink)`
selects a checkpoint strictly before `first` and emits observations only for
that inclusive window. The returned diagnostic describes `last`. Discard
**all** emitted events on error; verification happens after each step.
See the [timeline API](timelines.md) for capturing mapped accesses.

## Identity and limits

- `build` checks the whole recording and its content ID, then rechecks the
  logical checksum over the actual inputs it plays. It retains all four
  players' exact digital and analog snapshots. Changing or removing the file
  after construction doesn't change the index. `stats().checksum` identifies
  the logical recording, **not** the machine or options.
- The emulator type, borrowed immutable content and startup choices are fixed
  at construction. The index starts with the machine's power-on battery and
  clock, not a user's files. Drop and rebuild it for a different core, ROM,
  configuration, recording or external environment. Nothing is persisted or
  imported. Use only deterministic, trusted cores with stable external inputs.
- `Limits` defaults to a 128 MiB cache and a minimum spacing of 120 steps.
  The budget includes the per-step inputs and two BLAKE3 digests (104 bytes
  together), checkpoint records, serialized states, save RAM and RTC. It
  excludes allocator overhead, the live core, borrowed content, temporary
  work buffers and returned diagnostics. If necessary the index increases
  spacing uniformly. Construction fails if the timeline or even one requested
  checkpoint won't fit. A route no longer than the interval has no checkpoints;
  reduce `interval` for short routes. Zero spacing is invalid.

## What validation covers

Each query loads a new machine, so `build` rejects `StatePortability::SameSession`
before replay, even for routes too short to need a checkpoint. Each load has
its own memory map. For system and video RAM, validation and diagnostics prefer
[live memory](sdk-memory.md) and fall back to the corresponding borrowed slice
when no live region is declared. Validation hashes live cells in chunks. Only
the requested diagnostic needs full RAM snapshots; the index retains no live
memory handles between loads.

The native host consumes all audio, accepts valid AV configurations, declines
notifications and never advertises video repeat. It has no device queue,
previous image or other presentation state to restore. Native restores cannot
change the loaded AV mode, so construction rejects a checkpoint in a different
mode. Zero-sized states, capture failures and shutdown before the end of the
recording also fail construction.

A seek restores save RAM and RTC, then the machine via `SaveState`. It checks
byte-for-byte recapture and the original observable machine digest. It then
checks **every** replayed step through the target against the original run:
AV, region, shutdown, exposed RAM, RTC, and the ordered video, audio, AV and
message callbacks. This catches, for example, an omitted audio phase that
survives a state round trip but changes a later sample. Output digests include
submission boundaries and native pixel layout; they're local diagnostics,
not portable golden hashes. A load, restore, step or comparison failure returns
no diagnostic and invalidates the index. Drop it and investigate from power-on.
An out-of-range request simply returns an error; there's no neutral tail.

Agreement establishes only the observations through the requested frame. It
can't prove hidden state, unobserved memory or future playback is identical.
That's why a seek doesn't hand back a session for unchecked continuation.
