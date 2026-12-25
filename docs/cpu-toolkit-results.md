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

## 5. Verification and semantic reuse

SDK `725bad6` adds `operand_cases` for boundary values and incoming states,
including a pending load on PSX. The common iterator also drives exhaustive
byte checks. Tests rebind the **calculation**, not a recorded CPU or bus.
For example, 2A03 BIT checks both real addressing forms and evaluates the
same flag helper with symbolic inputs against an independent N/V table.
The recorder never decides whether to fetch or retire an instruction.
Preserve those boundaries even if a future compiler lowers the arithmetic.

| Guest | Revision | Matched routes | Sample elapsed time vs. Slice 4 |
| --- | --- | --- | --- |
| GB | e5c2805 | 59 | DMG +0.38%, CGB +0.08% |
| Genesis | 33e2f56 | 100 | SMS +4.13%, GG +4.36%, MD −1.41% |
| NES | 1f319e3 | 57 | NTSC +0.23% |
| GBA | b45a09e | 50 | −0.62% |
| SNES | 5af779b | 50 | NTSC −0.47% |
| PSX | 3803d80 | 20 | 120-frame boot −0.53% |

One pair except GBA (three-pair median; a −68% sample under load did
not reproduce). Each round used the guest check task, locked workspace
tests, release all-features tests, and frozen replay. Timings during
integration are smoke tests only. No new holdouts or network play.

## 6. Consolidation

Slice 6 used SDK and Lab pin `7acdbb24bb406b2a426a9c1ad5082a7c3d2a9a0d`.
SM83 carry, Z80 carry and 68000 extend now use
`Expr::wrapping_bit` rather than width-dependent shifts or rotations.
This lowers to existing nodes. No new backend, instruction representation
or execution switch is needed. Status packing and carry polarity still
belong to the guest. See [writing a CPU](authoring-patterns.md#write-a-cpu).

### Dispatch audit

| Processor | Execution root in guest source | Optimized execution |
| --- | --- | --- |
| SM83 | `cpu/mod.rs` → `cpu/decode.rs` | Single step and frame loops share specialized dispatch, CB map and retirement. |
| Z80 | `z80.rs` → `z80/toolkit.rs` | Prefix loop selects base, ED or CB; indexed CB uses the same result logic. |
| 68000 | `m68k.rs` → `m68k/decode.rs` | Timing checks legality before nested control, ALU and address maps. |
| 2A03 | `cpu.rs` → `cpu/dispatch.rs` | Disabling idle batching still reaches the same specialized byte map. |
| 65C816 | `cpu/mod.rs` → `cpu/table.rs` | Guarded port polling now passes the selected register and width directly to comparison. |
| SPC700 | `apu/smp.rs` → `PROGRAMS` | Const decoder emits step handlers shared by single-cycle and batched schedules. |
| ARM7TDMI | `arm/mod.rs` → `arm/a32.rs` or `arm/t16.rs` | IWRAM uses the ARM map; early Thumb branches resolve before sequential fetch. |
| R3000A | `cpu.rs` → `cpu/toolkit.rs` | Six-bit selectors route to checked primary and special maps, retaining the full word. |

The ARM map now separates register extensions before selecting the
shifter form. This avoids emitting three copies of status classification
in the IWRAM hot loop. The R3000A derives MMIO dispatch from bus arrival,
using the same device wait for elapsed time and the SPU/serial strobe.

### Final checks

`mise run check` includes locked workspace tests in Retroflux. Also ran
release tests with recording for the CPU crates. In each guest, ran
`mise run check`, locked workspace tests, release all-features workspace
tests, release benchmark and export builds, Lab doctor and frozen candidate
verification. Reset and full-context replay cover acceptance inputs;
GB also has 48 compatibility routes outside that set. Save counts below
are **exercised** ownership probes in dedicated save runs, not every
route that was scanned. NES has separate persistence tests. The GB save
command was rerun without the unsupported `--group` option.

| Guest | Baseline | Final | Frozen | Reset and restore | Saves | Release bench text, KiB |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| GB | 5c29383 | 0533b4a | 59 | 11 | 6 | 1136 → 1152 |
| Genesis | fe4680d | 75f6224 | 100 | 100 | 6 | 928 → 944 |
| NES | ca73584 | 797337c | 57 | 57 | — | 928 → 928 |
| SNES | 0bbe1f6 | 741d70c | 50 | 50 | 1 | 1152 → 1136 |
| GBA | e1328bb | 77aed1a | 50 | 50 | 29 | 832 → 832 |
| PSX | 79b3c06 | ae58e44 | 20 | 20 | 18 | 800 → 816 |

All 336 frozen routes matched with no failures or blocks. The 288
acceptance routes exercised reset and full-context restore; 60 exercised
save ownership in save discovery. Native/export coverage includes GB
frame parity, Sega system switching, NES snapshot and battery behavior,
SNES counter-cartridge restore, GBA export parity and PSX cross-restore.
Ran all four ignored PSX firmware/disc tests separately in release mode
with trusted inputs, including BIOS display mode changes. This is not
a claim that every optional test ran: for example the GB private sample
ROM checks and shared windowed frontend tests were outside this campaign.

Review found the MSR mask issue described above. The NES review expected a
production recording decoder, which would contradict the design: the
recorded BIT calculation and concrete execution have independent checks.
The last GBA review returned no findings but its automated test-coverage
lens failed. Manually checked the operand-form matrix and the shared SBC
calculation, then ran the integrated tests and replay.

### Whole-machine performance

Apple M4 Max, macOS 27.0.1 arm64, Rust 1.99.0. Compared the default
release `bench` examples, without profiling, from the historical commits
above and the final builds. Text sizes are rounded Mach-O segments from
`size`, not isolated CPU code. For each suite, ran the same private
`--workload` input on the baseline then the candidate. Checked route
identity, frame count and digest, including the benchmark's untimed
verification pass. Numbers are elapsed time changes in percent, not FPS:
positive is slower. Total compares sums, median weights routes equally.
The last column repeats the slowest initial delta by **one-based input
position**, reporting the median of three new pairs in alternating order.

| Workload | Routes | Frames | Median | Total | Range | Worst route repeat |
| --- | ---: | ---: | ---: | ---: | --- | --- |
| GB v1 | 6 | 18,848 | +3.10 | +4.51 | +0.84 to +5.91 | 1: +1.04 |
| GB cgb-v1 | 5 | 18,944 | +1.91 | +2.03 | +0.72 to +3.23 | 3: +1.79 |
| Master System | 25 | 46,470 | −4.42 | −4.85 | −10.54 to +1.05 | 25: −2.98 |
| Game Gear | 25 | 65,940 | −8.57 | −8.79 | −16.30 to −3.23 | 25: −1.42 |
| Genesis | 50 | 102,310 | +0.67 | −0.28 | −13.35 to +5.98 | 9: +4.17 |
| NES NTSC | 50 | 96,000 | +4.85 | +4.78 | −4.73 to +17.85 | 37: +4.97 |
| SNES NTSC | 50 | 106,560 | +1.00 | +0.59 | −5.15 to +7.19 | 37: +7.00 |
| GBA | 50 | 148,680 | +5.96 | +6.09 | −1.59 to +16.09 | 36: +11.50 |

All 261 workload digests matched (603,752 frames). This subset excludes
GB compatibility and NES TAS inputs. PSX uses a separate 120-frame boot
benchmark, not gameplay: −3.72% over five alternating pairs with matching
digests. Its 20 gameplay checks are frozen replay, not throughput results.

The sampled GBA route improved 3.15% against Slice 5 but was still 7.02%
slower than the historical build (three pairs each). Repeating the middle
route alone also missed larger slowdowns on SNES (+1.43%) and NES (+2.15%).
These are development-host measurements, not confidence intervals. Ran
the benchmark suites serially; some guest work continued during the first
pass. The initial 211-route batch took 6m57s. Repeating selected positions
took 89s. The GBA pass and initial GBA/PSX samples took 187s together.

Synthetic probes also matched digests. Three-pair median changes:

- GB (120 frames): DMG HALT LCD off/on +0.99/+1.67%, busy DMG/CGB
  double speed +8.25/+10.02%.
- NES (600 frames): NROM render/blank −2.16/−2.30%.
- SNES (600 frames): LoROM BG1/wide +4.35/+3.91%.
- Sega (600 frames): bar/SMS/GG/Genesis −0.52/−4.09/−4.91/+4.13%.
- GBA (600 frames): ARM Mode 3 −5.94%, Thumb keypad +5.71%.

The busy loops, GBA, and individual SNES and NES outliers remain targets
for profiling. Neither a fast synthetic probe nor an aggregate gain
establishes parity on every route. Keep tuning the checked path, not
a second interpreter.

## 7. Authoring polish

All six guests used SDK and Lab pin `ae7e1ff292605f7fd6fc2f95829c336efa14db13`.
See [authoring patterns](authoring-patterns.md#choose-a-dispatch-shape)
for dispatch choices, carry conventions and migration from the pilot API.

Incomplete maps report the lowest uncovered word. The macro checks field
names against parameters and earlier `let` bindings, including destructuring.
In Thumb, only `1100` selects a block transfer; the sequential map rejects
`1101` because issue handles that prefix before pipeline advance. ARM SBC
now takes a carry predicate, and R3000A SUB mirrors ADD without requesting
borrow flags. Both keep writeback and traps in the guest.

The following lock SHA-256 prefixes identify the same frozen inputs as
Slice 6. See each guest's tracked suite pins for full digests.

| Guest | Revision | Matched | Locks |
| --- | --- | ---: | --- |
| GB | 6e0c3f0 | 59 | DMG `5c936cdba00a`, CGB `47dc62b93258`; compatibility DMG `7043bc9a9f54`, CGB `f68101d9419a` |
| Genesis | c1ae616 | 100 | SMS `d2bf091a52f1`, GG `f180bc72ee51`, Genesis `aa7d069672b1` |
| NES | bd54e62 | 57 | NTSC `99bab0057e6b`, TAS `b4b04dc19cd2` |
| SNES | 4a19639 | 50 | NTSC `6716a552f653` |
| GBA | 33fcbc5 | 50 | GBA `30632fa98101` |
| PSX | d846c1c | 20 | NTSC `41d455d3cb67`, Wipeout `ccd1e6efdabb` |

Repeated the Slice 6 checks: 336 routes matched, none failed or blocked,
288 passed reset and restore, and 60 exercised save ownership. All four
additional PSX firmware and disc tests passed. Compared with Slice 6,
all 261 workload digests, 14 synthetic probes and the separate 120-frame
PSX boot digest matched. Benchmarks overlapped replay, so these are
output checks, not new timing measurements.

## 8. Decoder profiles and ARM fetch

Use the [decoder profiling workflow](profiling.md#profile-a-cpu-decoder)
for new CPU work. SDK `393598ad52662743dee2818cb228a7b747fc26f3` adds
a guest-gated counter at the selected row, not a second classification
pass. GBA is the first consumer. Other guests keep the Slice 7 pin.

### Measure work first

At GBA `33fcbc5` plus the profiling changes, captured frames 1201–1680
of all 50 frozen routes with one timing trial and a separate instrumented
pass. Reproduce from the configured guest with a fresh output path:

```sh
mise run profile -- --first 1201 --frames 480 --trials 1 --output target/profiles/arm/capture.json
mise run lab -- profile breakdown --input target/profiles/arm/capture.json --counter dist.cpu.arm.family.Data
mise run lab -- profile contrast --input target/profiles/arm/capture.json \
  --counter cpu.arm.dispatch --counter cpu.thumb.dispatch --frames 120 --tolerance-pct 5
```

Across 24,000 frames, 93% of ARM dispatches used IWRAM and 72% selected
the Data row. These are separate counts, not a joint distribution.
On every frame ARM family counts plus failed predicates equalled ARM
dispatches; Thumb issue counts equalled Thumb dispatches and the issue
fallback equalled the sum of sequential family counts. Folded iterations
are separate. Use the dispatch counters' drill-downs in Lab to see these
groups. The capture timings were not used to claim a speedup.

### Test a prediction

The ARM64 release loop tested the fetch region again after ordinary
arithmetic. Only an instruction that publishes the queue can change
region or execution mode. Keep the event deadline check every iteration,
but check those transitions after publication. Use the same IWRAM fetch
helper for sequential and published reads, preserving the latched mask,
offset and read order. See mGBA `26b7884bc25a5933960f3cdcd98bac1ae14d42e2`,
`src/arm/arm.c` (`ARMStep`, `ARMRunLoop`) for fetch and predicate order.

Prediction: more benefit at positions 28 and 36 than 40, selected by
workload order before tuning. Below, work counts are window means per
frame; times compare **whole recordings** in release builds without
probes. Negative means faster. Each delta is the median of six paired
elapsed time changes, alternating order, against `33fcbc5`.

| Position | IWRAM ARM | ARM Data | Thumb | Elapsed change |
| ---: | ---: | ---: | ---: | ---: |
| 28 | 43,140 | 33,008 | 14,017 | −2.55% |
| 36 | 23,957 | 18,561 | 10,695 | −3.58% |
| 40 | 2,387 | 2,978 | 84,306 | −0.65% |

Compared GBA `f75a9c1` with `33fcbc5` on the Slice 6 host, Rust 1.99.0.
Both release bench binaries had 832 KiB text segments. One pair across
50 routes (148,680 frames) gave −2.31% elapsed overall and −2.49% at
the median route. 47 were faster. Changes ranged from −6.19% to +0.81%.
The slowest 60-frame window fell 2.17% at the median route. One suite
pass is a screen, not a confidence interval.

Repeated the three slower positions, the biggest gain and the largest
slow-window increase with four alternating pairs. Median elapsed changes:
30 +0.91%, 32 −0.73%, 42 +0.41%, 3 −4.31%, 31 −0.72%. Position 31's
worst-window delta shrank from +3.11% to +0.81%. Eight further pairs
on 30 and 42 gave +0.11% and −0.41%, respectively, both spanning zero.
No consistent large regression emerged; keep those controls in future
rounds.

A version that moved the general fetch's offset calculation inside the
region branches measured +1.41% on the ROM-only ARM Mode 3 probe. Kept
the common offset calculation in front of region selection. Twelve new
alternating pairs gave +0.86% on Mode 3 and −0.35% on Thumb keypad.
Both ranges crossed zero. Neither synthetic program executes the IWRAM
loop; treat these as controls, not evidence of a win there.

All workload and synthetic digests matched. Repeating the instrumented
pass preserved all 49 series on all 24,000 frames. Guest checks, locked
workspace tests, release all-features tests and all 50 frozen routes
passed, including 50 resets and restores and 29 exercised save ownership
checks (lock SHA-256 `30632fa98101dd4b0efe891cc5ffff34620cb5453cf3b7fa245c69764d663cf9`).
No new holdouts. These comparisons are against the polished toolkit, not
the pre-adoption interpreter. Next, separate shift and operand forms
within Data before choosing another ARM optimization.

## 9. ARM data processing: keep the existing release path

GBA `d889810` adds `--arm-detail` to the profile task from §8. Select
`dist.cpu.arm.family.Data` in Lab to see the recipe. Normal captures
advertise the three groups as unmeasured. The detail capture records
zeroes for measured but unused rows. See the guest's
`docs/quality.md` for commands and encoding rules, and mGBA
`26b7884bc25a5933960f3cdcd98bac1ae14d42e2`, `src/arm/isa-arm.c`
for shift counts, PC reads and shifter carry.

In the same 24,000-frame window, **230,321,388 of 313,952,427** Data
selections reached the arithmetic/logic decoder. The rest include
multiplies, status accesses and BX. The following distributions have
the same denominator, not independent event counts:

| Distribution | Share of ALU entries |
| --- | --- |
| Operation | ADD 39.82%, SUB 16.04%, BIC 13.77%, MOV 12.93%, other 17.44% |
| Operand | Fixed shift 28.69%, plain register 27.95%, rotated immediate 21.69%, unrotated immediate 21.45%, register-specified shift 0.22% |
| Flag path | Keep 66.74%, set 33.26% |

These counts cannot tell us how often ADD took a particular operand.
A register shift by zero still costs a cycle and changes PC operand
reads. Treating those rules as cold seemed promising. Moving the
variable shift out of line shrank the IWRAM loop but didn't reliably
reduce elapsed time. An early return for plain registers was slower
on all four pilot routes (positions 3, 39, 36 and 40; two alternating
pairs). Grouping the high-aligned ALU selector by its first two bits
also lost on positions 3, 36 and 40 with the shift split in place.
These are short rejection screens, not precise estimates. No runtime
variant was retained.

The ARM64 release benchmark's `__TEXT,__text` section matched `f75a9c1`
byte for byte. Treat timing variation between those builds as noise,
not as an optimization (even the suite pair showed −2.25% elapsed). Both synthetic probes (12 alternating pairs)
and the 50-route benchmark (148,680 frames) matched baseline digests.
All 49 pre-existing series matched §8 frame by frame. A second detail
pass reproduced all 72 series and all 50 digests. On each frame, the
three new totals agreed and did not exceed Data.

Guest checks, locked workspace and release all-features tests passed.
The acceptance lock was unchanged from §8: 50 route matches, 50 resets,
50 restores and 29 exercised save-ownership checks, no failures or
blockers. No new holdouts.

## 10. Selector and recorded flag audit

All six guests pin the CPU toolkit, SDK and Lab to
`e06995439b1b34cd99218abf67a425bdcdecceb3`. Checked the locked native and
libretro dependency graphs separately: all eight CPUs use the same macro
revision, and only the test graphs enable `record`. At this checkpoint the Android player
still pinned published GB `981b24a`; all 14 tests of the then-native player also
passed with the new GB substituted in an isolated checkout. That is a
host integration check, not an Android device run.

The decoder selects on the bits that at least one row tests, separately
inside each prefix group. Operands, sparse guards and fallback bodies
still see the original word. That lets the 68000 effective-address maps
ignore upper bits without a second guest API. It doesn't guarantee a jump
table. The 68000 `AddSub` row spans two lines and cannot use `group = 4`
as written. The Z80 consumes timed prefixes before dispatch and checks
that only those four bytes are missing from its base map. ARM checks
conditions before its family map; Thumb groups its sequential map.
R3000A uses byte maps for six-bit selectors.

Two suspicious encodings matched the pinned sources. In mGBA `26b7884`,
[`isa-thumb.c`](https://github.com/mgba-emu/mgba/blob/26b7884bc25a5933960f3cdcd98bac1ae14d42e2/src/arm/isa-thumb.c#L235)
times MUL using the old destination. The Thumb test now swaps `1` and
`0x100` to distinguish two cycles from three with the same product. In
Beetle `0e58788`, `mednafen/psx/cpu_run.h` accepts both COP0 branch
selectors 8 and 12, and tests REGIMM by parity with link only for 16 and
17. The existing PSX instruction tests already cover those aliases.

Keep the SM83 whole-step wrapper: specializing the base map instead and
sharing retirement slowed the DMG and CGB busy loops by 4.89% and 5.52%
respectively over 40 alternating pairs. The 2A03 already specializes
individual opcode families. Its release `BusView::execute` disassembly
matched the previous pin after normalizing Rust symbol hashes. The 65C816
uses direct rows; the SPC700 builds a const table so it can suspend between
bus operations. No common retirement policy was introduced.

For recorded addition and subtraction, evaluating overflow alone now
reads the two operands and the incoming bit once each, down from three,
three and two reads. This shares the operation, not a cache across output
evaluations. No change to concrete guest flag conventions was needed.

Compared locked release builds against the previous pins (`393598a`
for GBA, `ae7e1ff` elsewhere). All 261 native workload digests matched
(603,752 frames), as did 14 synthetic probes and the separate PSX boot.
The digest pass overlapped other work. In a separate timing screen the
median paired elapsed changes across the synthetic and boot probes ranged
from −2.70% to +1.64% (16 alternating pairs for GB, eight for PSX, ten
elsewhere). Six pairs each on GBA positions 3, 36 and 40 and Sega positions
1, 50 and 100 ranged from −1.05% to +1.46%. These small samples don't
establish a suite-wide speedup.

Ran `mise run check` in Retroflux and each guest, CPU release tests with
recording, and locked workspace and release all-features tests in the
guests. Built release exports and ran Lab doctor, frozen comparisons,
acceptance transitions and configured save discovery. The [§7 lock
prefixes](#7-authoring-polish) are unchanged. All 336 routes matched (288
acceptance plus 48 GB compatibility), with no failures or blocks. All 288
acceptance routes passed reset and full-context restore. Save counts are
exercised ownership probes, not scanned routes. All five ignored PSX
tests also passed in release mode; GB private sample tests were not run.

| Guest | Revision | Matched | Reset and restore | Saves |
| --- | --- | ---: | ---: | ---: |
| GB | `8307c87` | 59 | 11 | 6 |
| GBA | `e7eac29` | 50 | 50 | 29 |
| Genesis | `bf1382a` | 100 | 100 | 6 |
| NES | `46eaf65` | 57 | 57 | — |
| SNES | `9d6b553` | 50 | 50 | 1 |
| PSX | `b19b54f` | 20 | 20 | 18 |

## 11. Cross-core performance gate

The [gate](cpu-performance.md) adds five toolkit probes and new guest CPU
loops to the [pinned matrix](../tools/cpu_gate/matrix.toml). It exposed two
separate effects on macOS ARM64 with Rust 1.99.0:

- With different paths for the two CPU dependencies, even identical source
  produced different text sizes and apparent 68000 regressions of 6.57% and
  5.99% over 24 pairs. Rebuilding fresh sources at the same paths, still with
  independent targets, gave equal text sizes and no confirmed slowdown in
  the control. Do not interpret the original comparison as a toolkit delta.
- With the expanded harness, comparing actual guest pins also showed a cost.
  Ten pairs of `87ea52a` against `c1ae616` measured +10.65% on the Genesis
  ADDQ loop and +7.54% on `m68k-ea`. Keeping the large opcode map out of
  `step` (`1e653ec`) reduced these times by 9.07% and 5.47% versus `87ea52a`.
  A separate ten-pair run versus `c1ae616` measured +1.29% and +0.29%.
  Text size alone would have missed the improvement: the section grew by
  64 bytes in the prototype. These are benchmark-specific results, not a claim about
  performance across all games.

With that change, five pairs on Sega workload positions 1, 25, 50, 51 and
100 ranged from −0.85% to +0.56% versus the unmodified probe build. Digests
matched. All 100 Sega frozen routes, resets and restores and six save probes
passed with unchanged locks.

The final `cpu:verify` run compared `008db18` with the `e069954` toolkit
using six alternating pairs per case: five microbenchmarks, 21 guest probes
and eight frozen samples. All digests matched. The only watch was the PSX
integer loop (+1.39%); a separate 24-pair comparison measured −0.25%. No
case met the regression threshold. Median paired changes on the eight timed
routes ranged from −1.58% to +0.73%. All 336 frozen comparisons, 288 resets
and full-context restores, and 60 exercised save-ownership checks passed.
These results are for macOS ARM64, not an x86-64 or Linux validation.
