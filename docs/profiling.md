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

## Challenge a lead before changing code

Use **capture.json**, not the derived report. These queries print JSON to
stdout and never run the guest. Use the exact case name from the capture.

```sh
retroflux-lab profile opportunities --input map/capture.json
retroflux-lab profile breakdown --input map/capture.json --counter dist.ppu.indexed_rows.covered
retroflux-lab profile explain --input map/capture.json --case ntsc/sparkster --first 1500 --frames 240
retroflux-lab profile explain --input window/capture.json --counter dist.ppu.tile_height.1
retroflux-lab profile opportunities --input window/capture.json --input contrast/capture.json
```

1. **What is common, even when time is flat?** Start with work distributions,
   not just sample rank. Check event totals as well as percentages. A high
   share of short tile runs suggests investigating setup per run, not that
   setup consumes that fraction of CPU time. Look for what breaks up batches
   (flush size and trigger). Separate histograms are not a joint distribution:
   they cannot tell you which write caused a particular short run.
2. **What changes on slow frames?** For at least 20 frames, compare the slowest
   tenth with an equally sized middle group by median step time (round down,
   ties ordered by frame; skip overlapping timing ranges). Inspect the top 12
   absolute Pearson correlations over the interval and the correlation between
   adjacent changes. A strong trend that disappears on differencing can just
   mark a scene transition. A negative association may reflect displaced work.
   Hundreds of counters, autocorrelation, common inputs and host noise can all
   produce convincing coincidences. These are not significance tests. Zoom
   or use `explain` with absolute one-based frames to check another scene.
   A partial CLI interval drops whole-window samples; the HTML keeps sample
   and association scope labelled separately. Use `--counter` to investigate
   a constant or unranked series.
3. **What contradicts it?** Look at another route with similar work but a
   different time profile. Shared leads show both directions when at least
   two cases agree (|r| ≥ 0.5 and corresponding slow/typical mean difference).
   Check coverage: missing counters aren't zeros. Common buckets average per-case
   shares over nonempty groups reporting that bucket. Sampled self shares average
   over sampled cases only, including zero observations of a function. Each
   case gets one vote; neither long routes nor many repeats get extra weight.
   Inlining, symbol names and sampling cadence can hide or redistribute cost.
   A hot leaf may be doing necessary work too often because of its callers.
4. **What would disprove the optimization?** State a prediction for both routes.
   Separate folded guest iterations from actual interpreter dispatch. Measure a
   reversible general change with paired release trials, then verify parity and
   check the suite for regressions. If the counters cannot distinguish the
   hypotheses, add a bounded probe rather than trusting the ranking.

Use **Work by game** in a multi-case report or `profile breakdown` to compare
one counter across full intervals, even when it isn't a top association. Sort by
events per frame before interpreting a large percentage. Check active frames
and first peak to distinguish a burst from a steady load. Select a game to
plot that counter. Missing cases are listed separately in JSON; reported zeros
stay in the table. Group percentages use the recorded event total, not an
average of frame percentages. They are undefined for standalone counters and
empty groups. A bucket-set warning means denominators may differ across games.

`report`, `breakdown` and `opportunities` accept repeated `--input` for distinct case names
from unpaired captures with matching project, revision and toolchain (256 cases,
32 MiB combined). Verify the actual build and counter semantics yourself:
identical dirty revision labels don't guarantee identical code. Don't mix a
suite map with overlapping single-case captures.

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

For large suites, `retroflux.profile.v2` uses the same fields but also accepts
counter series encoded as `{"runs":[length,value,length,value,...]}`. For
example `{"runs":[3,0,2,17]}` expands to `[0,0,0,17,17]`. Mix encodings per
counter. Lengths must be positive, counts obey the same safe integer rules and
runs must cover exactly the measured frames. Trials always remain dense.
Both versions enforce 32 MiB of input and at most 16,777,216 expanded counter
values per side, including combined inputs. Lab validates before expanding;
reports still contain ordinary arrays. Older Lab builds need a v1 capture.

To report a distribution, use `dist.<group>.<bucket>` (split at the last
period). Record exactly one bucket per event in a group, including zero series
for unused buckets. Define the event and exclusions in the port. Group totals
and bucket counts are decimal strings to preserve large sums; a zero total has
no percentage. The analyzer cannot verify that buckets partition the work.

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
