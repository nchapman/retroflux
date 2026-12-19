# Native frame profiling

Use the port's capture task on a **trusted** checkout. Capture is separate
from offline analysis: Lab can read reports without running a core, installing
sample tools, or opening private workloads. The [native benchmark](native-bench.md)
is still the release throughput gate. A fast replay is not evidence of
hardware correctness.

## Find a slow interval, then explain it

In a configured SNES port checkout:

```sh
mise run profile -- --suite ntsc --output target/profiles/map
mise run profile -- --case sparkster --first 1500 --frames 240 --sample --output target/profiles/window
mise run profile:compare -- --base HEAD --case sparkster --first 1500 --frames 240 --trials 10
```

Use a **new directory** for each run. Open `index.html` locally, without a
server or network access. Sort by p95, select a game, zoom to its slowest
window, and inspect the same frames on both revisions. Select a work counter
and compare changes with the frame-time distribution. Use the sample view to
find expensive stacks. Flame widths are sample counts, not time on the frame
axis. Search for a function, then compare its self and inclusive samples.
A frame zoom does not change the samples: recapture a narrower window for that.

- **Time:** release SDK steps with counting sinks. Input decoding, power-on,
  pre-roll and output hashing are outside the timed steps. A separate full
  replay digest checks repeatability across builds and trials.
- **Instrument:** a different binary counts work per frame. This explains
  changes in workload, not host time. A folded instruction count is not a
  count of executed host instructions. The SNES port collects detailed opcode
  series for individual routes and totals for suite maps.
- **Sample:** an optimized build with symbols executes the selected interval
  from power-on, repeating with fresh pre-roll. Only stacks through the
  measured window are included. Expect sampling error; an unsampled function
  is not necessarily free. Use macOS `sample` or Linux `perf` with permission
  to sample this process. Short windows may need more repeats. Missing samples
  block a requested sample report; they do not count as zero cost.

A paired run alternates base/candidate and candidate/base. Use an idle machine
and the same toolchain. This runs native code from the named revision, not
just its data. Compare a compatible base: the current harness is used on both
sides and each keeps its locked dependencies. Use [frozen verification](suites.md)
and differential tests before accepting a change. Never average away a game
that regresses, or optimize for a specific title.

## Rebuild an offline report

```sh
retroflux-lab profile report --input capture.json --output report.json --html index.html
retroflux-lab profile compare --base base.json --input capture.json --output pair.json --html pair.html
```

Both outputs must be new. Treat captures, profiles and HTML as private: even
without content paths they identify routes and can include symbols. Do not
publish raw samples or commit capture files. The report embeds its own data,
CSS and scripts. As with other active documents, open only trusted HTML.

## Measuring tool overhead

Measure the wall time of the command, not the frame times it reports. For
example, run `time retroflux-lab profile compare …` on the same large capture
pair with fresh destinations, alternating release builds after one warm-up.
Compare median elapsed time and peak resident memory, and use `cmp` on both
outputs. For live captures, compare the same window, trial count and feature
set; check the route digests and counters rather than the timing samples.
Separate cold builds from repeated runs.

A port that already timed a window can call
`retroflux_test_host::bench::replay_digest` on the **whole** recording. This
performs the same fresh verification as `bench::run` without a redundant
full timing trial. Never cache a previous trial's digest or use a counter
build to measure speed.

## Capture contract for ports

`retroflux_profile::analyze` accepts UTF-8 JSON, at most 32 MiB per side.
The following is a minimal two-frame capture. The identifiers are illustrative;
use the verified workload's full content and recording identities and actual
[native digest](native-bench.md) in a real capture.

```json
{
  "schema": "retroflux.profile.v1", "project": "probe",
  "revision": "abc123", "toolchain": "rustc 1.99.0",
  "cases": [{
    "name": "ntsc/demo", "first": 101,
    "content_id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "recording_checksum": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "digest": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
    "trials": [[21000, 35000], [21500, 32500]],
    "counters": {"dma.bytes": [0, 256]},
    "stacks": [{"frames": ["window", "bus::write"], "count": 12}]
  }]
}
```

Each trial is an equal-length vector of positive nanosecond step times,
starting at the one-based `first` frame. Each optional counter has one
nonnegative integer per frame. Omit unknown counters. Supply up to 768
counter series. Optional stacks are root-first paths with positive integer
weights. Use safe integers, not absolute timestamps, paths or raw traces.

The analysis emits `retroflux.profile-report.v1` with per-frame medians,
nearest-rank p50/p95/p99 over those medians, and the earliest maximum sum of
60 consecutive medians (the full selection if shorter). For comparisons, set
`pairing` to `ab-ba` and share a fresh 64-digit lowercase hex `pair_id` across
the two captures. Align trials by pair index, never by rank. These fields
record provenance; Lab cannot prove the operator followed the protocol.
Ordered routes, identities, frames, trial counts, digests and toolchains must
agree. Change is the median percentage difference of paired trial totals,
negative for faster. With fewer than six pairs the bounds are the observed
range only. Otherwise a distribution-free sign-test interval of at least 95%
confidence must lie entirely outside ±2% for a decisive verdict. These are
per-case intervals, not a simultaneous guarantee across games. Correlated
background load and thermal drift can invalidate independence assumptions.
