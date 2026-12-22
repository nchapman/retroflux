# Audio emulation: six-port baseline

[Issue 24](https://github.com/nchapman/retroflux/issues/24) starts at the register
write and ends at the listener. A matching reference digest answers only one
question: did we reproduce this implementation? It does not establish hardware
accuracy, low aliasing or glitch-free playback. No change to the sound is part
of the initial extraction.

## Compare the sources

Revisions below are the pre-experiment `main` commits in the corresponding
`retroflux-` repositories. Paths in the table are relative to their `src/`.
Rates count stereo frames per second, not scalar samples. Buffer costs are
source observations, **not** allocation counts or measured timings.

| Port | Write to output | Continuity and delivery |
| --- | --- | --- |
| GB `4f598d1` | `apu/playback.rs` advances to the write; `apu/mixer.rs` routes four DACs through NR50 gain. 4,194,304 dots/s, two dots/tick, 64 ticks/output. `apu/sinc.rs` deposits deltas into a 32-tap wrapping i32 stereo tail, leaks and rounds with anti-windup at 32,768 Hz. | Tick, level, sums, tails and pending PCM survive; restore replaces the queue in FIFO order (`apu/snapshot.rs`). Bounded deque slices to `sdk.rs`, oldest dropped on overflow. |
| NES `559d81c` | `apu.rs` advances affected channels before writes. NTSC CPU time maps through `SOUNDTSINC=152727` to sub-sample slots. Nonlinear pulse/TND tables, i64 accumulation, two rounded feedback stages and clipped mono duplicated at 48,000 Hz. | Preserve partial wave, fractional offset, channel cursors and filter accumulators. `emit` builds a frame vector taken by `machine.rs`; not saved. Don't silently substitute a high-quality reference mode. |
| Genesis `6faaa6c` | `sound.rs` queues PSG edges and FM differences. MD 53,693,175 Hz to 44,100 Hz via Q52 offset, 32 phases and fractional interpolation into 16-tap stereo impulses (`sound/blip.rs`). | Save offset, sums, buffer and source levels. Drain whole frames to a reusable vector, retaining tails. Check SMS and GG separately; don't benchmark the fixture rate as MD. |
| GBA `001441a` | `gba/audio.rs` combines PSG and FIFO at bias-dependent DAC edges. 16,777,216 Hz to 32,768 Hz, 512 cycles/output; two mono impulse banks (`gba/audio/filter.rs`) commit pairs. `lib.rs` adds 180-step release smoothing and optional low-pass. | Fixed slots, prior levels, clock, impulse arrays, ready counts and integrators; preserve partial drains. Check presentation average and filter separately. Reset retains some DAC history; not equivalent to zeroing state. |
| SNES `ce8d308` | `apu/mod.rs` synchronizes SPC700 at ports and scanlines with rational remainder. `apu/dsp.rs` runs 32 phases/sample, BRR, Gaussian shifts with intermediate narrowing, envelope, echo FIR and saturation. Native 32,040 Hz. | Preserve phase, voices and echo; successful steps drain before snapshot. Cap 2,048 pairs; `lib.rs` takes interleaved vector and repacks into a second allocation. |
| PSX `06c9791` | `spu.rs` advances at 768 cycles/sample (33,868,800 Hz to 44,100 Hz). ADPCM, Gaussian voice pitch, CD input with its own FIR history, reverb, i32 sums, staged saturation and final headroom. | Save elapsed cycles, voices, CD history and queued pairs. Cap 4,096 pairs, discard excess. `system.rs` drains to a reusable vector before SDK submission. |

### Reference constraints

* [Gambatte c0d68b5](https://github.com/libretro/gambatte-libretro/blob/c0d68b5558324305da54bd5d1a31af66c4b0bf5a/libgambatte/src/sound.cpp#L107-L122)
  accounts for double speed before channel generation. Respect GPL-2.0-only
  and the separate MIT blipper notice in the port. Use the sinc preset.
* [FCEUmm fb919fb](https://github.com/libretro/libretro-fceumm/blob/fb919fb/src/sound.c#L1077)
  branches on quality at flush. Record effective settings, not just preset keys.
  Keep GPL mixer logic and measured lookup data out of the MIT toolkit.
* [Genesis Plus GX 51348f6](https://github.com/ekeeke/Genesis-Plus-GX/blob/51348f65738b0c75f4b8b4488fbc67645e3769af/core/sound/blip_buf.c#L248)
  advances a fractional time origin. Respect noncommercial distribution terms
  and file-specific Blip notices. Keep filter selection and FM model fixed.
* [mGBA 26b7884](https://github.com/mgba-emu/mgba/blob/26b7884bc25a5933960f3cdcd98bac1ae14d42e2/src/platform/libretro/libretro.c#L927-L928)
  overrides the internal initial rate. The port's `NOTICE-blip_buf` documents
  a GPL-2.0-only election distinct from mGBA's MPL-2.0.
* [Snes9x af870e0](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/apu/apu.cpp#L67-L96)
  leaves variable counts to the frontend. Respect the port's observation-only
  rule for noncommercial source; import neither tables nor logic.
* [Beetle PSX 0e58788](https://github.com/libretro/beetle-psx-libretro/blob/0e58788ab10521f18a96c5b0a956589044a7c6c1/mednafen/psx/spu.c#L1589-L1612)
  applies headroom after saturation. Keep GPL-2.0-or-later coefficients local.

## Adoption notes

* Genesis and GBA use `floor_pcm::<15>` only at the output tap. GBA drains
  into reusable pairs before its optional low-pass; no filter history moves.
* GB and NES round to nearest, including ties toward positive infinity.
  GB's sinc sum of three i32 terms has room for a Q15 bias, so use
  `wrapping_round_shift` there. Keep anti-windup local. NES uses the full
  `round_shift` range and keeps two wide
  recursive stages and reuses its contiguous output vector, not a ring.
* GB uses `StereoQueue::push_latest` and two borrowed slices. SNES and PSX
  use `try_push`. SNES adoption exposed a fragile assumption that a deque
  never wraps; `drain_batch` now guarantees one contiguous submission even
  after wrap. SNES no longer repacks interleaved output. PSX still owns a
  separate frame vector but fills it with a slice copy rather than an iterator.

On the development machine, six exploratory runs of the 800-pair release
probe gave median 1.071 ns/pair for iterator-to-vector staging versus 0.621
for whole-slice staging (checksum −956700000 for both). Fixed order, changing
clock speeds and synthetic data limit this result to choosing the PSX staging
experiment. It is **not** an end-to-end speedup. Private per-port timing,
allocation counts and frozen replay are not measured here.

## Playback is a separate experiment

At SDK `81c14da`, capture little-endian signed i16 pairs and per-step counts at
`retroflux-core::AudioSink`, before playback. Lab conformance hashes samples;
the suite bench discard sink alone cannot establish equality. In
`retroflux-audio/src`, `sound.rs` handles opening silence and rate changes,
`resample.rs` streams f32 through a variable-ratio sinc converter retaining
partial chunks, and a ring feeds the device callback. Measure CPAL desktop and
SDL handheld separately. Android's `activity.rs` starts `retroflux-native::Game`
with the `device` feature; `playback.rs::open_sound` opens CPAL. Device tests
remain outstanding; no browser audio backend was identified here. Queue fill, correction, underruns,
latency and device clipping are playback metrics, not guest state.
[RetroArch 69a4f0ea](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/audio_driver.c#L448-L579)
also converts to float, optionally adjusts rate from device capacity and invokes
a resampler. That is frontend policy, not a libretro callback requirement.

## First experiment and acceptance protocol

Post-survey SME review rejected moving either Blip implementation or its
coefficients into an MIT crate. Start with Genesis and GBA but share only
mathematical fixed-point conversion, independently tested against wide integer
arithmetic. Both read saturated Q15 **before** incorporating the next impulse.
Feedback, phase, coefficients, layout, reset and snapshot codecs stay local.
The review also identified bounded stereo staging as a second experiment:
retain the newest pairs on GB but the oldest on SNES and PSX. Preserve the
existing drain boundaries; a buffer does not decide what gets serialized.
Do not merge Gaussian interpolation: SNES shifts individual products and
narrows mid-sum, whereas PSX shifts the completed sum. A GB
integrator instead emits **after** updating and limits feedback state on clip.
Do not unify these by changing the ordering. Reuse `retroflux-time` for exact
rational clocks and [retroflux-signal](signal.md) for box integration where
appropriate; neither is a substitute for an existing band-limited kernel.

Run `cargo run --locked --release -p retroflux-dsp --example dsp_bench` for
ROM-free arithmetic and stereo staging probes. Compare checksums first. These
800-pair blocks measure primitives, not the cost of running a sound chip.

1. Freeze port and SDK revisions, compiler, target, release flags, effective
   options, lock digest and host. Compare the original port, a pin-only build
   and adoption separately. Use identical reviewed routes, not new gameplay.
2. Synthetic inputs: silence, signed impulses, DC steps, alternating rails,
   one-sided stereo and bursts on both sides of a sample edge. Split at every
   short boundary, including empty drains; restore mid-tail, then compare
   subsequent PCM and state with uninterrupted execution. Exercise reset and
   long counts against the actual clock law, including startup latency.
3. Check exact per-step counts, PCM, state, video and persistence against
   baseline on each [frozen suite](suites.md). Report first divergent step
   and sample; no tolerance for an extraction. Never refresh a digest to pass.
4. For fidelity, use timed DAC writes (GB/NES), off-grid impulses (Genesis/GBA)
   and decoded pitch/echo vectors (SNES/PSX). Independent hardware captures
   remain a gap for all six. For signal integrity measure aligned impulse and
   sweep response, DC, clipping, opposite-channel leakage and out-of-band
   aliases against an explicitly justified model. Listen level-matched before
   approving any intentional change. Test host resampling separately with
   `mise run audio:bench`; throughput alone is not listening evidence.
5. On an idle trusted host alternate baseline/candidate order for at least six
   release pairs per workload. Record median ns/output pair, slowest audio
   window, allocations after warmup and whole-frame time separately. Establish
   repeat-run noise before tuning, investigate regressions outside it per port,
   and require zero new hot-path allocations. Report absent measurements as
   unknown, not zero. No performance or hardware improvement is inferred here.
