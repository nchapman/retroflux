# Native frame profiling

Use `retroflux-lab profile` to find slow frames, see what work changed
and check whether a finding repeats. Only `profile capture` executes the
native harness. For offline analysis use **capture JSON**, not report JSON.
[Try it without a ROM](#try-it-without-a-rom) or [choose an analysis](#start-here).

## Run a native capture

Start with `mise tasks` and the port’s `mise.toml` in the **root of a trusted
port Git checkout**, not the Retroflux workspace. Use the configured tasks:
they select the pinned Lab, harness arguments and any support files. Check
that you trust any local configuration they pass. On Unix, use Python 3.9+,
Git, tar and the port’s Rust toolchain. A comparison runs **both** revisions.

For example, with [Retroflux GBA](https://github.com/nchapman/retroflux-gba/blob/5ce80730089ed766c3cd6918cc1967c525c81c6a/mise.toml#L77-L87)
and its verified frozen inputs, capture 120 frames starting at frame 1501:

```sh
mise run profile -- --suite gba --case sonic-advance --first 1501 --frames 120 --output target/scene
mise run profile -- --suite gba --case sonic-advance --first 1501 --frames 120 --sample --repeat 30
mise run profile:compare -- --base HEAD --suite gba --case sonic-advance --first 1501 --frames 120
```

Open `target/scene/index.html` for the first run. `--sample` needs macOS
`sample` or Linux `perf` on PATH and permission to attach. Lab checks the
platform and executable before exporting a workload or building examples;
attachment and usable stacks are checked during the sample pass. Older Lab
pins may lack this preflight. Omit `--sample` for timing and counters alone.

Not every port defines `profile:compare`. If its `profile` task forwards
capture options, use `mise run profile -- --compare --base HEAD` with
that port’s selection. For example, the [NES task](https://github.com/nchapman/retroflux-nes/blob/10d9311220f7897033b8a1c0a81daac97f8e3bbe/mise.toml#L33-L39)
already supplies `--suite ntsc`, a local file and the compatibility module.

Without `--case`, measure the whole selection or add `--fast`.
Lab resolves [suite workload](projects.md#export-inputs-for-a-native-benchmark)
once, before compiling. Pass `--local FILE` only for explicitly trusted local
configuration. Each process gets the same one-line JSON via stdin. The driver
never saves the workload. `--timeout` bounds each timing/counter pass (default
600 seconds); `--timing-only` skips counters and conflicts with sampling.

Lab runs three trials by default. `--compare` requires `--base` and defaults
to eight pairs; `--base` alone pairs the requested 2–64 trials. Base uses
`git archive` plus the current harness and any extra `--source` files, not
an old measurement loop. Each build uses its own locked dependencies and
separate release directory. A new random pair ID binds the two sides. Work
counts and stacks describe **only the candidate**. No trial contributes if
a replay diverges. `profile report` or `profile compare` validates the captures
and produces `report.json`, `report.md` and `index.html` alongside `capture.json`
and, for pairs, `base.json`. Use a fresh `--output` **directory** (default:
`target/profiles/<id>`). No files are replaced. Keep the whole directory private.

Keep the checkout, build flags and frozen inputs stable and avoid other
builds in `target/profile-build` while capturing. Lab checks the
[Cargo-selected compiler](bench-compare.md#compiler-check) in each build
before replay, including the separate counter and symbol builds. Neither
the frontend nor the libretro export participates in native timings.

### Call Lab directly

`mise run lab -- profile capture` uses the port’s Lab but **does not** add
its `profile` task settings. For GBA, the direct form of the first capture
above is (choose a fresh destination):

```sh
mise run lab -- profile capture --protocol positional --drilldowns tools/profile-drilldowns.json \
  --suite gba --case sonic-advance --first 1501 --frames 120 --output target/scene-direct
```

Add `--compare --base HEAD` for a pair. For NES, only with an explicitly
trusted `retroflux.local.toml`, the equivalent of the paired task invocation is:

```sh
mise run lab -- profile capture --protocol positional --local retroflux.local.toml --suite ntsc \
  --source examples/compat/mod.rs --compare --base HEAD
```

## Start here

| Question | Command | What to inspect |
|---|---|---|
| Where is the time going? | [`profile report`](#rebuild-an-offline-report) | Read the Markdown leads, then explore the HTML timeline. |
| What do several games have in common? | [`profile opportunities`](#challenge-a-lead-before-changing-code) | Shared hotspots and counter coverage. |
| Which routes do the most of one kind of work? | [`profile breakdown`](#challenge-a-lead-before-changing-code) | Events per frame, peaks and missing data. |
| Which frames differ despite similar work? | [`profile contrast`](#hold-work-roughly-constant) | The matching pair with the largest timing gap. |
| What changed in this interval? | [`profile explain`](#challenge-a-lead-before-changing-code) | Slow versus typical frames in one route. |
| Why is one scene slower on the same build? | [`profile report --control`](#what-costs-more-in-the-slow-window) | Sampled cost differences, callers and work volume. |
| Does that explanation hold up? | [`--repeat-target` and `--repeat-control`](#check-whether-a-window-finding-repeats) | Rank changes, weak samples and per-event reversals. |
| Did a code change help? | [`profile compare`](#find-a-slow-interval-then-explain-it) | Paired timings of **the same work** on two builds. |

From a Retroflux checkout, use `mise run lab -- profile --help`. Replace
`retroflux-lab` in the examples with `mise run lab --` if the binary isn't
on your PATH. Each subcommand has examples under `--help`. Offline analysis
needs no Python, core, sampling tools or original workloads.

## Try it without a ROM

Save this synthetic two-frame capture as `target/demo-capture.json`
(create `target/` if needed). No emulator or game is involved.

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

From the Retroflux checkout, with the [build prerequisites](../README.md#quick-start):

```sh
mise run lab -- profile report --input target/demo-capture.json \
  --output target/demo.json --html target/demo.html
mise run lab -- profile explain --input target/demo-capture.json \
  --case ntsc/demo --first 102 --frames 1 --counter dma.bytes
```

Open `target/demo.html`. Set **First** and **Last** to 101, click **Zoom**,
then **Pin selection as A**. Set both fields to 102 and zoom again.
The frame median rises from **21.25 µs to 33.75 µs** and `dma.bytes`
from 0 to 256. That is a clue, not proof that DMA caused the difference.
The second command prints frame 102 as JSON, without attributing the
whole capture's stack samples to that frame.

Read `target/demo.md` for the brief and queries against `target/demo.json`.
Use new output names if you rerun the report. This tiny example is for
navigation, not statistical conclusions or sampled window comparisons.

## Migrate a port

Update the trusted Lab pin in `tools/lab.sh` to a revision containing both
commands. To test a newer Lab before repinning, set `RETROFLUX_LAB` only
for that invocation to the absolute path of a trusted binary.
Replace the [benchmark task](bench-compare.md#port-contract-and-older-revisions)
and replace the two capture tasks in `mise.toml`, for example:

```toml
[tasks.profile]
run = "sh tools/lab.sh profile capture --protocol positional --drilldowns tools/profile-drilldowns.json"
[tasks."profile:compare"]
run = "sh tools/lab.sh profile capture --protocol positional --drilldowns tools/profile-drilldowns.json --compare"
```

Keep project choices in those arguments and in the native example, not a
copy of the driver. Replace old JSON-file destinations with a directory and
point downstream analysis at `DIRECTORY/capture.json`. Test the synthetic
benchmark, a frozen case and a paired run; compare ordered identities, frame
counts, digests and counters, not identical host timings. Remove replaced
Python drivers, sampler tests and references in CI and docs; retain any
notices needed by remaining code. Updating Lab now updates the drivers.

- **GBA / NES:** `--protocol positional` passes `FIRST [FRAMES]` for timings
  and counters. GB uses `--protocol positional-zero` (`FIRST 0` through end).
  GB needs `--source examples/support/workload.rs`; NES needs the module
  in the [direct invocation](#call-lab-directly). For GBA,
  `--counter-feature profile-arm` or `--counter-feature profile-detail`
  enables extra probes. The JSON file declares [drilldowns](#capture-contract-for-ports).
  Additional probes and the sample entry point belong to the native example.
- **SNES / Genesis / PSX:** default `--protocol mode`. Add `--source` for
  each support module, e.g. `examples/profile/workload.rs` for Genesis.
  Choose a base whose locked SDK supports the current harness. When
  migrating, pin the SDK in a separate commit first and use that commit as
  the comparison base. Lab doesn't replace the base lockfile or inject a shim.
  Have the harness choose summary counters for suites and detailed counters
  for one route. Lab preserves zeros; it never prunes opcodes or infers
  missing measurements.
- **Special workloads:** `--workload -` accepts a trusted, already selected
  JSON envelope on stdin instead of `suite workload` (also accepts a file;
  up to 4 MiB). This bypasses Lab selection, **not** the port’s pin checks.
  Include `project` and ordered `cases` with `suite`, `id`, `frames`,
  `content_id` and `recording_checksum`; `--case` asserts one exact ID.
  Keep firmware, path-session verification and mode restrictions in the port
  adapter for PSX and MVS; never silently fall back on a failed export.
  Use those ports’ tasks: MVS selects `--example mvs_profile`
  without extra sources and can pass `--sample-feature sample-sound`.
  PSX supplies digest, parity and workload helpers. PSX `--features` and
  `--options` apply only to unpaired, unsampled runs. Pico’s `profile` task
  pipes a custom workload into the positional adapter with
  `--source examples/support/mod.rs`. DC’s separate replay tool isn’t the
  capture protocol.

### Native harness protocol

Build `examples/profile.rs` by default. [Validate the workload](native-workloads.md)
and recheck assets before replay. The default CLI is `--mode time|instrument|summary
--first N [--frames N]`. Pre-roll from power-on, then time only the selected
SDK steps. In a separate `--features profile` build drain counters once per
frame (`instrument` for one `--case`, `summary` otherwise). Emit **one JSON
line per selected case**, in order, with `name` (`SUITE/ID`), `first`,
`content_id`, `recording_checksum`, `digest` of a fresh **whole recording**
replay and either `ns` or `counters` (dense arrays as in the capture below).
No raw paths. Lab checks every pass against the requested identity and length
and one common digest per route across both revisions. A whole-capture limit
still applies; shorten intervals rather than thinning measurements.

For native counting hosts, use `retroflux_test_host::profile::advance` for
the prefix, then `timings` or `counters` on the selected slice. The timer
excludes input preparation. The counter callback steps once and returns the
status and that frame's measurements. Reset any persistent counters after
pre-roll. Each frame must supply the same names exactly once, including
zeroes. The worker bounds each matrix before allocation; Lab also enforces
the total across cases. Hardware readback and renderer checks that don't
fit these sinks stay in the port.

`--sample` requires one `--case` and 1–1000 repeats. Even with positional
timing, implement `--mode sample --first N --repeat R [--frames N]`.
Read just one bounded line, not to EOF. Load and verify inputs, flush
`READY` on stdout and wait for a
second newline on stdin. Lab releases the replay only after the sampler
acknowledges attachment. For each repeat start fresh, pre-roll **outside** an
`#[inline(never)] fn profile_window` and execute just the measured steps inside
it. If calling a shared loop, prevent a tail call from erasing this
stack frame (for example, pass its result through `std::hint::black_box`).
Keep verification, hashing and setup outside that stack. Print `DONE` and
exit successfully. See the [synthetic harness](../templates/emulator/examples/profile.rs).
Lab uses a separate optimized build with symbols, macOS `sample` or Linux
`perf record` with DWARF call stacks and control-fd support. Only rooted stacks
survive. The sample handshake confirms completion, not a separate digest;
the timing and counter passes supply replay evidence. No samples is an error.

The embedded sampler and its tests come from the explicitly MIT-marked files
in retroflux-snes `9c3db2e` (Nick Chapman). The coordinator implements the
native JSON and process contracts here, not a copy of the GPL port drivers.

## Find a slow interval, then explain it

Switch to a **trusted**, configured SNES port checkout for these capture
commands. The [native benchmark](native-bench.md) remains the release
throughput gate. A fast replay is not evidence of hardware correctness.

```sh
mise run profile -- --output target/profiles/map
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

## Profile a CPU decoder

Start with a prediction. For example: “Reducing branch dispatch cost
should help a branch-heavy interval more than one with similar dispatch
volume but few branches.” Pin a baseline and pick both a likely win and
a contrasting route **before** changing the hot code.

1. **Count the actual match.** Add
   `profile(feature = "profile", "cpu.arm.family", ROWS, crate::profile::arm)`
   to the existing `#[decoder(...)]` options. This emits no callback or
   metadata when disabled. No second decode, manual list of names, SDK
   feature or Lab dependency is required. In the profile build the
   generated `pub(crate) const ROWS` contains names in source order.
   Store `[0u64; ROWS.len()]` in the guest's frame capture, increment
   slot `i` in `arm(i: usize)`, then zip names and counts **including
   zeros** at the frame boundary. Use distinct groups for different maps.
   The macro checks one map at a time. The [768-series limit](#capture-contract-for-ports)
   applies to the whole counter map, including other decoders and manual
   counters.
2. **Check the denominator.** The generated `dist.cpu.arm.family.*`
   counts one selection per entry to this match, including its explicit
   fallback (`_`). It does not count instructions that failed a condition
   before the match or work skipped by an idle fold. Check this against
   independent dispatch and skip counts per frame. For example, Neo Geo's
   68000 counts a reserved MOVEQ as a dispatch but traps before selecting
   a family. Its Z80 counts `ED 00` once as a dispatch and twice as a row
   selection (base and ED fallbacks). A nested match counts
   a subset again. Never sum parent and child groups. If a map has one
   catch-all row or builds a table at compile time, instrument the actual
   runtime selector instead.
3. **Connect the timeline.** In the capture's `drilldowns`, associate
   `cpu.arm.dispatch` with `["cpu.arm.family"]`. Run `profile breakdown`
   on a bucket to see event counts and shares across cases. Use
   `profile explain --counter cpu.arm.dispatch` on the exact interval;
   check the distribution totals and related groups in the timeline.
   Use `contrast` to hold dispatch volume roughly constant, not to claim
   the isolated cost of a row. Counted work isn't host time.
4. **Test the change.** Alternate [paired release runs](bench-compare.md)
   without counters on the same inputs. Retain digests, code size, per-case
   changes and slowest windows. Repeat outliers. Recheck the full suite
   and [frozen parity](port-verification.md) before accepting a win.
   For shared decoder changes run the [CPU performance gate](cpu-performance.md).
   See the [CPU results](cpu-toolkit-results.md) for past rounds.

## Rebuild an offline report

```sh
retroflux-lab profile report --input capture.json --output report.json --html index.html
retroflux-lab profile compare --base base.json --input capture.json --output pair.json --html pair.html
```

Start with `report.md` (or `pair.md`) for a short text summary. Lab writes it
next to `--output`, replacing the extension with `.md`; use `--markdown PATH`
to choose another file. The brief shows up to six sampled functions and ten
routes by mean frame time, or by descending paired change for comparisons.
The brief includes optional `jq` commands to inspect the **report JSON** from
its directory without dumping frame arrays. Substitute another game or
subsystem as needed. For unusual filenames, set `report` to the actual path.
Use the absolute frame ranges with `profile explain` on the **capture JSON**
below, or open the HTML to explore the stacks.

All three outputs must be new. Lab prepares all files before publishing
them in JSON, HTML, Markdown order. Publication is not a single transaction:
a concurrent writer or late filesystem error can leave earlier outputs.
Check the reported count and use fresh destinations when retrying.

Treat captures and reports as private: even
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

### Choose the next experiment

**Investigate first** in HTML and Markdown uses the same ordered `worklist`
as the JSON report. Start with the largest paired regression by median percent
change, if any. Its verdict applies to the whole route, not the displayed
slowest window. Then check the leading counter and up to three sampled
subsystems by time share. With no qualifying leads, repeat the route with
the highest mean frame time. This is a search order, not an estimate of savings.

- `opportunities.moving_counters` screens **all** recorded counters before
  truncating the per-game tables. A hit requires at least five active frames,
  more work in the slow than the middle tenth, Pearson r ≥ 0.50 and r on
  adjacent changes (Δr) ≥ 0.30. The top five rank by number of hits, then
  mean of both correlations across hits. The example maximizes r + Δr.
  These heuristics do not rule out shared phases, outliers or chance matches.
- Select a window to inspect it. The first is the slowest run of up to 60
  frames. The second, when available, is the fastest strictly faster,
  non-overlapping 60 frames with an event total within 10% of the larger
  total. Check for other work that differs: the report flags the largest
  relative difference of at least 20% among the other shortlisted counters.
  If the first total is zero, the second window instead shows the most
  activity outside it, if any. Window event totals are decimal strings.
- Select a sampled leaf to inspect full-route stacks. Among games with ≥100
  samples and ≥10 hits on the subsystem's leading leaf, the example maximizes
  estimated time per frame for that leaf. The caller is the most sampled
  nearest distinct ancestor, not a call count. Compare with the lowest
  estimate for the same leading leaf in another qualifying game, if available.
  Collect new stacks to attribute time to a particular window.

### Why is this interval slow when the top counter is idle?

If the leading moving counter records no events in the slowest window,
Lab rechecks **all** counters inside that window. Select a local signal
to zoom and overlay it. Up to three distinct traces are ranked by r + Δr
using the same positive association thresholds as the route screen
(r ≥ 0.50, Δr ≥ 0.30, ≥5 active frames and higher counts in slow than
typical frames). Up to three more counters with identical counts appear
alongside each trace. They are not independent evidence. Tied cohorts,
constant work or fewer than 20 frames can leave no local signal. Sample
the interval rather than attributing a route-wide stack to it.

Workload labels highlight unusual **counts per frame**, not host time or
game state. For example, high media activity isn't proof of a loading
screen. Lab compares selected CPU, rendering, media, transfer and audio
counters with their own full-capture averages for that game. A label
requires ≥1.5× the average and ≥5 active frames. The strongest increase
per group wins; cards show at most two groups. No label means no known
marker cleared the threshold, not that the machine was idle.

**Pin selection as A** keeps the current interval while you zoom to B or
choose another game. Compare means and P95s of frame medians, counter
means and ratios of totals. **Swap A and B** restores the pinned interval
on the timeline. Only current-build data is used; overlapping selections
are flagged. This is not a paired build comparison. Zooming does not
assign samples to frames.

Under **Match work per frame**, add the counters that should stay similar.
The tolerance applies to each absolute gap as a percentage of the larger
mean, as in `profile contrast`. Two recorded zeros match; missing data never
matches. This checks your selections, not a search for alternative windows.
Use **Clear pin** to drop the constraints and comparison.

**Work per event** compares selection and route totals. For example, 150
hunks decoded for 150 sectors read is 1 decode/sector. This alone says
nothing about repeated addresses: trace hunk identities before proposing
a larger cache. Other pairs include cache misses/instruction, texture
misses/sample, reused lines/line, bytes/DMA transfer and sprite rows/tile
row. Select either counter to plot it, or compare any two recorded
counters. Ratios divide sums, not individual frame ratios. Missing
counter pairs are omitted and zero denominators give a dash (JSON null).

In JSON, `cases[].workload` has the marker baselines and route ratios.
Worklist and experiment windows carry their own `workload`, as does
`profile explain` for the requested interval relative to the entire input
case. Ratio totals are decimal strings to preserve large counts.
`worklist[].windows[].alternatives` is present only for local matches.
The Markdown brief includes queries for inspecting them offline.

### Where should I test a change?

Use **Where to test** to select a recorded counter. For example, if a change
affects clipped tiles, select the clipped tile count, not all pixels. Pin it in
the brief with `--counter`:

```sh
retroflux-lab profile report --input map/capture.json --counter dist.ppu.tile_path.clipped \
  --output plan.json --html plan.html
```

The selection does not change the suite-wide lead ranking. Click a card to
plot the exact 120-frame interval. Test the **same** frames before and after
the change, with alternating paired trials. Then confirm on whole routes.

- **Stress** maximizes the selected counter's total in a sliding 120-frame
  window. Check active frames: a single spike can dominate.
- **Repeat** uses the peak window of the other active route with the highest
  full-route average. Missing, idle and shorter routes cannot be repeats.
- **Guard** is the slowest disjoint window on the stress route at ≤10% of
  the stress volume. Check for collateral slowdowns here. This is not a
  matched control: the scene and other work can differ.

Ties prefer alphabetical route names and earlier windows. Missing tests
mean missing coverage. The JSON `experiments` map includes up to 768 counters
by number of routes recording them, reserving a slot for the selected counter.
The initial selection defaults to the top moving counter if it has a test.
Change it in HTML or use the brief's query without recapturing.

### What costs more in the slow window?

Re-capture both windows with native sampling enabled. A full-route stack
cannot be assigned to a particular frame. Put the suspected expensive
interval first:

```sh
retroflux-lab profile report --input slow/capture.json --control fast/capture.json \
  --output windows.json --html windows.html
```

Use two disjoint, unpaired, single-route captures of the same recording,
content, build revision and toolchain with at least 100 samples each.
Unlike `profile compare`, this compares **different guest work**, not
performance before and after a code change. Don't use it to declare a gain.
The ordinary report and stack inspector cover only the target; the control
doesn't count as a second game.

The worklist ranks up to three positive differences with at least ten target
leaf hits. For each side, estimated self time per frame is the leaf's sample
fraction times the mean frame-median time. Inspect the subsystem table first,
then check work per frame to distinguish increased volume from increased
cost. In JSON, `window_contrast.leaves` includes decreases too. Hit counts
are in target, control order; zero hits can reflect sampling noise.
`window_contrast.counters` marks unrecorded values as null.

Open **Caller changes** for a leaf's three largest shifts in sampled time
by absolute difference, grouped by nearest distinct caller. These are
parts of the leaf estimate, not measurements of caller duration or call
counts. Inlining and missing stacks can hide a path.

To check volume, choose a counter in HTML or add `--counter NAME` to the
`--control` command. This shows volume only. Select **Estimate ns/event**
on the leaf that performs that work, or add `--lead N` using its one-based
worklist number (for example, `--counter ppu.indexed_pixels --lead 2`).
Inspect the symbol first: ranks can change between captures. Only one
leaf has an active estimate; changing the counter clears the choice.
The initial CLI choice is recorded in JSON as `focus_lead`. If both estimated time and work double, the
estimate per event stays flat. Different mixes of work can still change
this ratio. Lab doesn't infer the mapping or claim an event was timed.

In worklist order, `window_contrast.caller_changes` contains caller splits
and each counter's `per_event` contains estimated ns/event and target/control
ratios. A missing or zero counter or fewer than ten hits on either side
gives a null rate. No counter is selected automatically for this comparison.

### Check whether a window finding repeats

Collect fresh target and control captures, preferably reversing acquisition
order. Use the same build, recording and two intervals. Supply each new
pair in order (up to seven extra pairs; 32 MiB combined):

```sh
retroflux-lab profile report --input target-1.json --control control-1.json \
  --repeat-target target-2.json --repeat-control control-2.json \
  --counter ppu.indexed_pixels --lead 2 --output runs.json --html runs.html
```

The SNES port's `--repeat` increases sampling within **one** capture. It does
not produce independent runs. Use fresh output directories for each
capture, then pass those files to Lab. The first `--repeat-target` goes
with the first `--repeat-control`, and so on.

Omit the counter and lead unless you have verified that the original
numbered leaf performs that work. Both sides need ≥100 stack samples
each run. Trial and sample counts may differ. Each side must reproduce
its original interval, digest and exact per-frame counters. Lab rejects
duplicate trial and stack data, but cannot prove runs were independent
or that the emulator is correct.

**Repeatability** shows each measured target-minus-control gap (means of
frame medians) and the top estimated increase. No pooling: a longer
sampling session doesn't get extra votes. Original leads are tracked by
exact leaf symbol even if their ranks change. Rank counts positive
estimated increases with ≥10 target hits; unranked doesn't mean absent.
Missing on both sides gives no estimate. The selected per-event proxy
requires positive work and ≥10 hits on each side in that run. A reversal
means supported target/control ratios fell on both sides of 1, not that
the difference is significant. These are observed ranges and support
counts, not confidence intervals, savings or a paired regression test.

JSON: `window_contrast.repeatability.runs` and `.leads[].observations`
follow input order, with target first in two-element arrays. Only the
original target contributes to the timeline and suite rollups.

### Find a subsystem without an oracle

For one or more sampled routes, start in **Subsystem hotspots** or read
`opportunities.exposure.subsystems`. Select a subsystem, then a function in
a game to inspect its stacks. Each sample counts once, using the leaf's Rust
module. For example, Audio includes `apu` (including the SNES sound CPU),
`audio`, `sound`, `spu` and `ym2612`. Video groups `ppu`, `gpu`, `video`,
`mode4` and `mode5`. CPU covers the main processor modules including `z80`;
System covers bus, memory, scheduling and DMA modules. Other keeps unknown
and unmatched leaves. These are heuristics: inlining, shared helpers and
symbol formats can change attribution. Inspect Other before comparing ports.

`share_pct` weights each game's sample share by the sum of its frame medians;
`mean_pct` gives each sampled game one vote, including zeros. Games without
stacks contribute to neither. Only games with hits appear in `routes`, with
counts and up to three leading leaves. `estimated_ns_per_frame` multiplies
the game's sample share by its mean frame time. This is not a separate timer
or hardware cycle measurement. Check both share and absolute cost: a small
share of a slow game may cost more than a large share of a fast one. A large
share alone does not show that a subsystem is inefficient.

### Prioritize by breadth or time

`opportunities` keeps its equal-game ranking. For time weighting, open **Shared
leads → Time-weighted exposure** or read `opportunities.exposure`. For each
qualifying counter and direction, `signals` ranks the sum of frame medians in
**whole affected routes**, not just the slow frames. `time_ns` is a decimal
string (including half-nanoseconds); `time_pct` uses all captured route time.
Compare affected games, frames and time with `observed_games`,
`observed_frames` and `observed_time_ns`: these include every route that
recorded the counter, even constant zeros or routes too short to screen.
Missing counters contribute to suite time but not observed time. Long
captures count more by design. Two signals may describe the same time:
never add rows or read them as predicted savings. A rare function can be
expensive without correlating with frame time.

`self_shares` and `inclusive_shares` separately weight each sampled route's
sample percentages by its measured time, not its sample count. Missing stacks
exclude a route from both denominators. A recursive symbol counts once per
stack for inclusive share. Callers overlap; no sample is assigned to a work
counter. Each ranking shows at most 12 entries.

### Hold work roughly constant

For example, if your port records these series, compare rows and dispatches
jointly before blaming the renderer:

```sh
retroflux-lab profile contrast --input map/capture.json \
  --counter ppu.rows --counter cpu.dispatch --frames 240 --tolerance-pct 5
```

Without `--frames`, compare whole distinct cases. With it, start at each
case's `first` and compare complete nonoverlapping windows, including within
a case. Incomplete tails are dropped. All 1–16 selected counters must match:
absolute difference in mean events per frame ≤ tolerance percent of the
larger mean (default 10%, 0 for exact). Two zeros match. Missing counters
exclude the route and appear in `missing`. Increase the window size if there
are more than 2,048 eligible windows.

`pair.faster` and `pair.slower` give the greatest nonzero gap in mean frame
medians, breaking ties in capture order. `pair` is null if none qualify.
Use each side's `name`, `first` and `frames` as `--case`, `--first` and
`--frames` for `profile explain --counter ppu.rows` on the original capture.
Check `pair.other_counters` for differing means (null = unmeasured). This
search selects extremes, including noise; repeat the measurement.

If the port declares [drilldowns](#capture-contract-for-ports) for any
matched counter, `pair.drilldowns` lists its groups and optional capture
recipe. `pair.distributions` compares each related group once, even if
several counters share it. For example, inspect `ppu.invalidate` and
`ppu.renderer` on the `faster` and `slower` sides. Each side uses the same
bucket counts and percentages as `explain` on those exact frames. A null
side means unmeasured; total `"0"` means measured but idle (null percentages).
When both sides report a group, `different_bucket_sets: true` warns that
shares may use different denominators. For unequal route lengths, compare
counts per frame rather than raw totals.

If invalidations rise at similar work, test cache reuse; if renderer paths
shift instead, sample the composition code. Recapture both exact intervals
with any optional probes, then run **separate** paired timings on those same
inputs and windows. Use `profile compare` to check both verdicts and inspect
any route regressions.
Never compare the faster workload as the base against the slower candidate.

`report`, `contrast`, `breakdown` and `opportunities` accept repeated `--input` for distinct case names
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

`retroflux-lab profile` accepts UTF-8 JSON, at most 32 MiB per side.
See the [two-frame example](#try-it-without-a-rom) for the minimal shape.
Its identifiers are illustrative; use the verified workload's full content
and recording identities and actual [native digest](native-bench.md) in
a real capture.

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

A port may add a top-level `drilldowns` array to either capture version:

```json
{"drilldowns":[{"counter":"ppu.rows","groups":["ppu.invalidate","ppu.renderer"],"recipe":"row-detail"}]}
```

Declare up to 768 unique counters and at most 16 distinct group names per
counter, without the `dist.` prefix. Supply groups, a recipe, or both. Use
public identifiers (letters, digits, dots, hyphens and underscores); a recipe
is a port-documented name, **not** a command. Lab never runs it. Keep the
same declarations in the same order across combined captures, even when
detail is off. Missing groups have `measured:false` and a null total; recorded
zero events have `measured:true` and total `"0"`. Find bucket shares for the
selected window by group name in `insights.distributions`.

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
