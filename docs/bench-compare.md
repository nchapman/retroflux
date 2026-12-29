# Compare native frame times across revisions

On Unix, run `retroflux-lab bench-compare` from the
root of a trusted emulator checkout, not the Retroflux workspace. It builds
and runs native code from **both** revisions. Use an idle machine, Python 3.9+,
Git, tar and the port's Rust toolchain. Keep the worktree and inputs unchanged
throughout the run.

```sh
mise run lab -- bench-compare --base HEAD --pairs 4
mise run lab -- bench-compare HEAD --pairs 4 --json
```

`HEAD` measures uncommitted changes against the last commit. To compare two
commits, check out the candidate and pass the earlier trusted revision as
`--base`. The positional revision remains supported, including in ports with
`mise run bench:compare -- HEAD --pairs 4`.

By default the example runs the port's synthetic probes without games. For a
port supporting frozen replays, supply an already verified, authorized private
Lab workload. Set `WORKLOAD` to the local export path. These commands are
equivalent:

```sh
mise run lab -- bench-compare --base HEAD --workload "$WORKLOAD" --timeout 600
mise run lab -- bench-compare --base HEAD --workload - --timeout 600 < "$WORKLOAD"
```

The driver reads the export once and sends the same bytes to each process on
stdin. It doesn't copy the export into the build or report. Keep the export,
referenced files, paths and diagnostics private. Review case names before
sharing results. `--timeout` is in seconds per benchmark process (default 120),
not a limit on compilation.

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
needs the file above; NES needs `examples/compat/mod.rs` and
`examples/compat/bench.rs`; GB needs `examples/support/workload.rs`. For GB
add `--weighted` for the median total ns/frame and paired change across the
whole workload. `--windows` also passes that flag to both harnesses and
requires `block_ns` (slowest 30-step total, zero allowed for shorter routes).
Other ports need no flags for a self-contained example.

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
