# Audio quality on frozen routes

The NES and Genesis DSP branches now default to the enhanced mix for play.
Frozen verification selects the old mix explicitly; the reference locks
and expected output have not changed.

| Port option | Playback default | Compatibility / old snapshots |
|---|---|---|
| `retroflux_nes_audio` | `bandlimited` | `reference` |
| `retroflux_genesis_audio_filter` | `low-pass` | `disabled` |

These are **startup choices**. Reload after changing them and restore
snapshots with the setting used to create them. Explicit frontend choices
override defaults. Use a build containing the new port revisions; older
pinned builds do not inherit this change. Master System and Game Gear ignore
the Genesis filter. GB, GBA, SNES and PSX retain their existing settings.

NES reduces aliasing. Genesis softens the final stereo mix. A post-mix tone control cannot remove frequencies
already folded into the audible band during sampling.

## What was measured

Use [audio-probe](diff.md#measure-replay-audio) on the first fast case in
plan order in each suite below, from power-on through the last step. Use the
[verified locks and builds](dsp.md), not fresh inputs. Apply the effective
reference options from the lock, replacing just the named setting, or the
project's candidate options and `--candidate` for the port. Include the pinned
firmware for PSX. The output here is **before** device conversion, not a
recording of a console, a listening score or a guarantee for other games.

| Port / suite | Steps | Hz | Stereo pairs | PCM BLAKE3 prefix | RMS dBFS | Max absolute DC | 8–15 kHz share (dB) | µs/step oracle / port |
|---|---:|---:|---:|---|---:|---:|---:|---:|
| GB / cgb-v1 | 3072 | 32768 | 1685795 | `53a7752e85` | -25.25 | 1.87 | -20.82 | 63.1 / 40.2 |
| NES / ntsc | 1920 | 48000 | 1533384 | `56d30295e6` | -24.07 | 0.06 | -16.90 | 99.5 / 40.7 |
| Genesis / genesis | 1920 | 44100 | 1413019 | `08ae767367` | -20.08 | 0.30 | -15.45 | 236.5 / 438.4 |
| GBA / gba | 1920 | 32768 | 1052891 | `f42f0b7269` | -20.59 | 0.11 | -20.51 | 275.8 / 215.4 |
| SNES / ntsc | 1920 | 32040 | 1023519 | `ca6a84b1af` | -26.41 | 28.64 | -23.99 | 248.5 / 163.6 |
| PSX / ntsc | 4920 | 44100 | 3625935 | `b9c35fd2d2` | -24.35 | 17.75 | -29.84 | 1295.9 / 1116.4 |

Each port matched its pinned reference's complete PCM digest, count and rate.
No output hit either signed rail in this comparison, including the variants
below. This does not rule out earlier clipping. RMS includes DC and silence:
20 log10 of the root mean square across both channels divided by 32768.
DC is the larger absolute channel mean in sample units.

For a reproducible brightness indicator, split stereo PCM into consecutive
4096-pair blocks; discard the incomplete final block. Subtract each block's
per-channel mean, multiply by a symmetric Hann window and take the real FFT
along time. Sum squared magnitudes across both channels and all blocks. Report
10 log10 of energy in [8000,15000) Hz divided by energy in [20,15000) Hz,
using bin centers at the reported rate. A larger share may reflect detail,
noise **or** aliases. This comparison doesn't require sample alignment; do
not directly subtract the different-rate or different-length streams.

Times are whole-core, not isolated DSP. Apple M4 Max, release Rust 1.99.0,
Lab bench worker, fresh process per trial, full interval, discard sinks, no
capture inside timing. Median of four runs per setting in forward/reverse
order twice. These exploratory runs overlapped other work: use them only for
scale. To reproduce with [suite bench](suites.md), pass the lock, `--case ID`
and `--trials 4`; for non-default reference settings use the trusted oracle
as `--candidate` with `--candidate-option` for each setting and equivalent
controller layout. Never change the lock or treat alternate settings as a
passing compatibility run. Check effective options and digests separately.

## What the oracle switches actually change

* **GB.** [Gambatte c0d68b5](https://github.com/libretro/gambatte-libretro/blob/c0d68b5558324305da54bd5d1a31af66c4b0bf5a/libgambatte/libretro/libretro.cpp#L360-L410)
  normally uses `gambatte_audio_resampler=sinc` here (32 taps, 64:1);
  `cc` uses [cosine decimation](https://github.com/libretro/gambatte-libretro/blob/c0d68b5558324305da54bd5d1a31af66c4b0bf5a/libgambatte/libretro/cc_resampler.c#L225-L250)
  at 65,536 Hz. Cosine took 59.8 µs, but the measured absolute mean reached
  **24,366** units on CGB and **16,245** on the first fast DMG v1 case
  (sinc: 1.87 and 1.93). A repeat reproduced the CGB digest. Don't infer the
  build's high-pass configuration from source alone. Keep sinc; don't import
  the fallback or audition the raw offset signal at normal volume.
* **NES.** [FCEUmm fb919fb](https://github.com/libretro/libretro-fceumm/blob/fb919fb/src/sound.c#L1090-L1145)
  defaults to `fceumm_sndquality=Low`, `fceumm_sndrate_hint=Auto` (48 kHz
  here). High and Very High use [different FIR histories](https://github.com/libretro/libretro-fceumm/blob/fb919fb/src/filter.c#L129-L200)
  and produced **78 and 64 more pairs** than Low. Their shares were -16.21
  and -16.14 dB at 139.1 and 171.5 µs. `fceumm_sndlowpass=enabled` on Low
  instead gave -35.76 dB at 97.4 µs. That RF voicing is not anti-aliasing.
* **Genesis.** [Genesis Plus GX 51348f6](https://github.com/ekeeke/Genesis-Plus-GX/blob/51348f65738b0c75f4b8b4488fbc67645e3769af/libretro/libretro.c#L1890-L1978)
  maps `mame (ym2612)` to discrete FM; keep high-quality FM and PSG
  resampling fixed. `genesis_plus_gx_audio_filter` defaults to `disabled`.
  `low-pass` at the default range 60 applies a [post-resampling pole](https://github.com/ekeeke/Genesis-Plus-GX/blob/51348f65738b0c75f4b8b4488fbc67645e3769af/core/system.c#L253-L289),
  not a different chip. At 234.8 µs it gave -23.66 dB, RMS -20.72 dBFS.
  The new port option matched all 1,413,019 pairs (`60dbf271b8` prefix).
  It keeps independent stereo history in four extra state bytes and leaves
  SMS, GG and existing unfiltered states alone. This is a voicing choice,
  not proof of the analog response of a particular console revision.
* **GBA.** [mGBA 26b7884](https://github.com/mgba-emu/mgba/blob/26b7884bc25a5933960f3cdcd98bac1ae14d42e2/src/platform/libretro/libretro.c#L126-L184)
  also offers a one-pole filter, disabled by default. The port already
  supports `mgba_audio_low_pass_filter=enabled` with
  `mgba_audio_low_pass_range=60`. Both gave `e25b13bc0b`, -30.31 dB and
  RMS -21.08 dBFS (267.5 / 226.8 µs). No second filter is needed.
* **SNES.** [Snes9x af870e0](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/libretro/libretro.cpp#L556-L572)
  selects [voice interpolation](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/apu/bapu/dsp/SPC_DSP.cpp#L424-L505)
  with `snes9x_audio_interpolation`. Against `gaussian`, `cubic`, `sinc`,
  `linear` and `none` yielded -20.47, -20.27, -21.17 and -16.18 dB
  (246.7, 244.0, 235.0 and 229.5 µs). More treble alone doesn't justify
  replacing the hardware-oriented Gaussian path. Observation only; no
  Snes9x coefficients or implementation were imported.
* **PSX.** [Beetle PSX 0e58788](https://github.com/libretro/beetle-psx-libretro/blob/0e58788ab10521f18a96c5b0a956589044a7c6c1/mednafen/psx/spu.c#L1290-L1395)
  has no comparable interpolation selector. `beetle_psx_spu_silent_voice`
  defaults to enabled upstream but is **disabled in the lock**. Enabling
  it yielded identical PCM at 1184.2 µs. It skips work on released voices
  subject to IRQ constraints, not a fidelity upgrade; register behavior
  matters too. Dynarec batching is not a quality mode either.

## NES anti-aliasing and cost

The new path retains the reference channel timers, 16 ticks/output and
nonlinear mixer. Accumulate four ticks per bin, then decimate 192 to 48 kHz
with an original symmetric 64-tap Blackman-windowed sinc (21 kHz cutoff),
before the existing rounded feedback stages. The 60 previous bins and partial
output live in the existing wave storage. A distinct state mode prevents
interpreting these bins as reference slots. Group delay is about 0.16 ms.
This is not a port of either FCEUmm high-quality mode. The initial four-tick
integration still permits some higher-frequency images.

Run `cargo test --locked --lib bandlimited_mixer -- --nocapture` in the NES
port. The test injects a 200-unit sine above a 240-unit bias at 768 kHz and
measures the corresponding output bin after settling. At 28/32/36/40 kHz,
folded peaks fell from **4526/3552/2592/1638** to **25/9/9/19** sample units.
At 12 and 16 kHz, wanted peaks rose from 7738/7097 to 8533/8204. On the
frozen route, share was -16.25 dB, RMS -24.07 dBFS, with the original pair
count. All six fast NES routes retained their rates and pair counts
(10,962,898 pairs total), with no filtered rail hits. The synthetic test
measures the decimator, not how often games generate those tones.

A separate 12-trial comparison rotated old, compatibility and enhanced
release exports, reversing alternate rounds. Median paired time change
(MAD in percentage points) on the same routes:

| Core | Old → compatibility µs/step | Paired change | Enhanced µs/step | Enhanced vs compatibility |
|---|---:|---:|---:|---:|
| NES | 39.47 → 39.61 | +0.22% (0.62) | 48.12 | +21.68% (0.83) |
| Genesis | 453.28 → 450.63 | -0.43% (0.48) | 453.12 | +0.70% (0.53) |

Don't infer a speedup or slowdown smaller than the observed spread.

### Follow-up: NES widening multiplies

At `0c68987`, the sum of two bounded input bins fits in i32, allowing LLVM
to use widening multiplies on ARM64. Products and the accumulator stay i64.
Compared with `6004535` on the same M4 Max, the first fast NTSC route took
51.22 → 50.03 µs/step with the filter enabled. All 12 alternating pairs
were faster: median paired change −2.63%, MAD 0.84 percentage points; six
A/A pairs had MAD 1.06 points. Reference +0.03% was inside noise. Compare
within this run, not against the earlier table's absolute times.

Full PCM hashes, rates and counts matched before and after in **both** modes
on all six fast cases. `verify:full` passed the same 57 frozen routes plus
transition checks. The improvement is compiler- and workload-dependent.

A whole-core run over all six fast routes (13,727 frames per sweep, ten
balanced sweeps per setting) took 56.93 µs/frame in reference mode and
64.98 µs/frame band-limited (+14.2%). FCEUmm Low, High and Very High took
104.35, 156.86 and 191.65 µs/frame respectively. Band-limited NES was
faster than Low in all 60 route comparisons. These are headless times
with other verification running, not device or frontend frame rates.

## Compatibility checks

After the default switch, NES `f22311c` and Genesis `4e94e3f` passed all
157 compatibility routes and transition checks, plus SMS/GG save checks.
On six fast NES routes and one Genesis route, no-option playback matched
the previous explicit enhanced setting by full PCM hash, rate and pair count.
Explicit compatibility playback reproduced the old defaults. One SMS and
one GG route were unchanged in either mode.

With the [same frozen locks](dsp.md#frozen-verification-of-the-experimental-branches),
NES `6004535` passed 57 routes (307,776 frames) and Genesis `d2f7e72` passed
100 routes (214,720 frames) at their then-default compatibility settings, with zero differing or
blocked routes. NES `verify:full` and Genesis `verify`, acceptance transitions
and SMS/GG save checks passed. The other four ports were unchanged; their
full-suite results in the linked table predate this measurement pass.

On the six fast NES cases and the Genesis case above, `diff --compare video,av`
matched every step between the default and alternate paths. The audio probes
separately checked total pair counts, not the timing of individual callbacks.
Port tests resume audible output from a saved state in a fresh instance and
reject cross-mode loads. Genesis also checks the pre-change v2 state digest.

## Listening check still needed

Use the same frozen section at the correct rate, trim to the same event,
allow for filter delay, remove DC safely and level-match without clipping.
Randomize A/B/X order. Try NES high pulse sweeps and noise tails, Genesis FM
attacks and cymbals, and quiet fades across frame boundaries. Check headphones
and a target handheld separately for dropouts and latency. Neither audibility
for most users nor hardware accuracy follows from a spectral number.

## Frontend conversion after guest PCM

**Keep the current sinc, including at nominal 48 → 48 kHz.** A shorter
filter saved less than 1 ms per second of audio at the frozen guest rates
on this host, but attenuated a 14 kHz tone by 3.35 dB at 32,768 Hz. A
copy skips filtering and cannot correct independent clocks. Neither
experiment changes playback, guest mixes or verification pins.

### Contract and playback path

At RetroArch `69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576`, libretro describes
[core timing](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/include/libretro.h#L6299-L6319),
[signed stereo pairs and batch counts](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/include/libretro.h#L7440-L7466)
and an optional [minimum latency request](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/include/libretro.h#L2115-L2148).
It doesn't require a particular converter, queue target or device rate.
RetroArch's [driver initialization](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/audio_driver.c#L651-L835)
takes the larger of configured and runloop latency and initializes the
selected resampler with the output/input ratio. Its [sinc driver](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/audio/resampler/drivers/sinc_resampler.c#L867-L922)
varies window and length with quality and extends the filter for downsampling.
Active [batch playback](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/audio_driver.c#L915-L957)
feeds [flush](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/audio_driver.c#L448-L579),
which can adjust the ratio from writable space relative to half the device
buffer and calls the resampler even at unity. That's frontend policy.

Retroflux's [shared worker](../crates/retroflux-frontend/src/playback/worker.rs)
requests 32 ms for CPAL; [Miyoo SDL](../apps/retroflux-handheld/src/miyoo/audio.rs)
requests 64 ms on Onion, otherwise 32. [Sound](../crates/retroflux-audio/src/sound.rs)
uses queue feedback rather than changing the emulation clock. The
[converter](../crates/retroflux-audio/src/resample.rs) keeps partial 3 ms
chunks and ramps corrections up to ±0.5%. On source-rate changes
[Output](../crates/retroflux-audio/src/device.rs) replaces the converter,
not already converted queued audio. Pause flushes the old timeline and
resets drift and filter history. These transitions aren't safe places to
switch between a delayed sinc and direct PCM simply because correction
passes through zero.

### Device-free comparison

```sh
mise run audio:bench
cargo test --locked --release -p retroflux-audio resample:: -- --nocapture
cargo test --locked --release -p retroflux-audio benchmark_filter_pairs -- --ignored --nocapture
cargo test --locked --release -p retroflux-audio --no-default-features --features simulation closed_loop_recovers
cargo test --locked --release -p retroflux-runtime hour_of_variable_callbacks
```

Apple M4 Max, macOS arm64, Rust 1.99.0 release, other work running.
`audio:bench` (fixed +100 ppm correction) took 28.1/28.7/29.3/60.9 µs per
60 Hz step at 32768/44100/48000/96000 Hz into 48 kHz. For process CPU,
run `/usr/bin/time -p TEST_BINARY benchmark_stereo_pipeline --ignored --nocapture`
using the test executable printed by Cargo, not Cargo itself. A separate run
used 0.56 s user + 0.00 s system over 4 × 60 s of audio (about 2.3 ms CPU/s
across rates, including harness overhead).

The `benchmark_filter_pairs` test in `resample/tests/comparison.rs`
times conversion, queue and f32 rendering on one thread, excluding setup.
Eight 30 s pairs per row, alternating order; median elapsed ms per simulated
second and median within-pair change (MAD in percentage points). Both sinc
paths use linear interpolation, Blackman-Harris and length-dependent cutoff;
128 vs 64 base taps, doubled at 96 kHz. Stereo tones, 60 steps/s, 32 ms
request, 256-frame callbacks at 48,048 frames/s (+1000 ppm) with drift
control. Only the last row locks both clocks at 48 kHz and disables feedback
for both arms; copy still converts i16 to f32 and queues the whole step.

| Input Hz | Alternative | Current → alternative ms/s | Paired change (MAD) | Mean queued frames before step |
|---:|---|---:|---:|---:|
| 32040 | Short | 1.728 → 0.953 | −44.59% (1.46) | 1106 → 1106 |
| 32768 | Short | 1.723 → 0.939 | −45.51% (2.17) | 1106 → 1106 |
| 44100 | Short | 1.746 → 0.967 | −44.51% (0.32) | 1106 → 1106 |
| 48000 | Short | 1.710 → 0.972 | −42.65% (1.71) | 1106 → 1106 |
| 96000 | Short | 3.523 → 1.742 | −50.71% (0.86) | 1106 → 1106 |
| 48000 | Locked copy | 1.853 → 0.048 | −97.54% (0.14) | 813 → 879 |

Zero simulated drops and underruns. The pre-step queue is near its trough:
1106 frames is about 23 ms, **not** output latency. The 48 kHz impulse test
checks the current filter's delay (about 64 frames, 1.33 ms), channel isolation
and tail across a chunk boundary. A quadrature tone checks phase continuity
through correction reversals. Separate closed-loop tests exercise ±1000 ppm,
a rate change and starvation; the hour-long pacing tests model counts, not DSP.

At nominal rates the final 125 ms of each 250 ms tone gave these gains
relative to the injected amplitude: at 32768 → 48000 Hz, 14 kHz was within
0.01 dB of unity vs −3.35 dB; at 96000 → 48000 Hz, 20 kHz was within 0.01 dB
vs −1.29 dB. Both put the 18,768 Hz image of 14 kHz and the 23 kHz fold of
25 kHz below −100 dB in their respective bins here. These are spot checks,
not stopband guarantees or listening scores.

Still unmeasured in this comparison: whole playback including guest and
presentation, actual callback timing, device xruns and end-to-end latency on
desktop CPAL and handheld SDL. Repeat paired measurements there and perform
level-matched listening, including pause/resume and rate transitions, before
changing quality or latency policy.
