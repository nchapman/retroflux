# Frontend audio quality

See the [SDK measurements](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/audio-quality.md)
for guest audio rates, frozen routes and reference settings.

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
