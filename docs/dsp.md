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

* Genesis and GBA use `floor_pcm::<15>` at the output tap and
  `low_pass_q16(previous, input, feedback)` after mixing when filtering
  is enabled. Retain each channel's
  previous output in the guest, truncate the percentage to unsigned Q16 and
  round the combined result down once per sample. See [GX 51348f6](https://github.com/ekeeke/Genesis-Plus-GX/blob/51348f65738b0c75f4b8b4488fbc67645e3769af/core/system.c#L253-L289)
  and [mGBA 26b7884](https://github.com/mgba-emu/mgba/blob/26b7884bc25a5933960f3cdcd98bac1ae14d42e2/src/platform/libretro/libretro.c#L128-L178).
  The setting, history format and callback clock belong to the port.
* `floor_pcm::<0>` saturates integer PCM without discarding any fractional
  bits. PSX uses it after chip-specific shifts, SNES immediately widens the
  clamped result before further arithmetic, and PICO uses it after limiting.
  Preserve earlier deliberate wrapping in all three ports.
* GB and NES round to nearest, including ties toward positive infinity.
  GB's sinc sum of three i32 terms has room for a Q15 bias, so use
  `wrapping_round_shift` there. Keep anti-windup local. NES uses the full
  `round_shift` range and keeps two wide
  recursive stages and reuses its contiguous output vector, not a ring.
* GB uses `StereoQueue::push_latest` and two borrowed slices. SNES and PSX
  use `try_push`. SNES adoption exposed a fragile assumption that a deque
  never wraps; `drain_batch` now guarantees one contiguous submission even
  after wrap. SNES no longer repacks interleaved output. PSX retains a
  separate frame vector only for standalone callers, not SDK submission.

On the development machine, six exploratory runs of the 800-pair release
probe gave median 1.071 ns/pair for iterator-to-vector staging versus 0.621
for whole-slice staging (checksum −956700000 for both). Fixed order, changing
clock speeds and synthetic data limit this result to choosing the PSX staging
experiment. It is **not** an end-to-end speedup. Private per-port timing
and allocation counts are not measured here. Frozen results follow below.

## Discarding speculative output

`StereoQueue::drain(n)` removes the oldest `n` pairs. `truncate(n)` keeps
those pairs and discards everything newer, even if the retained audio wraps
across both slices. A count at or above the length keeps everything. Neither
operation changes the queue's capacity.

Dreamcast's sound worker can run ahead. At rollback the port subtracts
already drained frames from the count at the mark, truncates the live queue
and replays the remaining ticks. It limits speculation to available space:
truncation can't recover a frame already evicted by `push_latest`. The mark,
clock, overflow rule and serialization order stay in the port. Don't apply
this to GB's saved FIFO or SNES and PSX's whole-batch submissions.

The [allocation test](../crates/retroflux-dsp/tests/truncate.rs) runs alone
so the process-wide counter only measures truncation and refill. The former
collect, clear and reinsert sequence allocated and freed a temporary vector
for this wrapped prefix. The in-place operation did neither. This is not an
allocation count for cloning a sound device or an entire emulator frame.

## DSP performance gate

```sh
mise run dsp:check
mise run dsp:bench -- --base 3e3d8a9 --pairs 12
```

`dsp:check` runs the gate tests, release contracts and benchmark. It's part
of `mise run check`. Run it first to populate the Cargo cache. `dsp:bench`
executes trusted code only: supply a reviewed Git revision. In a disposable
copy of HEAD it overlays the current root manifest and lock, DSP manifest
and example, changing **only** `crates/retroflux-dsp/src` between clean,
locked offline builds at the same path. This tests source changes against
the same harness, not a version change to the benchmark itself. It does not
load native cores or use private recordings. The current harness needs
`low_pass_q16` on both sides; `3e3d8a9` is the first compatible base.

The release example emits JSON lines. Each workload repeats one deterministic
step 32,000 times after 100 warmups. Hash the complete ordered step output
(BLAKE3, little endian) before warmup and after timing; keep hashing and
reporting out of the timed loop. Only the benchmark example and the isolated
allocation test instrument the system allocator. Any allocation, reallocation or free in
the measured region fails the probe. This covers the Rust DSP hot loops
and preallocated staging, not startup, clones, core code or device drivers.
The DSP library still has no runtime dependencies.

Arithmetic, feedback and contiguous queue workloads process 800 stereo
pairs per step. `saturate-q0` straddles both signed rails. `feedback` retains
its historical wrapping output; `mixer-feedback` models NES gain, polarity
and saturation after two wide recursive stages. `low-pass-fixed` and
`low-pass-runtime` use the same stereo stream and 60% history weight, once
constant and once hidden from the optimizer. The pressure workloads fill 1,024 slots
then offer 800 more pairs, counting **all 1,824 offered pairs**. They either
drop a prefix before refill to force a wrapped drain, reject excess pairs,
or discard the oldest. The wrap probes verify the split during digest runs.
Compare like workloads: dropping excess input isn't an optimization for a
caller that must retain it. The original fully drained workload produced no
wrapped batches in 10,100 iterations per path on this host.

The comparator checks workload names, counts, full digests and allocator
counts on every invocation, including warmups, before reporting timings.
It rotates the workload order together within a pair and alternates which
binary runs first. For each workload compare the median paired percent
change with both the A/A and A/B median absolute deviations (MAD). A
slowdown above `max(1%, 2 × A/A MAD, 2 × A/B MAD)` with at least 75% of
pairs slower gets `REVIEW slowdown`. Timing is advisory, not a CI failure.
Use at least six pairs on an idle machine and repeat flagged cases. Treat
changes inside the noise floor as **no detected change**, not a speedup.

On M4 Max / rustc 1.99.0, comparing unchanged library source to `5f9709a`
with 12 pairs each, all 11 workloads matched, with zero measured allocator
activity and no timing flags. Median worktree ns/pair: frame iterator 1.229,
copy 0.561, borrow 0.529; forced-wrap batch 0.569, split slices 0.527.
The revised harness uses output buffers and black-box submission instead of
the old in-loop checksum, so don't compare absolute timings across harnesses.

### Low-pass experiment

Keep the two weighted products in `low_pass_q16`. Using one multiply on
`input − previous` needs care: a full-scale difference times a Q16 weight
can exceed i32. Two alternatives matched every output but lost on the
same M4 Max in alternating release runs:

| Formulation vs weighted i32 sum | Pairs | Fixed 60% | Runtime 60% |
| --- | ---: | ---: | ---: |
| i64 difference × input weight | 16 | +15.34% | +17.42% |
| i32 difference × smaller weight, swap endpoints as needed | 12 | +15.99% | +16.14% |

The second form was slower in all 12 pairs for each workload (MAD 0.78
and 0.65 percentage points). These are per-filter times, not whole-frame
costs. The retained formula sums two i32 products with nonnegative weights
totalling 65,536, so even the negative rail is representable. The tests
check all 65,536 coefficients at boundary inputs plus full-range streams
at each selectable guest strength.

In the ports, compare `3e3d8a9`'s shared filter against the local arithmetic
in Genesis `4e94e3f` and GBA `af8820e`. Lab audio probes matched the PCM
digest, rate, pair count and frame count with filtering both on and off:
three Genesis-family inputs (4,239,057 pairs per setting, including two
unaffected controls) and five GBA inputs (6,581,155 pairs per setting).
With filtering enabled on the first input of each set, 12 alternating pairs
of whole-core runs gave +0.17% (Genesis, MAD 0.90 points) and −0.09% (GBA,
MAD 1.63 points). Neither supports a speed claim.

Both ports adopted the helper. The GBA `arm-iwram` synthetic workload
regressed across three builds (+1.94%, +2.52%, +2.39%; 8, 16 and 12 pairs).
In the last comparison A/A was +0.32% and updating the dependency alone
was −0.42%. Filtering is off in that workload, so this is not a direct cost
of computing the pole. Code layout is a possible explanation, not a proven
cause. We accept this synthetic regression for now to keep one tested
implementation of the Q16 arithmetic across both ports.

## Release comparison after tuning

All 21 synthetic outputs matched the revisions in the survey on every run.
DSP pin `5f9709a`, SDK pin `5f0edbb`, rustc 1.99.0, aarch64-apple-darwin.
In each port build `cargo build --locked --release --example bench` at both
revisions and keep both binaries. The historical PSX comparison instead
uses `--example spu_bench` at `a78c7c2`;
copy it into the baseline checkout and replace `spu.drain_frame(&mut frame);`
with `frame.clear(); frame.extend(spu.drain_samples());` for the old API.
Run without arguments, one port at a time. Warm each binary once, then alternate AB/BA for 12 pairs.
Compare every JSON record's name, frames and complete digest to the first
baseline before dividing elapsed_ns by frames. Digest prefixes below identify
the cases. GB uses 120 frames, others 600. PSX measures 600 windows of 735
pairs through the SPU's public drain, **not** a game, CPU or system frame.
Genesis bar is a fixture. Synthetic frames need not contain audible music.

Times are median ns per frame or window. Change is the median of paired
percentage differences, not the ratio of medians; positive means slower.
The final count shows how often the candidate took longer. These local runs
are exploratory: clock speed varied, and no noise budget is certified.

| Workload | Base | DSP | Change | Slower | Digest prefix |
| --- | ---: | ---: | ---: | ---: | --- |
| gb / DMG HALT LCD off | 5502 | 5519 | 0.56% | 7/12 | `976dce117b35` |
| gb / DMG HALT LCD on | 10139 | 10328 | 2.25% | 8/12 | `194cc9c99d48` |
| gb / DMG busy | 36941 | 37364 | 1.34% | 9/12 | `ba9d780f6ca0` |
| gb / CGB busy 2x | 61622 | 61168 | -0.49% | 5/12 | `0f2f0c796ab4` |
| gb / DMG CPU CB arithmetic | 42058 | 42261 | 0.39% | 7/12 | `fd3fcfb99f07` |
| nes / nrom/render | 51461 | 51219 | -0.65% | 3/12 | `c842c1a9d4d0` |
| nes / nrom/blank | 49455 | 49427 | 0.07% | 7/12 | `17ad80e3f7c4` |
| nes / nrom/cpu-indexed | 42996 | 44187 | 0.23% | 6/12 | `38796ad54574` |
| genesis / bar | digest only | — | — | — | `37dedc2664a7` |
| genesis / sms | 99540 | 99172 | -0.24% | 5/12 | `e2d86807d8ed` |
| genesis / gg | 93075 | 93617 | 0.1% | 6/12 | `39de92214a06` |
| genesis / genesis | 350548 | 352566 | 0.24% | 6/12 | `9d97ebac25c4` |
| genesis / z80-prefix | 63085 | 63240 | 0.35% | 7/12 | `99fdec0628e8` |
| genesis / m68k-ea | 333691 | 332417 | -0.31% | 5/12 | `3c2fee25a7d4` |
| gba / arm-mode3 | 372748 | 365404 | -2.25% | 2/12 | `1ea0c6bb63be` |
| gba / thumb-keypad | 179956 | 179986 | 0.33% | 7/12 | `c1bd793c319f` |
| gba / arm-iwram | 544633 | 528210 | -2.77% | 1/12 | `2ad4fa6976fe` |
| snes / lorom-bg1 | 127416 | 126391 | -1.67% | 3/12 | `c269051efa13` |
| snes / lorom-wide | 155976 | 155824 | 0.32% | 8/12 | `64dd9487b5c6` |
| snes / lorom-65c816-spc700 | 197433 | 197991 | -0.34% | 4/12 | `99a8691d37c4` |
| psx / spu/cd | superseded iterator probe | — | — | — | `4e0dc350e25f` |

The initial GB idle slowdown (+8.57% LCD off) motivated the bounded bias
path. On a further 30 pairs, LCD off was −1.30%, LCD on +0.74%, busy +0.30%,
CGB busy 0.00% and CB arithmetic −0.23%. NES was initially 4.27–4.75% slower;
keeping the reusable vector local to the feedback loop removed that pattern.
GBA keypad was +4.30% and +6.23% on repeat with a resizable vector. A fixed
scratch slice avoided length management and reduced that difference to +0.33%.
These comparisons do not establish an audible improvement or gameplay parity.

## Post-review calibration

The performance SME found that the initial PSX timing measured the iterator,
not the system's whole-frame drain. Discard that timing. The updated example
times each SPU window through the production drain into a reused vector and
hashes the result outside the timer. It retained the pre-port digest.

Repeat the procedure above, first comparing the baseline binary with itself
for six pairs (A/A), then baseline with candidate for twelve (A/B). MAD is
the median absolute deviation of paired percentage changes, in percentage
points. Both timing columns are base / DSP in ns: median trial p95 per
frame, then maximum observed 60-frame sum (PSX: one 735-pair window for
both). These are synthetic workload times, not isolated mixer profiles.
All digests matched; exclude the sub-microsecond bar fixture from timing.

| Workload | A/A MAD | Change | A/B MAD | p95 | Peak window |
| --- | ---: | ---: | ---: | ---: | ---: |
| gb DMG HALT LCD off | 2.14 | -0.24% | 1.77 | 4730 / 4708 | 297292 / 320209 |
| gb DMG HALT LCD on | 0.45 | 0.26% | 1.31 | 8584 / 8625 | 557203 / 590460 |
| gb DMG busy | 1.05 | 0.20% | 0.60 | 34750 / 34875 | 2046539 / 2071458 |
| gb CGB busy 2x | 0.48 | -0.20% | 0.16 | 58792 / 58729 | 3460629 / 3443085 |
| gb DMG CPU CB arithmetic | 0.68 | -0.07% | 0.61 | 39583 / 39542 | 2675085 / 2357579 |
| nes nrom/render | 1.75 | -0.09% | 1.38 | 49417 / 49479 | 3066877 / 3186997 |
| nes nrom/blank | 0.57 | -0.38% | 1.00 | 48875 / 47708 | 3078372 / 2888374 |
| nes nrom/cpu-indexed | 0.99 | -0.60% | 0.67 | 42000 / 41938 | 2584209 / 2766038 |
| genesis sms | 0.59 | 0.05% | 0.48 | 98730 / 98708 | 6192377 / 6089043 |
| genesis gg | 1.00 | -0.74% | 0.54 | 92271 / 92624 | 5566623 / 5766875 |
| genesis genesis | 0.48 | 0.25% | 0.93 | 346646 / 346271 | 20479295 / 20547834 |
| genesis z80-prefix | 2.27 | -0.14% | 2.34 | 62666 / 62916 | 3716958 / 3983999 |
| genesis m68k-ea | 0.39 | 0.51% | 0.73 | 330500 / 333250 | 19692790 / 20952162 |
| gba arm-mode3 | 1.08 | -1.70% | 0.80 | 371875 / 364250 | 23318791 / 21713871 |
| gba thumb-keypad | 0.73 | 0.39% | 0.89 | 180563 / 182104 | 10886626 / 12725162 |
| gba arm-iwram | 0.33 | -2.48% | 0.47 | 536500 / 523438 | 34488085 / 32811499 |
| snes lorom-bg1 | 0.72 | -1.41% | 0.44 | 129229 / 127250 | 7969252 / 7528167 |
| snes lorom-wide | 0.19 | -0.07% | 0.66 | 156771 / 156854 | 9547294 / 9676872 |
| snes lorom-65c816-spc700 | 0.62 | -0.27% | 0.40 | 200792 / 200230 | 13105001 / 13236746 |
| psx spu/cd | 0.65 | 2.86% | 1.03 | 138688 / 142771 | 167500 / 175208 |

PSX was slower again over 30 more pairs (+1.52%, 28/30 slower; medians
132,996 → 135,072 ns). Retain the bounded queue for this branch: the
difference is about 2 µs per 735 pairs, and a split-slice copy trial was
worse (+3.96%). This is a cost, not a speedup. Measure whole-machine
playback before deciding on any further tradeoff.

### PSX direct submission follow-up

At `2b223af` (baseline `a78c7c2`), the SDK borrows the SPU batch before
clearing the queue. Standalone `System::run_frame` still retains a copy for
`audio()`. This removes one staging buffer from SDK playback, not a change
to the mix. Compare the same `spu_bench` harness on both builds, using the
old `drain_frame` on the baseline and the borrowed batch on the candidate.
The 600-window digest matched. Median paired change was −0.34% (24 pairs,
MAD 0.86 percentage points; ten A/A pairs had MAD 0.92).

On the first fast NTSC route (4,920 frames), the complete PCM digest and
3,625,935 stereo pairs matched. Whole-core time changed by −0.40% (12 pairs,
MAD 0.95 points; six A/A pairs had MAD 0.38). Neither result establishes a
speedup. The reason to keep this path is the eliminated copy.

## Frozen verification of the experimental branches

| Port | Local commit | Matched | Frames | Lock SHA-256 prefixes in suite order |
| --- | --- | ---: | ---: | --- |
| GB | `d78c475` | 59 | 289,663 | v1 `5c936cdba00a`, cgb-v1 `47dc62b93258`, v2 `7043bc9a9f54`, cgb-v2 `f68101d9419a` |
| NES | `8e9ca67` | 57 | 307,776 | ntsc `99bab0057e6b`, tas `b4b04dc19cd2` |
| Genesis | `2719c33` | 100 | 214,720 | sms `d2bf091a52f1`, gg `f180bc72ee51`, genesis `aa7d069672b1` |
| GBA | `af8820e` | 50 | 148,680 | gba `30632fa98101` |
| SNES | `d00ac87` | 50 | 106,560 | ntsc `6716a552f653` |
| PSX | `a78c7c2` | 20 | 114,720 | ntsc `41d455d3cb67`, ntsc-wipeout `ccd1e6efdabb` |

Zero differing or blocked routes. Use each port's tracked suite pins for full
hashes. All compared video, audio and AV; GB also system RAM, PSX system RAM
and saves. GB includes 48 compatibility routes beyond acceptance. Run
`mise run verify:full` in GB, NES, GBA and SNES, plus GB's compatibility
group. Genesis and PSX used `mise run verify` plus acceptance transitions
and the configured save suites. These extra gates passed with some skipped
probes; not every route exercises a changed save. Making the PSX drain public
for the benchmark left the verified release export byte-identical.

The arithmetic and state SMEs found no parity blocker. Keep the existing
GB multi-write policy, GBA's bounded internal drain and the experimental
split pins. Before merging, align pins and reverify, instrument steady-state
allocation counts and check device playback. No hardware or listening test
was performed.

For follow-up measurements of alternate **core** settings and the enhanced NES
and Genesis paths, see [Audio quality on frozen routes](audio-quality.md).

## Playback is a separate experiment

At SDK `81c14da`, capture little-endian signed i16 pairs and per-step counts at
`retroflux-core::AudioSink`, before playback. Lab conformance hashes samples;
the suite bench discard sink alone cannot establish equality. In
`retroflux-audio/src`, `sound.rs` handles opening silence and rate changes,
`resample.rs` streams f32 through a variable-ratio sinc converter retaining
partial chunks, and a ring feeds the device callback. Measure CPAL desktop and
SDL handheld separately. In the current [Android host](../apps/retroflux-android/src/activity.rs),
`retroflux_frontend::playback::Game` loads a separate libretro package;
`device-audio` enables [CPAL output](../crates/retroflux-frontend/src/playback/worker.rs). Device tests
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
Do not unify these by changing the ordering. Keep sample phase and filter
history in the machine. Averaging a held level over each output sample is
not a substitute for an existing band-limited kernel.

Use the [DSP performance gate](#dsp-performance-gate) for ROM-free arithmetic
and stereo staging probes. These measure primitives, not a whole sound chip.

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
