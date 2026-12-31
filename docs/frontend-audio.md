# Frontend audio decisions (P14)

Keep the **8–192 kHz playback range**, predict starvation from **one video
frame of device audio**, and report **zero processed frames without a host**.
These are separate decisions. Muted play still has a host.

Evidence: Retroflux `947a041` plus the tests below, release Rust 1.99.0,
simulated stereo device and synchronous loader callbacks. RetroArch 1.22.2
[69a4f0e](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576)
was read at source, not run. No game, diagnostic core binary, physical device
or paired listening test was involved.

## Where to reject a rate

[Libretro timing](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L8501-L8513)
specifies Hz, not a playback range. RetroArch takes positive input rates,
[optionally adjusts for display timing](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/retroarch.c#L1374-L1412)
and [initializes its resampler from output/input](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/audio_driver.c#L772-L807).
That path has no equivalent range check. It doesn't establish that every
ratio works on a given backend.

The [loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/environment.rs) uses
native [AvInfo](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-core/src/lib.rs) validation and commits
only modes accepted by the host. With otherwise valid 50 fps video, the
[clock](../crates/retroflux-runtime/src/clock.rs) alone accepted every rate
below. For simulated output at 32 ms, vary one side at a time, holding the
other at 48 kHz. For live AV changes, start at 16 kHz.

| Hz | Open as input | Open as output | Change input during playback |
|---|---|---|---|
| 4,000; 7,999 | rejected | rejected | rejected, retained 16 kHz |
| 8,000; 192,000 | accepted | accepted | accepted, clock and write rate changed |
| 192,001; 384,000 | rejected | rejected | rejected, retained 16 kHz |

Zero is a separate video-only mode: prime the converter with 48 kHz, expose
no active audio buffer, allow a later supported rate. The shared
[worker](../crates/retroflux-frontend/src/playback/worker.rs) continues muted
on open or conversion failure. The [Miyoo SDL adapter](../apps/retroflux-handheld/src/miyoo/audio.rs)
uses custom output; like simulated and default output it goes through
[Output::pair](../crates/retroflux-audio/src/device.rs). A rejected synchronous
[mode change](../crates/retroflux-audio/src/sound.rs) is not a device failure.
A separate 7,999 Hz write-time failure test retained the original samples
and session error. Don't impose the converter's limits on headless capture
or [Lab's source PCM comparisons](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/diff.md#measure-replay-audio).

The [converter](../crates/retroflux-audio/src/resample.rs) scales sinc length
with downsampling. At 192→8 kHz it requests 3,072 taps; 384→8 would request
6,144 by the same formula, not a measured runtime. At the supported extreme,
the existing test passed with 3.4 kHz amplitude above 0.49 and absolute
residual below 0.0001 on the 4.1 kHz channel after settling. No out-of-range
quality or CPU result follows from rejection. Widen only for a reproduced
core/device incompatibility, after measuring passband, aliases, startup and
steady-state time and memory at the proposed extremes on target hardware.

## When to suggest skipping video

The [status callback](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L7060-L7073)
asks about **the next frame**. Before `retro_run`, the
[loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs) reports integer
occupancy rounded down, but predicts directly from `queued × fps < device Hz`
while running. No buffer gives `(false, 0, false)`; empty priming gives
`(true, 0, false)`. RetroArch's [runloop](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L7247-L7286)
uses available write space when active and measurable, then warns below 25%.
It subtracts the truncated free percentage from 100, rounding occupancy **up**.

At 48 kHz and 32 ms, [queue capacity](../crates/retroflux-audio/src/queue.rs)
is 6,000 stereo frames, not the requested 1,536 or the extra paced reserve.
The tests supplied these running snapshots; the last column is calculated
for identical capacity and free space, not observed RetroArch device state.

| FPS | Queued | Retroflux occupancy / warn | RetroArch rule / warn |
|---|---:|---|---|
| 60 | 799 | 13% / yes | 14% / yes |
| 60 | 800 | 13% / no | 14% / yes |
| 59.94 | 800 | 13% / yes | 14% / yes |
| 59.94 | 801 | 13% / no | 14% / yes |
| 30 | 1,500 | 25% / yes | 25% / no |

Sweeping integer depths 0–6,000 with `100 - floor(free × 100 / 6000)`
puts the last RetroArch warning at 1,440. That's 641 extra warning depths at
60 fps but 159 missed depths at 30 fps relative to one frame. These counts
aren't glitch frequencies. Keep the time test: a percentage alone can ask
for needless skips or miss a shortfall. Revisit with a frame-skipping core,
paired callback traces and actual underruns across device request sizes.

## What a batch return acknowledges

[Libretro](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L9697-L9713) counts
processed stereo frames, not channels or audible output. RetroArch's
[ordinary batch callback](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/audio_driver.c#L900-L957)
returns the supplied count even when suspended or not flushing. That's not
an exact equivalent of a missing Rust host.

- With a host, the [loader callback](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/callbacks.rs)
  forwards up to 512 frames per write and stops on a short write. The worker's
  discard sink accepts all, including when muted. Native [AudioSink](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-core/src/audio.rs)
  also counts consumed pairs; the [SDK export](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/src/ffi/callbacks.rs)
  passes back at most the submitted count.
- Explicit `close(host)` routes teardown to the host. `Drop` cannot borrow
  it and uses `teardown(None)`. On that valid hostless route, batches of
  **0, 1 and 513 returned 0, 0 and 0** without failing the operation. This
  is distinct from an out-of-scope or wrong-thread callback, which signals
  an error. Keep zero rather than invent consumption. Revisit if a trusted
  core demonstrably retries on zero during teardown; compare explicit close,
  drop and upstream shutdown before changing the acknowledgement.

## Reproduce

Run the [audio simulations](../crates/retroflux-audio/src/sound/tests.rs)
and [loader session tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs):

```sh
mise exec -- cargo test --release -p retroflux-audio --no-default-features --features simulation --lib
# In the Retroflux SDK checkout:
mise exec -- cargo test --release -p retroflux-libretro --lib loader::session::tests
```
