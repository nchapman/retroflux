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
