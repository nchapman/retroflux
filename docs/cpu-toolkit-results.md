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
