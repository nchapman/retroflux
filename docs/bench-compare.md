# Compare native frame times across revisions

Run the port’s `bench:compare` task from the **root of a trusted emulator
Git checkout**, not the Retroflux workspace. Check `mise tasks` and
`mise.toml` first: the task selects the pinned Lab and supplies the port’s
harness files and flags. It builds and runs native code from **both**
revisions. Use an idle Unix machine, Python 3.9+, Git, tar and the port’s
Rust toolchain. Keep the worktree and inputs unchanged throughout the run.

For example, in a configured GBA or NES checkout, run the synthetic probes
without games:

```sh
mise run bench:compare -- --base HEAD --pairs 4
mise run bench:compare -- HEAD --pairs 4 --json
```

`HEAD` measures uncommitted changes against the last commit. To compare two
commits, check out the candidate and pass the earlier trusted revision as
`--base` or as the positional revision.

For ports that also support frozen replays, set `WORKLOAD` to the path of
an authorized private [Lab export](projects.md#export-inputs-for-a-native-benchmark).
These commands are equivalent:

```sh
mise run bench:compare -- --base HEAD --workload "$WORKLOAD" --timeout 600
mise run bench:compare -- --base HEAD --workload - --timeout 600 < "$WORKLOAD"
```

The driver reads the export once and sends the same bytes to each process on
stdin. It doesn't copy the export into the build or report. Keep the export,
referenced files, paths and diagnostics private. Review case names before
sharing results. `--timeout` is in seconds per benchmark process (default 120),
not a limit on compilation.

## Call Lab directly

`mise run lab -- bench-compare` does **not** supply the `bench:compare` task’s
extra settings. The [GBA task](https://github.com/nchapman/retroflux-gba/blob/5ce80730089ed766c3cd6918cc1967c525c81c6a/mise.toml#L85-L87)
needs none. The [NES task](https://github.com/nchapman/retroflux-nes/blob/f80c5d39fc7c23ccbdd4ee265be943b5eedea9da/mise.toml#L37-L39)
overlays two compatibility modules. From the corresponding port root:

```sh
# GBA
mise run lab -- bench-compare --base HEAD --pairs 4
# NES
mise run lab -- bench-compare --source examples/compat/mod.rs --source examples/compat/bench.rs \
  --base HEAD --pairs 4
```

## Compiler check

Before measuring, `bench-compare` and [`profile capture`](profiling.md#run-a-native-capture)
ask Cargo for `rustc -vV` in **each build root**, with the same example,
release settings, features and target directory as the build. This checks
more than `rustc -V` in your shell: an archived `rust-toolchain.toml`,
directory override or `.cargo/config.toml` can select another compiler.
Lab compares the full responses (including host), reports the version line
and stops on mismatch. It does not override your compiler. Check both
revisions’ settings, inherited Cargo configuration, `RUSTC` and wrappers;
use compatible trusted toolchains and retry. Matching versions don’t prove
that flags, dependencies or release profiles match. Older port pins may
predate this check; verify the Lab revision in `tools/lab.sh`.

## Reading a comparison

Each pair runs the base and worktree once, alternating AB, BA, AB, BA by
default. Every run must emit the same ordered, nonempty list of distinct case
names with identical measured frame counts and verification digests. A mismatch,
invalid output, failed process or timeout stops the comparison without reporting
partial timings. A digest match checks repeatability of the observed outputs,
not hardware correctness or parity with a reference emulator.

- **Median us/frame** is the median of each run's elapsed time divided by its
  frame count. **Paired change** is the median of `100 × (worktree / base − 1)`
  computed within each pair, not the change between the two medians. Negative
  is faster. Repeat noisy or small differences before drawing conclusions.
- **p50, p95 and p99** are medians of per-run frame time percentiles, not
  percentiles of pooled samples.
- **Slowest window** shows the largest observed window total on each side,
  with the corresponding pair and first measured frame (both one-based).
  The SDK uses 60 consecutive measured frames or the entire shorter case.

`--json` writes one object to stdout with `base` (resolved commit), `rustc`,
`pairs` and `cases`. Each case has `name`, `frames`, `digest`,
`paired_change_percent`, `base` and `worktree`. Each side reports
`ns_per_frame`, `p50_ns`, `p95_ns`, `p99_ns`, `slowest_ns`, `slowest_start`
and `slowest_pair`. JSON durations are in nanoseconds.

## Port contract and older revisions

Put probes in `examples/bench.rs`. The pinned Lab embeds the driver; no
scripts are installed in the port. List any extra harness files in the
port’s `mise.toml`, not the emulator implementation. For example:

```toml
[tasks."bench:compare"]
run = "sh tools/lab.sh bench-compare --source examples/profile/workload.rs"
```

Repeat `--source` for each additional project-relative `.rs` file. Genesis
needs the file above. GB uses `--source examples/support/workload.rs`
and `--weighted` for median total ns/frame and paired change across the
whole workload. `--windows` also passes that flag to both harnesses and
requires `block_ns` (slowest 30-step total, zero allowed for shorter routes).
Pico needs `examples/support/mod.rs` and `examples/support/mixer.rs`.
PSX needs `examples/common/mod.rs` and runs a private boot workload
(`PSX_CHD` and `PSX_BIOS`), not a synthetic probe or `--workload` export.

Lab extracts `git archive` into a temporary directory and overlays the
current example and listed files at their original relative paths. It
builds both sources with `cargo build --release --locked --example bench` in
separate temporary target directories. Each revision retains its own manifest,
SDK pin and lockfile. Use matching SDK measurement implementations to isolate a
core change. If the base predates the required SDK API, use a compatible
baseline; the driver won't silently change dependencies or time an old probe.

The example takes no arguments for synthetic cases or `--workload` to read
private JSON from stdin. Emit one compact JSON object per case on stdout via
the SDK report printer, with `name`, `frames`, `elapsed_ns`, `digest` (64 hex
digits), `p50_ns`, `p95_ns`, `p99_ns`, `slowest_start` and `slowest_ns`. Use
public case identifiers, not filenames. Send diagnostics to stderr and exit
nonzero for invalid inputs or unsupported modes.
