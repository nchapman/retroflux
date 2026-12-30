# CPU performance gate

Use a release comparison, not an assembly snapshot, to decide whether a CPU
change is safe to ship. A smaller function can be slower. A guest-specific
slowdown can also disappear in an average, so each probe gets its own verdict.

## Choose a gate

Run from the Retroflux workspace with Python 3.11+, Git, `objdump` and
the project Rust toolchain. The public [workflow](../.github/workflows/cpu.yml)
runs `mise run cpu:check` on pushes and pull requests. It needs no guests or
private files. It tests both CPU crates, the [microbenchmark](../crates/retroflux-cpu/examples/cpu_bench.rs)
and the gate, runs the release probes twice, checks repeatability and logs text
size and static counts. Hosted runners don't decide timing regressions.

For comparisons, use an **idle trusted host**. Both revisions execute native
code. Never connect a public pull-request job to a machine with private inputs.

```sh
# Quick comparison: current uncommitted toolkit vs HEAD, no guests needed.
mise run cpu:bench -- --guest toolkit
# One guest or the whole matrix against a known good toolkit commit.
mise run cpu:bench -- --base "$BASE" --guest gba --pairs 6
mise run cpu:bench -- --base "$BASE" --json > report.json
# After repinning, also replay every configured frozen project gate.
mise run cpu:verify -- --base "$BASE" --trusted-local --jobs 4
```

`--base` names a local Retroflux commit, **not a guest commit**. `bench`
defaults to `HEAD`; for a committed change specify the earlier revision.
Comparing a clean checkout with itself is useful to measure noise, not to
accept a change. Keep the toolchain, inputs and checkout fixed during a run.
The machine-readable report includes both Git revisions, compiler, guest
pins, per-case digests, frame counts, timing distributions and code metrics.
The default report is Markdown. Keep reports and diagnostics local until
reviewed; don't check them into Git.

## Build the same machine twice

The [matrix](../tools/cpu_gate/matrix.toml) names trusted Git snapshots of
`../retroflux-{gb,gba,genesis,nes,snes,psx,dc,ng}`. Make sure those commits and
locked dependencies are available locally. Some development pins are not
published. Provision the trusted Git and Cargo caches first; comparison builds
run offline. Use the same target and flags as the normal release build.

The runner extracts the same guest revision twice. It stages fresh copies at
identical source paths with separate target directories. Different Cargo
paths alone changed code layout and produced a spurious 6% slowdown in a
same-source 68000 comparison. All eight guests declare `retroflux-cpu`
as a single-line inline table under `[workspace.dependencies]`. Keep that
form when adding a pin. The runner changes only this dependency in each
scratch manifest to a path: Cargo can otherwise ignore a prerelease patch
in favor of the locked stable version. PSX and Dreamcast also use the CPU
through the Git-pinned recompiler. A build-local Cargo patch redirects that
edge to the same path without changing the recompiler. If Cargo keeps a
second copy (for example, an incompatible prerelease), the comparison fails.
The runner checks the parsed manifest edit, both CPU crate paths, single
local copies in the lock, unchanged non-toolkit entries and absence of
`record` in production. Nothing repins the real guests. The same
microbenchmark source runs on both sides. Incompatible baselines fail rather
than silently changing the experiment. All builds finish before timings start.

The probes cover specialized and irregular byte maps, grouped 16-bit dispatch,
sparse 32-bit selection and carry arithmetic. Guest cases include SM83 CB
instructions, ARM IWRAM and Thumb, Z80 prefixes, 68000 addressing, indexed
2A03 RMW, mixed-width 65C816 with a running SPC700, and R3000A load and branch
delays. A microbenchmark frame is a batch of 32,768 steps; PSX uses 94,208
instructions, not a video frame. PSX runs its standalone CPU example, never
the private boot benchmark. Dreamcast times two whole-board interpreter loops:
SH-4 memory accesses and an ARM7 sum observed by the SH-4. Neo Geo times
both CPUs together, checking the 68000 counter and Z80 reply every frame.
The SDK `bar` cases alone cannot satisfy either board's required probes.
None of these measures generated-code throughput.

For **guest code changes** also use the guest's [native comparison](bench-compare.md)
against its previous commit. The cross-core gate deliberately holds that code fixed.

To time gameplay, use `--guest NAME --workload FILE` with a trusted, verified
[Lab workload](native-workloads.md). Reuse the same file for both builds.
Only GB, GBA, Genesis, NES and SNES accept native workloads here.
Use `--timeout` to raise the default 120 seconds per invocation for long runs
(up to one hour). Request 2–200 initial pairs. Builds have a separate 30-minute
limit per command, and each Lab operation has an hour.
`bench` defaults to synthetic probes. `verify` also times the first frozen
route in plan order for each suite in the matrix's `samples` lists:
GB `v1` and `cgb-v1`, GBA `gba`, Genesis `sms`, `gg` and `genesis`, NES and
SNES `ntsc` (eight routes). Select suites **before** v1 export: the Genesis
acceptance group also includes Sega CD, which needs firmware. This selection
limits native timings only, not Lab acceptance. Matching digests are not
proof of reference parity.

## Interpret a result

- **Exit 1**: incomplete comparison, build, input, digest or replay failure.
  No partial timing report. Invalid CLI arguments use argparse's exit 2.
- **Exit 2 with a report**: at least one confirmed regression. Investigate it
  before proceeding. Don't hide a slow case by averaging across CPUs.
- **Exit 0**: no confirmed regression. Check `watch` and `noisy` cases before
  accepting borderline changes. Re-run with more pairs on an idle machine.

After one warmup per side, runs alternate AB/BA. Each invocation must repeat
case order, frame counts and digests. The statistic is the median paired
percentage change in elapsed time; positive is slower. MAD is median absolute
deviation in percentage points. A median slowdown of 1% starts a watch. An
initial slowdown of at least 3% triggers one independent confirmation batch
of twice the initial pair count (at least four) for the whole executable.
Both batches must separately meet all of these conditions to block:

- Median slowdown at least 3% and greater than twice MAD.
- At least 75% of pairs slower by 1% or more.
- Median baseline elapsed time at least 10 ms for that case.

Reported medians pool measured pairs, never warmups. These are conservative
screening rules, not confidence intervals. Calibrate with same-source runs
on each host. Keep results from different CPUs, compilers and OSes separate.

A text-section increase over 10% is advisory. JSON includes whole-executable
static branch and call counts where supported, **not** executed instructions
or spill counts. On Linux `--perf --json` requests a separate digest-checked
`perf stat` run for cycles, instructions, branches and misses in user mode.
It requires working PMU permissions and counts the entire process including
verification. A core's [play profile](pgo.md) goes stale with these changes:
record it again, or compare both sides without one. Use [profiles](profiling.md) and disassembly of the affected
loop to investigate, not as byte-for-byte acceptance criteria.

## Repin and verify

1. Run `cpu:check` and the full `cpu:bench` against the previous toolkit.
   Record the base and explain any reproducible cost or fix it first.
2. Commit the toolkit. Align the eight guests' SDK, CPU, lockfile and Lab pins,
   run guest checks and commit. Update the matrix to those guest revisions.
3. Run `cpu:verify` with explicit `--base` and `--trusted-local`. This requires
   clean tracked guest files at the matrix revisions, matching CPU sources
   and one shared SDK/Lab pin. It repeats the probe comparison, builds the
   pinned Lab and release exports, and runs doctor, acceptance, GB compatibility,
   reset/restore and configured save discovery. The published GB Android pin
   is independent. Private verification requires the authorized local TOMLs,
   frozen locks and native dependencies (currently macOS ARM64). Dreamcast
   uses `retroflux.macos.toml`; neither DC nor NES has an acceptance save suite.
   Only Lab replay workers use `--jobs`. No gameplay is generated or uploaded.
