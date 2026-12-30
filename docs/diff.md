# Find the first frame that differs

`retroflux-lab diff` runs two **trusted software libretro cores** in separate
headless processes on Unix (tested on macOS ARM64). Use an exported Rust core
on either side. A worker is not a sandbox. Each gets fresh temporary save and
system directories, no frontend restore or persistence, default core options
unless overridden, no device output, and reference-interval frame timing.

To stage firmware on both sides, repeat `--firmware NAME=FILE` for each
trusted file, e.g. `--firmware "gba_bios.bin=$BIOS"`. Lab prints each
filename, size and BLAKE3 digest, not its source path. No other files from
the source directory are copied. To enforce an expected digest on replay,
[pin firmware in a suite](suites.md#pin-firmware).

## Establish port parity

For a [new port](design.md#match-the-oracle-first), the reference is the
upstream **emulator**. The [RetroArch oracle](compatibility.md#phase-3-retroarch-oracle)
tests a different question: how two frontends host the same core.

1. Pin the upstream revision, build and chosen configuration. Record the
   model and effective option values, including relevant defaults. An
   [input recording](recordings.md) doesn't store them. Use `--reference-option` for
   upstream overrides; a port that implements the selected behavior directly
   needs no corresponding `--candidate-option`. Record content hashes, inputs
   and step budgets. Compare each build against itself to detect clock or
   other nondeterminism.
2. Compare the port against upstream on the same workloads. Match pixels,
   audio samples, AV settings and comparable memory exactly. Investigate the
   first mismatch, fix it and replay. Narrowing the channels can help diagnose
   a failure, but dropping a failing channel doesn't establish parity.
3. Record the matching port revision, scenarios, observations checked and
   any gaps in coverage. A match is evidence only for what was exercised.
   Keep that baseline reproducible across fixes and optimizations.

## Try a known divergence

After `mise run build` on macOS (use `.so` on Linux):

```sh
pulse=target/debug/libretroflux_pulse_libretro.dylib
target/debug/retroflux-lab diff --reference "$pulse" --candidate "$pulse" \
  --frames 60 --press 2-4:b --candidate-option pulse_stride=2
```

```text
First difference at frame 2 (reference vs candidate; joypad 0x0001)
  video: pixel (1, 0): #ff0000 vs #000000
```

The first frame draws the same column. The candidate then advances twice as
far. Remove `--candidate-option` to check a matching run. Repeat
`--reference-option KEY=VALUE` or `--candidate-option KEY=VALUE` for other
settings. Choices are validated after load and never written to preferences.

For a cartridge port, compare only the blocks whose layouts agree, e.g.:

```sh
target/debug/retroflux-lab diff --reference "$OLD" --candidate "$NEW" "$GAME" \
  --frames 600 --press 30-32:start --press 60-90:right --press 72:a \
  --compare system,save
```

Pass the same unchanged file to both cores. Omit it only for no-content
cores. The workers hash the actual selected content; use an uncompressed file
if archive handling differs. Frame **0** is immediately after load. Each
subsequent frame is one `retro_run`, even without a display update. Presses
are player-one virtual buttons on **one-based inclusive** step ranges. They
combine, release automatically, and stay fixed across any number of input
polls in a step. Unspecified inputs are neutral.

To replay a real session instead of scripting presses, [record an input
recording](recordings.md) and pass `--replay-input route.rfr` instead of `--press`.
This supplies all four players and both sticks to each core. The recording sets
the step limit unless `--frames` requests a shorter prefix. For a Game Boy
difference at frame N, [trace the same recording](traces.md#trace-a-gameplay-recording)
starting a few steps before N to look for an earlier cause.

## Measure replay audio

On Unix, `audio-probe` runs one trusted library in an isolated worker and
prints a JSON report. Unlike `diff`, it keeps measuring after a change in
PCM. It requires a recording and content, not new button presses.

```sh
lab=target/release/retroflux-lab
"$lab" audio-probe --core "$ORACLE" --replay-input "$ROUTE" \
  --set-option fceumm_sndquality=High --pcm "$PRIVATE/high.s16le" "$GAME"
"$lab" audio-probe --core "$PORT" --replay-input "$ROUTE" --candidate \
  --set-option retroflux_nes_audio=bandlimited "$GAME"
```

`--candidate` selects the recorded candidate controller layout; the default
is reference. Pass all applicable `--set-option KEY=VALUE` and `--firmware
NAME=FILE` arguments explicitly. This standalone probe checks content identity,
not suite pins. Verify the frozen suite first. `--frames N` limits replay to
the first N steps (or the recording length, if shorter). The clock must be
valid and fixed from power-on. A rate change, early shutdown or worker
failure invalidates the run.

`frames` counts steps; `stereo_pairs` counts samples per channel. The
`pcm_blake3` digest covers only the concatenated stereo S16LE bytes from
those steps, not the callback boundaries, load or teardown. `--pcm` optionally
publishes those bytes without a header to a **new private file** on success.
Keep captures out of Git. Use `sample_rate_hz` when decoding them.
`first_active_step` is one-based or null for silence. Each channel reports
`rms` and signed mean `dc` in sample units (null for empty output), and
`clip_min`/`clip_max` count exact rail hits, not internal saturation. Use
[the quality comparison](audio-quality.md) for interpretation and `diff` for
step-by-step parity.

## Find each channel’s first difference

By default, `diff` stops at the first divergent boundary and reports all
channels that differ there. To see when other channels first diverge, use:

```sh
target/debug/retroflux-lab diff --reference "$OLD" --candidate "$NEW" "$GAME" \
  --replay-input route.rfr --compare video,audio,av,system --first-per-channel
```

The same two workers keep stepping with the same inputs until every selected
channel has differed or the requested window ends. Each difference appears
once with its frame, player-one joypad mask and detail. For example, system
RAM might differ at frame 0, then pixels and samples at frame 1. If AV settings
agree through a 300-step recording, the report ends with `Matched 300 frames (av)`.
The exit status is still **1**. Later differences are observations of machines
that have already diverged, not independent root causes.

In this mode, **0** requires a match through the full requested window. If
only one core shuts down, that's a difference (**1**). If both shut down
early with channels still to check, the run is incomplete (**2**). Neither
case counts an unfinished channel as matched. Worker and memory errors still
return **2** even after a difference, including if a previously divergent
memory block becomes unavailable. Earlier observations remain visible, but
there is no match summary on error.

## Reading the result

- **0**: matched through the requested budget or (by default) both shut down on
  the same step. **1**: divergence. **2**: invalid setup, unavailable requested
  memory, worker failure or other error. Do not interpret an error as a core
  mismatch.
  For example, `vram unavailable on reference and candidate at frame 0`
  means neither core exposed video RAM at load. The run stops there.
  A nonzero size with a null pointer or a block over 16 MiB is **invalid**,
  not unavailable. The error names the channel, side, frame and reason.
  A worker stops reading after its first invalid block. For an SDK export,
  check that reset and state restore preserve the length reported at load.
- The parent compares BLAKE3 digests at each boundary, requesting the actual
  observations only for each channel’s first reported difference. It
  compares shutdown independently of channel selection. Pixel coordinates,
  sample indices within a step and byte offsets are zero-based.
- Default `--compare video,audio,av`: `video` checks presentation count and
  the last image presented that step, normalized to tightly packed RGBA8.
  A repeat and an identical redraw are equivalent. `audio` checks the exact
  sequence of signed stereo samples before resampling, ignoring callback
  chunking within the step. `av` checks the current geometry, aspect ratio,
  frame rate and sample rate. These are strict comparisons, not perceptual
  metrics; different palettes or audio buffering can obscure machine behavior.
- Optional `rumble` checks raw weak and strong motor levels (0–65535) for
  P1–P4 at load and after each step, before physical device mapping or gain.
  Both cores must obtain the interface by frame 0. No interface is unavailable,
  not silence. Negotiated motors start at zero. The last write per motor wins
  and persists until changed; zero stops it. Repeated writes and pulses that
  return to the previous value within a step don't differ. The first mismatch
  names the frame, player, motor and both strengths (JSON `port` is zero-based).
  For ties, check players in order, weak before strong. This is the same
  boundary as [native comparison](native-comparison.md#boundaries-and-results).
  The [libretro interface](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/libretro-common/include/libretro.h#L8644-L8687)
  defines independent motors, not a gain policy. Lab skips RetroArch's
  [gain and device routing](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/input/input_driver.c#L10791-L10876).
- Optional `system`, `vram`, `save`, `rtc` copy the corresponding standard
  libretro memory blocks (16 MiB maximum per block). Both cores must expose
  the requested regions from load onward. Offsets are relative to the block,
  **not CPU addresses**. No memory-map descriptors, pointer retention, state
  injection or opaque save-state comparisons are involved.

For reproducible investigations, first compare each build against itself.
Record the builds, settings, input script and content identity. The runner
controls input and stepping, not [host clock reads](rtc-verification.md), uninitialized power-on
values or core-specific scheduling. The first observable difference need not
be the causal instruction. For Game Boy ports, [instruction
and bus traces](traces.md) can narrow a difference to a CPU fetch or memory
access using instrumented builds; ordinary libretro cores do not provide
those records.

Keep the [pinned oracle](design.md#match-the-oracle-first) as the source of
expected values. If a new filter changes samples, that is an audio mismatch,
not a reason to replace the reference output.

## Expose RAM from an SDK port

Expose work RAM as `MemoryLayout::system` and video RAM as `MemoryLayout::video`
in `Emulator::memory_layout` when the machine uses [live memory](sdk-memory.md).
Share the actual `LiveMemory` allocations and update them in place through
reset and restore. Native comparison, export parity and the libretro exporter
prefer live storage for each region independently. You don't need to implement
a second slice hook for a live region.

For observation only, `Emulator::system_ram` and `Emulator::video_ram` can
instead return borrowed byte slices. Both default to empty (unsupported).
These allocations may move. See the [counter example](../crates/retroflux-libretro-export/examples/ram_views.rs).
Either way, expose the actual bytes without side effects, not CPU bus reads
or rendered pixels. Keep each length and layout fixed for a load. Document the
order, including banks and mirrors, and match the reference layout (e.g.
[Gambatte WRAM](gambatte.md#gambatte-memory-layout)). The port still needs to
serialize and restore machine RAM.

Native comparison and parity check the selected region's size (16 MiB maximum)
before copying live bytes or comparing a borrowed slice directly. On libretro,
`retro_get_memory_data` exposes live storage directly but copies a borrowed
slice into exporter-owned storage on request. Writes to that copy never reach
the machine. The exporter rejects borrowed regions over 16 MiB at load. For
comparison, query size and data anew at each boundary, including after reset
or restore, and consume the bytes before the next core call.

Run `mise exec -- cargo test --locked -p retroflux-lab --test diff` for
[controlled mismatches and failure handling](../apps/retroflux-lab/tests/diff.rs).
The [Gambatte compatibility probe](compatibility.md#phase-8-gambatte-cartridge-probe)
compared two pinned instances on the generated MBC3 cartridge, excluding RTC
and cartridge save bytes derived from the clock.
