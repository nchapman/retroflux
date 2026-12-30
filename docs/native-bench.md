# Native SDK benchmarks

Use `retroflux_test_host::bench` to measure a core's unpaced SDK steps, not
frontend performance or hardware accuracy. Run release builds on the same
machine with the same toolchain, profile, inputs and benchmark implementation.
Compare timings only when case names, frame counts and full digests agree across
all trials. The [paired comparison driver](bench-compare.md) checks these
conditions before reporting speed changes. Matching digests don't establish correctness against a reference.

## Run one trial per case

In a port's benchmark example, use the core's `Emulator` type for `Core` and
return `Result<(), CoreError>` from `main`. For an original synthetic fixture:

```rust
use retroflux_sdk::{Content, CoreError};
use retroflux_test_host::bench::{self, Inputs};

fn probe(rom: &[u8]) -> Result<(), CoreError> {
    let inputs = Inputs::Synthetic { warmup: 30, frames: 600 };
    bench::run::<Core>("busy", Content::Bytes(rom), inputs)?.print()
}
```

Use `Content::None` for a contentless core. Synthetic steps see neutral input.
For a verified [recording](recordings.md), preload all inputs before measuring.
For example, with a validated [workload route](native-workloads.md) and
the bounded exact-member resolver:

```rust
let name = format!("{}/{}", route.suite, route.id);
let (rom, frames) = route.load_member(retroflux_archive::read_archive_member_exact)?;
bench::run::<Core>(&name, Content::Bytes(&rom), Inputs::Replay(&frames))?.print()?;
```

`Replay` borrows a slice of `retroflux_recording::Frame` and times it from the
first step, including all four joypads and both analog sticks per player. Both
modes use fresh power-on storage. Passing `Content` selects default options.
To apply verified candidate settings, pass the same `Load` to `bench::run` and
`bench::replay_digest`:

```rust
let load = retroflux_sdk::Load::content(Content::Bytes(&rom)).options(&choices);
let report = bench::run::<Core>(&name, load, Inputs::Replay(&frames))?;
assert_eq!(report.digest, bench::replay_digest::<Core>(&name, load, &frames)?);
```

For a path-only core use `Load::path(path).options(&choices).firmware(&files)`.
Keep files stable across boots. This does not extend Lab workload v1's verified
byte input to multi-file games or firmware. Subsystem benchmarks are rejected:
the digest doesn't cover component saves. Reject unsupported workload options
rather than silently benchmarking defaults. Use unique, stable
public names, never local paths. Keep diagnostics on stderr and propagate
errors: an empty case, SDK error, shutdown or failed snapshot isn't a result.

## Measurement and output contract

Each call loads two independent native sessions:

1. **Timing.** Measure each `NativeSession::step` with `Instant`, including SDK
   input polling, AV configuration and counting video and audio sinks. No
   pixel or audio copies are retained. Exclude load, input preparation, warmup,
   hashing, statistics and output. The host preallocates timing storage.
2. **Verification.** Run the entire case again, including warmup, without timing.
   The BLAKE3 digest covers step boundaries and callback order: every video
   submission (format, dimensions, pitch and visible native-order pixel bytes,
   excluding row padding), explicit repeats, stereo batches (length and all
   left/right samples), and initial and subsequent accepted AV modes (geometry,
   aspect ratio, frame rate and sample rate). It also covers the length-prefixed
   final snapshot when supported, battery RAM and RTC. An unsupported region
   has length zero. This is a separate replay, not a check of the timed session
   itself. Use deterministic cores; changes to batching or serialization can
   change the digest even if gameplay looks identical.

`Report::print()` writes one compact JSON object and a newline per case. Example:

```json
{"name":"busy","frames":2,"elapsed_ns":3100,"digest":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","p50_ns":1500,"p95_ns":1600,"p99_ns":1600,"slowest_start":1,"slowest_ns":3100}
```

- `frames` counts timed SDK steps, not video presentations. `elapsed_ns` is
  their summed duration. All times are integer nanoseconds.
- `p50_ns`, `p95_ns` and `p99_ns` are nearest-rank frame durations: sort in
  ascending order and take one-based rank `ceil(frames * percentile / 100)`.
- `slowest_ns` is the largest sum over **all overlapping windows** of 60 timed
  frames (the entire run if shorter). `slowest_start` is the first such
  window's one-based start, excluding warmup.
- `digest` is 64 lowercase hexadecimal characters. It fingerprints output,
  not content identity, case name or timing. Verify the source bytes and
  recording separately before benchmarking.

## Investigate a slow window

For instrumented ports use the [interactive frame profiler](profiling.md) to
line up frame medians, work counters and scoped call stacks. The manual
procedure below also works for a benchmark without sampling integration.

1. Keep the suite, case, input digest, toolchain, SDK and core revisions with
   the measurement. Repeat on an idle host before treating a change as real.
2. Select that route with Lab. Replay from power-on, not from the beginning
   of the slow window: earlier frames build the machine state. In a second
   terminal sample the **specific benchmark PID** (for example, `sample PID 1 1`
   on macOS). Keep profiles local; they can include private paths.
3. Inspect the call stacks. A process-wide profile covers both passes: a
   BLAKE3 hotspot in verification is not emulation time. Never mix profiled
   trials into the paired measurements. Narrow to the timing pass or a
   synthetic probe before changing a hot loop.
4. Compare the proposed fast path against a simple stepper at deadlines,
   wraparound and interrupt boundaries. Then repeat the [paired comparison](bench-compare.md),
   frozen verification and lifecycle probes. Never accept a speedup with an
   unexplained output or state difference.

For example, one-second samples of the first five acceptance routes per
port on Apple silicon pointed to GB CPU `run_until`, GBA `run_frame` and ARM
execution, NES bus execution and PPU advancement, and SNES DSP and CPU runs.
On NES the verifier's hash routine actually topped the process-wide sample.
These are starting points for investigation, not portable performance rankings.
