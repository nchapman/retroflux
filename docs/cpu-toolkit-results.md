# CPU toolkit adoption results

Local checkpoints for the [six-slice plan](cpu-toolkit-plan.md). Revisions
refer to the respective repositories on `feature/cpu-toolkit`. No new
recordings were generated.

## 1. Instruction maps

Checked maps became the only execution path at SDK e68ef87 (6d6f40d
for the first four replays; e68ef87 only removed formatting from the
generated impossible arm to support const decoders). Ran mise run check,
workspace tests, release all-features tests, release benchmark builds and
Lab frozen replay. Single before/after workload samples verified matching
digests; timings are exploratory, not controlled estimates.

| Guest | Revision | Matched routes | Sample elapsed time change |
| --- | --- | --- | --- |
| GB | e0fa015 | 59 | DMG +0.68%, CGB −1.68% |
| Genesis | bac3ecb | 100 | SMS −11.77%, GG −1.25%, MD +4.27% |
| NES | d073872 | 57 | NTSC +1.47% |
| GBA | ce1a544 | 50 | +17.74% |
| SNES | 8e0bcf9 | 50 | NTSC −0.85% |
| PSX | bf338b6 | 20 | 120-frame boot −6.02% |

The SNES boundary fetch now uses the actual 65C816 width. Frozen SPC700
register, timing and RAM signatures from 0bbe1f6 cover every opcode;
single-cycle replay separately checks suspension. NES tests check
unofficial composite and indexed store effects as well as cycle counts.
No retained test interpreter is needed.

## 2. Arithmetic and flags

SDK `9860adb` exposes `add_flags` and `sub_flags`. Use the operand's actual
width for overflow; the mask only selects an intermediate carry or borrow.
The 68000 selects the width first. The Z80 consumes true borrows, the
2A03 and ARM invert them, and both SNES processors add the complemented
operand to obtain no-borrow carries directly. Decimal correction, parity,
multiply latency and exception delivery stay local.

| Guest | Revision | Matched routes | Sample elapsed time vs. Slice 1 |
| --- | --- | --- | --- |
| GB | 0f556cd | 59 | DMG +1.28%, CGB +0.48% |
| Genesis | 9082127 | 100 | SMS −0.58%, GG −4.57%, MD −3.29% |
| NES | df97568 | 57 | NTSC −1.13% |
| GBA | bcead52 | 50 | −2.97% |
| SNES | 3042e67 | 50 | NTSC +1.70% |
| PSX | 85be18a | 20 | 120-frame boot −8.27% |

The GBA sample reproduced a regression relative to the original interpreter:
+16.38% for Slice 1 and +17.49% for Slice 2 (three-run medians on the
same 3,360-frame route). Dropping unused low selector bits alone still
cost +15.86%. These are route-specific results, not a whole-suite estimate.
GBA now preserves carry on Thumb LSL #0 and includes it in ARM
scaled-address RRX. The unpublished guest's `arm::ops` helpers changed
without compatibility wrappers; the BIOS copy loops use the new signature.

## 3. Addressing and memory order

At SDK `b26a31f`, NES dummy reads and wrapping pointers and SNES emulation
direct-page indexing use `add_in_page`. A resolved operand is a small guest
value, not a shared read/write trait: the Z80 keeps the indexed displacement
stable, the 68000 retains the access size, and the 65C816 pairs addresses
with their wrap rules. The SPC700 now wraps direct-page pointer reads at
$FF on both pages. R3000A partial accesses keep the actual strobe width.

GBA profile counters on the affected route agreed between the baseline and
Slice 2: 43,616,527 ARM and 82,183,745 Thumb dispatches, including 43,369,370
ARM IWRAM dispatches. Masking the selector still cost +14.34%; splitting
the same checked Thumb map into eight major families measured −0.12%
in an isolated Slice 1 build. This motivated `#[decoder(16, group = 3)]`.
The integrated GBA build measured −0.46% vs. the original on that route,
with a separate grouped Slice 2 build at +0.18% (three-run medians).
The identified slowdown did not reproduce after grouping on this sample.

| Guest | Revision | Matched routes | Sample elapsed time vs. Slice 2 |
| --- | --- | --- | --- |
| GB | 6f15375 | 59 | DMG +8.24%, CGB +2.82% |
| Genesis | 866072a | 100 | SMS +3.69%, GG +3.66%, MD +0.78% |
| NES | 2459f6e | 57 | NTSC +2.26% |
| GBA | 1584ec1 | 50 | −14.04% |
| SNES | 67d6049 | 50 | NTSC −0.20% |
| PSX | 78f13c0 | 20 | 120-frame boot +0.74% |

## 4. Control flow, timing and retirement

At SDK `b26a31f`, the same checked maps serve normal and optimized
execution. For ARM this meant removing a second IWRAM dispatch loop's
independent opcode decisions, not removing deferred pipeline publication.
MSR switching to Thumb without a refill now exposes both halfword offsets:
the new IWRAM test got 2 instead of 3 before the fix. Checks and all 50
GBA replays passed again after it. The earlier early-return guard in
`set_execution_mode` already skipped mask updates after installing T.

| Guest | Revision | Matched routes | Sample elapsed time vs. Slice 3 |
| --- | --- | --- | --- |
| GB | 081aa1c | 59 | DMG −0.76%, CGB −1.96% |
| Genesis | cd395b5 | 100 | SMS +3.05%, GG −2.87%, MD −0.44% |
| NES | 585e6d3 | 57 | NTSC +0.25% |
| GBA | 14d89c8 | 50 | +10.13% |
| SNES | 4f51995 | 50 | NTSC +4.28% |
| PSX | f512660 | 20 | 120-frame boot −2.02% |

Three alternating pairs for GB and GBA (median per route), one elsewhere.
An initial DMG +20.36% did not repeat. The GBA regression did, motivating
further work on the shared dispatcher. The samples are not suite timings.

No universal retirement API: the SM83 defers IME, the Z80 can interrupt a
repeating ED instruction, the 68000 charges a delayed interrupt before base
cycles, and even an untaken R3000A branch creates a delay slot. The 65C816
must restore fetch mappings across block-move retries; the SPC700 suspends
between timed steps. NES idle batching shares the branch test and page
penalty with execution. Preserved differences from the pinned references
include displacement reads on untaken SM83 and 2A03 branches, live rather
than saved I for 2A03 IRQ polling, and GBA STM base-in-list and empty Thumb
LDM writeback behavior. Frozen agreement does not settle these edge cases.
