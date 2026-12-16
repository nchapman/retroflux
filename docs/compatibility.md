# Compatibility status

**Headless execution verified on macOS ARM64** with exported Pulse, an independent
diagnostic core and the pinned Gambatte binary. The [candidate matrix](../PLAN.md#candidate-real-core-matrix)
is a list of targets, not a support claim.

## Gambatte (Game Boy and Game Boy Color)

Gambatte is the first real-core target for the phase 1 `info` command. On macOS
ARM64, run `mise run gambatte:fetch` to download the [official nightly](https://buildbot.libretro.com/nightly/apple/osx/arm64/latest/gambatte_libretro.dylib.zip)
to `target/compatibility/gambatte/gambatte_libretro.dylib`. The task reuses a
matching local copy. It checks the extracted SHA-256, architecture and signature
before installing a download. It never executes the core or runs during `mise run check`.

A standalone probe using the [public header](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro.h)
queried `retro_api_version` and `retro_get_system_info` without initialization
or content. Retroflux's `info` command matched all of these observations
on the same build. To repeat the check, run `mise run gambatte:check`. It
runs the fetch and hash check first, then executes native code in a fresh
CLI process. No ROM or firmware is needed.

| Field | Observed value |
| --- | --- |
| Buildbot nightly | 2026-12-15, macOS ARM64 |
| Extracted dylib SHA-256 | `89cb74e747d7e6a13aaa4fe5e08af46227a3543348282358449b1e58de0bd1b7` |
| Name and version | `Gambatte` / `v0.5.0-netlink c29be25` |
| API version | `1` |
| Extensions | `gb\|gbc\|dmg` |
| `need_fullpath` / `block_extract` | `false` / `false` |

The nightly URL moves. If the hash changes, the task fails without replacing
the local file. To adopt a new build, review the artifact from the official
server separately, verify its provenance and metadata, then update both the
`mise.toml` pin and this table. The signature is ad hoc, not proof of publisher
identity. Gameplay testing requires a separate, legally distributable test ROM.

### Headless smoke test

In Phase 2, Retroflux 0.1.0 ran the pinned build with four local single-game
Game Boy ZIPs, default legacy options, no firmware and neutral inputs. Each
fresh process completed 600 steps and 600 video presentations at 160×144,
about 59.73 fps and 32,768 Hz, receiving over 329,000 stereo frames. Rumble
was unavailable. These were execution checks, not pixel-accuracy comparisons
or tests of save persistence. No content is included. To repeat with your own
lawful test file, run `mise run gambatte:check` and follow the [CLI example](../README.md#inspect-a-core).

### Windowed smoke test

On macOS ARM64 the same pinned build completed 300 windowed steps with one
local Game Boy ZIP, `--integer-scale`, neutral inputs and no firmware. It
submitted 300 frames at 160×144 and 164,757 stereo frames. This checks the
windowed path, not game controls, audio playback or game-specific pixel accuracy.

## Phase 2: Local checks

- `mise run pulse:check` builds the [Pulse cdylib](../cores/pulse-libretro) and
  [compares](../apps/retroflux/tests/pulse.rs) AV settings, every frame and ordered
  stereo samples with native Pulse, including direction changes and a reset.
- `mise exec -- cargo test --locked -p retroflux --test diagnostic` builds the
  [independent Rust core](../tests/test-core) with handwritten ABI declarations,
  no SDK, exporter or generated bindings. A [C host](../tests/test-core/smoke.c)
  checks the exports against the pinned header. The [scenarios](../apps/retroflux/tests/diagnostic.rs)
  run in fresh processes and check callback results, startup failures, shutdown,
  malformed buffers, callback thread and panic handling, and teardown order.

- `mise exec -- cargo test --locked -p retroflux --test observations` checks
  [diagnostic traces](../apps/retroflux/tests/observations.rs) across fresh
  CLI processes, including ZIP content in memory and full-path modes.

These run during `mise run check` without external downloads or RetroArch once
Cargo dependencies are available. The C host requires a C11 compiler (`CC`,
default `cc` or `cl` in an MSVC developer shell). It also acts as a limited
frontend: early metadata inspection, missing or relocated directory strings,
unsupported options, partial audio consumption, and declined AV changes and
shutdown. It checks that reset and state restoration affect subsequent output.

### Diagnostic scenarios and traces

Use **only** the following `RETROFLUX_SCENARIO` values with an external frontend.
Each selects the [observation code](../tests/test-core/src/observe.rs) in the
same diagnostic binary. Use one synchronous session per process.

| Scenario | Content | Expected load |
| --- | --- | --- |
| `observe` (default) | None | Accept if the frontend supports no-content execution |
| `observe-memory` | Nonempty `.diag` file | Accept memory buffer |
| `observe-path` | Same `.diag` file | Accept full path |
| `observe-reject` | None | Return false; no unload |

All other scenarios are **Retroflux-only**. This includes assertion-based
regressions like `play`, `memory`, `path` and `xrgb`, startup and teardown
probes, and deliberate faults such as malformed pitches, off-thread calls,
unnegotiated repeats and host panics. They may abort the process. The strict
fixtures also write local directory names when tracing is enabled.

Example local capture on macOS (use the platform library suffix elsewhere):

```sh
mise run build
out=$(mktemp -d target/diagnostic.XXXXXX)
RETROFLUX_SCENARIO=observe RETROFLUX_TRACE="$PWD/$out/events" \
  target/debug/retroflux run --headless --frames 4 \
  --core target/debug/libretroflux_test_core.dylib \
  --system-dir "$out/system" --save-dir "$out/save"
```

Use a fresh, writable trace path for each process. Version 1 appends one UTF-8
line per event: an event name followed by zero or more space-separated
`key=value` fields. Line order is significant; registration and metadata
queries can precede the `scenario` event. Directory values are `null` or
zero-based IDs assigned to distinct byte strings in order of first appearance,
not paths or pointer addresses. Compare role, availability and stability
within a run, not numeric IDs across frontends. An `accepted` field records
the callback return; ignore output fields on rejection. Audio counts are
stereo frames, video pitch is in bytes, and input coordinates are ABI numbers.

The fixture requests RGB565 (fallback 0RGB1555), polls once per frame, queries
analog and joypad input and submits two stereo frames. Frame 1 attempts a
negotiated duplicate; frame 2 requests geometry and AV changes, then shutdown.
Always impose a separate frame budget: shutdown may be declined. In these
scenarios the loaded core can save and restore a four-byte little-endian
frame counter (0–3). Restoring forces a fresh video submission. The C host
exercises these exports independently of Retroflux's save-state slots.

## Phase 3: RetroArch oracle

All [six v1 scenarios](../tests/compatibility/README.md) passed on macOS ARM64.
This is an opt-in check of two fixtures against one release, **not** a general
compatibility claim. No RetroArch installation, source or instrumentation is used.

```sh
mise run oracle:capture  # downloads and executes the pinned release
mise run oracle:compare  # checks the latest complete capture, without launching it
```

`mise run oracle:fetch` alone stages the [official universal Metal DMG](https://buildbot.libretro.com/stable/1.22.2/apple/osx/universal/RetroArch_Metal.dmg)
(about 222 MiB) under `target/oracle`. The [fetch script](../tools/oracle/fetch.sh)
checks the image before mounting it read-only, copies the app locally and
verifies its executable hash, architecture and code signature. A cached bundle
must pass verification too. A pin mismatch fails without replacing the app.

| Reference | Verified value |
| --- | --- |
| `--version` | `1.22.2 (Git 69a4f0ea) Nov 20 2025` |
| Signing identity | Developer ID Application: Daniel De Matteis (`UK699V5ZS8`) |
| DMG SHA-256 | `81b79121ba26d539064ae13b4d0419a120c3d165afbe656cf5f5412b15fdb434` |
| Universal executable SHA-256 | `ed90b54434a2899de0ddbfed59f335255fb462c8691bd970a1a761ebb5656d65` |

The [runner](../tools/oracle/src/main.rs) builds the diagnostic and exported
Pulse once in a separate target directory. Pulse tracing is compiled only with
its `oracle` feature. Both frontends use the same copies for every scenario.
Each process gets an empty inherited environment, private home, config, temp,
system, save and state directories and a 20-second deadline. The reference
uses public `--config`, `-L` and `--max-frames` options with a [null-driver
configuration](../tests/compatibility/retroarch.cfg); Retroflux uses `run
--headless --frames`. This isolates settings, not native code or OS services.

The capture ID in `target/oracle/latest` is updated only after all runs finish.
Each `target/oracle/<id>/` contains a manifest, copies of the local builds,
versions, per-run config, generated inputs, exit codes, logs and fixture events.
Comparison verifies these builds, inputs, settings, statuses and event hashes
before evaluating the [scenario rules and reviewed differences](../tests/compatibility/README.md).
Keep those local directories private. Delete old captures to reclaim space.
`mise exec -- cargo test --locked -p retroflux-oracle` tests the checker and
watchdog offline. Use `mise run pulse:check` separately for pixel and sample parity.

## Phase 4: Windowed video

`mise run video:check` requires a desktop session and GPU. It reads back a
known pattern from linear and sRGB render targets to check channel values,
orientation, nearest scaling and black bars. Then it opens local Pulse and
diagnostic windows in separate processes. Pulse stops at the step budget;
the diagnostic changes geometry and timing, repeats a frame, then requests
shutdown. No external content or RetroArch is needed. Ordinary `mise run check`
tests conversion, viewport calculations and pacing without opening a window.

## Phase 5: Controls

The offline [input tests](../crates/retroflux-input/src/live.rs) check port and
axis identity, polling, focus changes, release and replay. The [desktop binding
tests](../apps/retroflux/src/controls/tests.rs) check defaults and CLI overrides.
An [integration test](../apps/retroflux/tests/physical.rs) sends mapped keys and
simulated pad samples through the exported Pulse core and checks the returned pixels.
To check a physical device, run [Pulse in a window](../README.md#controls).
Hold Z or the bottom face button to reverse the bar, then release, switch focus
or unplug the pad. Check that the bar resumes moving right when no other source
holds B. Use the D-pad for Game Boy directions.

Two local 900-step runs of the pinned Gambatte build on macOS ARM64 used the
same Game Boy ZIP. Both produced matching frame hashes at step 600. Injecting a
mapped Enter press (Start) for steps 601–610 changed the frame by step 606;
the neutral run's frame stayed unchanged at steps 606, 661 and 900. This
exercises the mapping and real core callbacks, not OS key delivery or a physical
controller. No third-party content or captured frames are included.

## Phase 6: Audio and timing

`mise run check` includes [stereo signal and alias rejection tests](../crates/retroflux-audio/src/resample.rs),
[simulated output](../crates/retroflux-audio/src/device/tests.rs) and an
[hour of simulated time](../crates/retroflux-runtime/src/drift.rs) per core
cadence (59.7275, 59.94 and 50 Hz). The long runs model frame counts, scheduling
jitter, variable callback sizes and device drift without doing DSP. They verify
bounded occupancy, mean correction and native step deadlines. The short tests
exercise actual conversion, clipping, mode changes, overflow and re-priming.
A [closed-loop simulation](../apps/retroflux/src/sound/tests.rs) drives the
same host, converter and callback as windowed playback, with a fast device
clock, an in-step sample-rate change, a stall and eventual device loss.
`mise run audio:bench` measures release-mode stereo throughput without a device.

`mise run audio:check` opens a window and plays 180 steps of exported Pulse
at zero gain. It checks the source budget and that a real device callback
consumed converted frames. It does not verify analog output or measure
end-to-end latency. For a listening check, run Pulse at low volume with
stereo speakers or headphones. Expect a steady 480 Hz square wave. The
channels have opposite polarity, so Pulse cancels on a mono downmix.

On macOS ARM64 a 44.1 kHz output played both Pulse (48 kHz, 600 steps,
25% gain, 64 ms target) and the pinned Gambatte core (32,768 Hz, 900 steps,
20% gain, 32 ms target). Both were audible and reported zero queue underruns,
drops and device xruns. Three 1,800-step release Gambatte runs at 32, 48 and
64 ms also had zero underruns. An earlier 3,600-step debug run at 32 ms saw
four queue underruns and two clock resyncs, with 68 ms worst lateness.
These are local observations, not a latency guarantee.

## Display-independent playback

The [blocked-display test](../apps/retroflux/src/windowed/tests.rs) holds the
first Pulse upload while the playback worker consumes a focus change and
completes the remaining steps and audio submissions. The
[handoff tests](../crates/retroflux-video/src/software/channel/tests.rs)
also cover skipped frames, geometry-only updates and pixel storage reuse.
Run `cargo test --locked -p retroflux-video --no-default-features` to test
without a GPU backend and `mise run video:bench` for conversion and handoff
throughput. `mise run video:check` exercises real window completion and an
error on the first core step, including teardown.

A separate macOS ARM64 probe held the first frame inside the native draw
handler until the worker finished 180 native Pulse steps. During the 2.995 s
blocked draw, Pulse produced 144,000 source stereo frames. The 44.1 kHz device
at zero gain consumed 130,560 converted frames with zero underruns, drops or
device xruns. A release run of the pinned Gambatte build completed 1,800 steps
and 1,796 presents with no resyncs or audio underruns. Neither measurement
implies that a blocked UI can process keyboard events during a draw.

## Phase 7a: Save RAM

The [CLI tests](../apps/retroflux/tests/saves.rs) use a diagnostic four-byte
region and separate processes to verify load before the first step, saving
on budget completion or shutdown, ZIP identity, opt-out, and preservation
after step, size and teardown failures. `mise run video:check` also repeats
the round trip through the windowed host. The [storage tests](../crates/retroflux-runtime/src/save/tests.rs)
exercise competing writers, external edits and invalid destinations.

On macOS ARM64, the pinned Gambatte build exposed 8,192 bytes of save RAM
for one local game. Two 300-step release runs in a temporary save directory
left byte-identical saves. In a separate probe, a marker inserted into a
disposable save survived one step in a fresh process. This checks transfer,
not the game's own save menu, RTC or long-term progress.

## Phase 7b: Save states

[Slot integration tests](../apps/retroflux/tests/states.rs) resume the diagnostic
frame counter across processes, branch to another slot, and check the resulting
shutdown step and audio count. They also cover rejected transfers, size changes,
and single-session restrictions. Only the `observe*` scenarios are for the
external oracle. `mise run video:check` checks cross-mode restoration.

On macOS ARM64 with the pinned Gambatte build, one local game, neutral input
and `--no-save-ram`, the state after 300 steps, a fresh process restore and
300 further steps was byte-identical to the state after 600 uninterrupted steps.
Each file was 18,814 bytes including the header. The two runs differed by one
source stereo frame in aggregate; the state comparison does not imply identical
audio across restarts or general determinism.

## Phase 7c: Core options

The [CLI tests](../apps/retroflux/tests/options.rs) trace legacy, v1 and v2
selections at registration, initialization and playback. They check persistent
overrides, reset, malformed settings, core-driven changes and notification
consumption. The `options-*` fixtures are Retroflux-only.

With the pinned Gambatte library and a local game on macOS ARM64,
`--set-option gambatte_audio_resampler=cc` changed the core-reported source
rate from 32,768 to 65,536 Hz. A fresh process retained 65,536 Hz and
`--reset-options` restored 32,768 Hz. All four 60-step runs reported the same
native frame rate. This tests a core setting, not a change to the output device.

## Phase 7d: SDK and export parity

`mise run pulse:check` compares native and exported Pulse with the same input
script, including a stride change between frames, capture, restore, and battery
counter wraparound. A separate CLI test starts three fresh processes with a
one-byte content file: stride 2 produces a snapshot at column 11, and restoring
it advances to 13 while the battery records all six frames across sessions.
The independent diagnostic library and C ABI checks remain separate.

## Recording a result

Include host OS and architecture, frontend version and configuration, core build
and hash, scenario or lawful content hash, required firmware, options, frame
budget, expected assertions, deviations and observed result. Keep raw local
artifacts under `target/`. Never commit proprietary ROMs, firmware, or personal
paths. Run only trusted native binaries; the frontend is not a sandbox.
