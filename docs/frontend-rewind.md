# P9: bounded interactive rewind

**Decision: keep rewind unavailable.** A short history works for a cooperative
core, and the existing audio flush is suitable. But a successful state probe
can still lead to a terminal failure during ordinary play. Even a successful
restore can roll back just one battery region and the next checkpoint will
persist it. Don't start capturing automatically or offer a rewind binding on
any host. This evaluation adds tests, not a playback feature.

## Seek answers a different question

[Seek](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/seeking.md) asks what happened at a recorded step. `SeekIndex` runs a
whole trusted native recording first, budgets inputs and observations as well
as checkpoints, then starts a fresh session for a query. It restores historical
SRAM, RTC and state, replays through the target and checks the result. It
returns a diagnostic, not a running game. The [seek tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-test-host/src/seek/tests.rs)
reject a budget one byte short of a checkpoint; the exact budget fits one,
skipping five of ten steps on the last query.

Interactive rewind would move the **current** session backwards, discard the
abandoned future on release and accept new input. There is no immutable route
or independent replay oracle. Neither the native SDK's `SaveState` implementation
nor Lab verification provides that control. Desktop, handheld (including Miyoo)
and Android use the shared [worker](../crates/retroflux-frontend/src/playback/worker.rs).
Its libretro load path invalidates old video; restoring bytes alone doesn't
supply a picture. A hidden step to get one can also change memory.

## Live libretro evidence

The [release probe](../crates/retroflux-frontend/tests/rewind.rs) loads the
workspace diagnostic cdylib in ten isolated processes. It uses the real
[loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs), not a mock
serializer or a seek index.

- **Budget.** Four successive four-byte captures into two fixed slots evicted
  boundaries 0 and 1. Restoring 3 then 2 returned the expected bytes without
  replay. The eight retained bytes plus the capture vector's capacity peaked
  at **12 payload bytes**. The variable-size fixture grew from four to eight:
  the same slots plus that capture would need 16, already over budget before
  the caller could reject it. The loader checks a 256 MiB per-state ceiling,
  not a caller's remaining allowance. This measures payload capacity, not RSS,
  allocator overhead, metadata, pictures or core scratch. Even without those
  costs, a hypothetical 32 MiB budget with 1 MiB full states and one capture
  in flight holds 31 past frames, about half a second at 60 Hz.
- **Cost.** On macOS arm64, 10,000 consecutive capture/restore pairs at the
  same four-byte boundary took 8.28 ms total in one local release run. No
  stepping, display, device or file I/O was timed. This measures a tiny
  diagnostic fixture, not a gameplay frame budget or handheld performance.
- **Availability.** Zero bytes, 256 MiB + 1 and the single-session quirk all
  returned false from `supports_states`; the next step continued. The last
  case reflects the current *persistent* API, not a libretro prohibition on
  in-session rewind. Conversely, three positive probes led to rejected
  capture, rejected restore, or rejection of the older four-byte state after
  growth. Each returned `SaveState` and left the session usable. A failed
  restore can already have mutated memory: restore a good state or reset
  before continuing or saving.

### A matching state is not a matching save

The probe captured boundary 1, advanced to 2, checkpointed both regions with
`SaveFile::autosave`, then restored 1. Recapturing matched the old state in
**all three** cases. Disk still held `(2, 44)` immediately after restore.
The next ordinary checkpoint published these live values to temporary files:

| Fixture | SRAM byte 0 | RTC byte 0 |
| --- | ---: | ---: |
| `state-context` | 2 | 44 |
| `state-context-rollback` | 1 | 44 |
| `state-context-rtc-rollback` | 2 | 43 |

An external-write conflict check cannot detect this: the files hadn't changed.
The native [conformance check](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-test-host/tests/conformance.rs)
for restoring with newer host storage passed, but doesn't certify external
cores. The [checkpoint tests](frontend-checkpoints.md) cover writer ordering,
not the meaning of a restored image. Before enabling rewind, require evidence
that newer host storage survives, drain earlier writes, suppress publication
while browsing history and verify the chosen branch before checkpoint or exit.
Don't silently substitute seek's historical battery policy.

### Audio discontinuity

The worker uses `Sound::pause` for a successful load, not the machine-reset
`soft_reset` that also reopens startup silence handling. In the [audio tests](../crates/retroflux-audio/src/sound/tests.rs),
8 and 48 kHz simulated devices resumed with opposite-polarity samples before
the callback saw the flush. Pressure cleared, correction returned to zero,
the 5 ms tail came from the last rendered sample and fresh output matched a
clean converter after applying the fade. A stale callback didn't rearm waits
on a later timeline. Use this flush and silence during any future backwards
navigation, not queued forward audio. These are real queue/converter tests,
not measurements of physical devices or a running rewind UI.

## Reference and reproduction

The libretro [serialization contract](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/include/libretro.h#L7696-L7720)
and [quirks](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/include/libretro.h#L3440-L3464)
don't prescribe a history or audio policy. RetroArch 1.22.2
[checks rewind in the run loop](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L6437-L6465),
[allocates two raw blocks in addition to the compressed ring and evicts old deltas](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/state_manager.c#L378-L537),
[checks core support](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/state_manager.c#L563-L611)
and [pops states, switches audio callbacks and samples at a configurable interval](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/state_manager.c#L702-L809).
This is a source comparison, not paired runtime parity. Compression alone
wouldn't fix the capture bound, terminal errors or persistence hazards.

Targeted release runs (all passed):

```sh
export CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_BUILD_JOBS=2
cargo test --locked --release -p retroflux-frontend --no-default-features --features playback --test rewind -- --nocapture
cargo test --locked --release -p retroflux-frontend --no-default-features --features playback --lib playback::worker::saves::tests
cargo test --locked --release -p retroflux-audio --no-default-features --features playback --lib sound::tests::rapid_pause_releases_pressure_and_ramps_only_fresh_audio
cargo test --locked --release -p retroflux-audio --no-default-features --features playback --lib sound::tests::a_callback_on_an_earlier_timeline
# In the Retroflux SDK checkout:
cargo test --locked --release -p retroflux-test-host --test conformance rewind_keeps_newer_host_storage_and_replays_from_the_old_boundary
cargo test --locked --release -p retroflux-test-host --lib seek::
```
