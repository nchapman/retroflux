# Gameplay acceptance suites (Unix)

Use `retroflux-lab suite` to turn a set of [input recordings](recordings.md) into a
repeatable comparison. **Generate occasionally, replay offline on every build.**
The port supplies a trusted libretro library. It doesn't need a model, a
prompt, a network connection or a save state.

A **plan** is editable: what to play, which recordings to keep and what you saw.
A **lock** is a reviewed snapshot of that plan and its reference observations.
Run the lock, not the latest plan. [Port acceptance](port-verification.md#definition-of-done)
requires matching the pinned emulator on the full set of agreed observations.
For a growing corpus, [separate acceptance, compatibility and diagnostics](port-verification.md#organize-suites-by-purpose)
so new coverage doesn't silently change the release gate. [Project configuration](projects.md)
lets Lab select groups and verify their pins without a dispatcher script.

**Asked to make new recordings?** Check the port's suite tasks first
([GB and Color example](gambatte.md#record-new-gameplay)). Otherwise
[record one pilot with the approved decision player](#record-a-new-route).
Watch it and confirm the event before generating a batch. The offline Pulse
example below tests the tools, not the player's ability to reach a goal.
Already have a lock? [Run it](#run-on-a-port); don't generate replacements.

## Try the whole loop without a ROM

From the repository root on macOS (use `.so` on Linux):

```sh
mise exec -- cargo build --locked -p retroflux-lab -p retroflux-pulse-libretro
lab=target/debug/retroflux-lab
pulse=target/debug/libretroflux_pulse_libretro.dylib
d=$(mktemp -d target/pulse-suite.XXXXXX)
cp examples/suite/pulse.json "$d/plan.json"
"$lab" suite generate "$d/plan.json" --reference "$pulse"
"$lab" suite inspect "$d/plan.json" --reference "$pulse" --json > "$d/review.json"
"$lab" suite freeze "$d/plan.json" --reference "$pulse" \
  --review "$d/review.json" --output "$d/lock.json"
"$lab" suite run "$d/lock.json" --reference "$pulse" --candidate "$pulse" --fast
"$lab" suite run "$d/lock.json" --reference "$pulse" --candidate "$pulse" --json
```

The [example](../examples/suite/pulse.json) includes observations for the
default offline player. Expect one fast case and two full matches. Now change
only the candidate's speed:

```sh
"$lab" suite run "$d/lock.json" --reference "$pulse" --candidate "$pulse" \
  --case pulse-motion --candidate-option pulse_stride=2
```

Expect exit 1 and a video difference at frame 2, pixel (1, 0). Use `--case ID`
with the same libraries and options to reproduce a failure from a longer run.

## Record a new route

No candidate needed. From the Retroflux root on Unix, follow the
[build prerequisites](../README.md#quick-start), then set `ORACLE` to the
absolute path of a trusted upstream libretro core. Set `GAME` to a local
game ZIP you're allowed to use. Keep the same shell for the steps below.

```sh
mise run build
lab="$PWD/target/debug/retroflux-lab"
d=$(mktemp -d target/port-pilot.XXXXXX)
mkdir "$d/games" "$d/recordings"
cp examples/suite/starter.json "$d/plan.json"
cp "$GAME" "$d/games/game.zip"
printf 'Edit %s/plan.json before generating\n' "$d"
```

Edit the [starter](../examples/suite/starter.json) **in the new directory**.
For raw content, keep the original extension and change `content` to match.
Choose controls, goal and reference options for the machine. The example
allows 64 decisions × 15 steps = 960 steps, including boot. Include a release
(`idle`) so the player can press Start twice. Start with one case.

**Recommended for gameplay:** pass `--player model` explicitly. The CLI
defaults to offline novelty, which rewards visual change, not progress.
First confirm permission to send the goal, recent actions and screen previews
to the [trusted endpoint](playtest.md#ask-a-local-decision-model). Copy
[`.env.example`](../.env.example) to `.env` if absent, set
`RETROFLUX_DECISION_URL` there, then run:

```sh
"$lab" suite generate "$d/plan.json" --reference "$ORACLE" --case first-play \
  --player model --env-file .env
```

If the required player, assets or permissions are missing, report the blocker.
Don't silently switch players, script button presses or write recording bytes.
After successful generation:

```sh
"$lab" suite inspect "$d/plan.json" --reference "$ORACLE" --json > "$d/review.json"
RECORDING="$d/recordings/first-play.rfr"
GAME="$d/games/game.zip"  # adjust if you changed content
```

[Watch, label and freeze](#review-then-freeze) the pilot before scaling up
in a new directory. A verified
recording may never leave the menu. If it stalls, change the goal, choices or
budget in a **fresh** trial. For a batch, give every case its own ID and
recording path. Omit `--case` for an all-new batch; otherwise generate remaining
IDs individually. Inspection covers the entire plan, so remove unrecorded
entries from a pilot copy before inspecting. Keep reviewed assets together in
durable private storage; `target/` is disposable.

## Prepare a private plan

Use a fresh directory under `.retroflux/suites/` or outside the repository.
Keep games, raw trials, locks, reports and screenshots out of Git. Only
[reviewed recordings](recordings.md#version-a-recording) and portable plans
belong in a port's repository. Older plans with `movie` instead of
`recording` and existing frozen locks remain readable. Use only
trusted plans and libraries: a plan can name local files, and a core executes
native code. A checksum catches accidental edits; it is not a signature.

For example, after reviewing a recording you already have:

```json
{
  "version": 1,
  "reference_options": [],
  "required_tags": ["respawn"],
  "cases": [{
    "id": "platformer-restart",
    "content": "games/platformer.zip",
    "recording": "recordings/restart.rfr",
    "goal": "Advance through the first level",
    "compare": "video,audio,av,system",
    "fast": true,
    "tags": ["jump", "collision", "respawn"],
    "milestones": [{"frame": 504, "label": "Restarted with one fewer life"}]
  }]
}
```

- Use a nonempty `cases` array. Each case needs a unique `id` (ASCII letters,
  digits, dot, hyphen or underscore), `recording` and `goal`. Omit `content` for
  a no-game core. Relative asset paths resolve beside the plan and lock.
- `reference_options` is a list of `KEY=VALUE` overrides, applied to every
  reference session. The candidate uses **its own defaults** unless given
  repeated `--candidate-option KEY=VALUE` arguments. Workers get fresh save
  and system directories. Both start empty unless you pin firmware below.
- Set `"single_pad": true` **on each applicable case** to select a standard
  digital joypad on P1 and disconnect P2 after loading content, before frame 0.
  Each core must register P1 device 1 and a second port, or, if it registers
  no controller types, [label digital buttons on both ports](playtest.md).
  Other ports are untouched. This does **not** configure memory cards; pin
  any necessary core options separately and verify the resulting devices.
  Use `.rfr`; inspection and freeze reject a layout mismatch. Omit the field
  for core defaults.
- For [two controllers](playtest.md#two-controllers), set e.g.
  `"reference_controllers": ["1=517", "2=517"]` in the case. Supply
  `candidate_controllers` independently or omit it and pass startup options
  with `--candidate-option` at comparison time. Both lists are pinned in the
  plan and recording, not the option values. Don't combine with `single_pad`.
  Generation, inspection and freeze use only reference devices. The candidate
  must advertise its pinned devices when run. Include `rumble` in `compare`
  to negotiate feedback during generation and check it offline.
- `compare` defaults to `video,audio,av`. Use the same exact channels and
  semantics as [diff](diff.md). Include `system`, `vram`, `save` or `rtc`
  only when available and deterministic. These comparisons don't inform the
  player. Shutdown is always checked. Frame 0 is before the first emulation step.
- `fast` defaults to false. `tags` describe observed coverage. List the tags
  you require across the whole suite in `required_tags`. These are **reviewer
  labels**, not measurements of branches, hardware features or player success.

### Pin firmware

For a firmware-enabled suite, choose the exact filenames the cores request.
Generate a JSON fragment **locally**; this reads files without running a core:

```sh
retroflux-lab firmware --firmware "gba_bios.bin=$BIOS"
```

Merge the resulting top-level `firmware` object into the plan, beside
`reference_options`. Each filename maps to its byte `size` and lowercase
`blake3` digest. Use simple ASCII filenames, not paths (64 MiB total).
The private path is **not** part of the plan. Repeat the same mapping on
each explicit `suite generate`, `inspect`, `freeze`, `run`, `transitions`
and `bench` command, or use [project mappings](projects.md#two-files-two-responsibilities).

```sh
retroflux-lab suite run "$LOCK" --reference "$ORACLE" --candidate "$PORT" \
  --firmware "gba_bios.bin=$BIOS" --json
```

Lab checks all pins before launching workers. Missing, changed or extra
explicit mappings block the run. Each worker gets its own copy of just the
selected files, including during preview, verification and timed trials.
Inspection evidence, the lock checksum and reports bind the same identities.
Only trusted cores should run: a private system directory is not a sandbox.

Provisioning proves which bytes were available, **not** that a third-party
core used them. Check the observed boot behavior separately. Use distinct
plans and locks for full boot, skipping an intro via options, and the original
no-firmware baseline. Omit `firmware` for the baseline; old locks need no
changes. A recording alone does not pin firmware.

### Use existing recordings

Skip generation for an existing [Retroflux input recording](recordings.md).
Verify the file, match the game revision and [review the replay](#review-then-freeze)
on the pinned reference. A valid checksum or a repeatable replay doesn't
establish that the intended gameplay occurred.

For a tool-assisted speedrun (TAS) converted outside Lab:

1. Credit the authors and link the publication. Pin the original archive
   checksum. Keep private assets separate from the committed plan.
2. Check controller mapping, power-on state, firmware and reference options.
   Record any leading neutral frames added or removed. Don't treat a
   save-dependent movie as a cold boot.
3. If gameplay drifts, keep a useful prefix ending at a reviewed event.
   Record its exact frame count and label it as an excerpt. Check the
   converted inputs against the source and review the final frame again
   after trimming.
4. Freeze the observations of **this reference**, not the original movie's
   emulator. Use a separate [diagnostics plan](projects.md#broader-coverage-and-live-diagnostics)
   for optional routes. Reference self-replay isn't candidate parity.

### Other recording tasks

- **Offline smoke test:** use [Pulse](#try-the-whole-loop-without-a-rom).
  For a port that explicitly uses offline novelty, replace the model and
  endpoint arguments with `--player novelty`.
- **Explore or extend a single recording:** use [playtest](playtest.md).
- **Capture a human bug report:** use [manual recording](recordings.md).

### Generation fields

Skip generation for existing recordings. Otherwise supply `decisions` (1–256),
`hold` (1–60 steps per decision) and `choices` (2–8 distinct inputs, e.g.
`["idle", "start", "right", "right+a"]`). With a hold of at least three,
`"right+a!"` gives a [fresh press](playtest.md#fresh-button-presses) of A
without releasing Right. Create the parent directories.
Leave milestones out until review. A declared budget must match the recording
length exactly. For a manual recording, omit all three generation fields.

`generate` uses the [playtester](playtest.md), verifies the selected inputs
from power-on and never replaces a file. Default `novelty` and `--player first`
are offline. Only `generate --player model` sends
instructions and screen previews to a trusted decision server. Start each
case's `goal` with [one observable objective](playtest.md#give-each-game-a-finish-line),
then give short tips about controls and hazards. Keep `milestones` for what
the replay actually shows, not what you hope the player will do. Each case
gets its own playtest budget. Successful files survive other cases failing.
To retry one case use `--case ID` with a fresh output path.

### Review, then freeze

`inspect` runs each recording twice on fresh reference instances. Check for
duplicate recordings, few distinct video observations and long unchanged endings.
An animated menu can look busy; a dialogue box can be static. These are
review hints, not automatic reasons to accept or discard a case.

Save the inspection with `--json` as above. Watch the replay using the
port's approved review tooling. If you can't see the replay, stop before
freezing: input inspection and frame counts don't prove a gameplay event.

For a separate **headless** replay check, build the frontend and use the
same reference core. This example uses
**default core options**. For each entry in `reference_options`, add a matching
`--set-option KEY=VALUE`. For a firmware-enabled plan, populate a separate
system directory with only the verified files and pass it to `--system-dir`.
For the no-firmware baseline, keep the directory empty:

```sh
mise exec -- cargo build --locked -p retroflux
target/debug/retroflux run --headless --core "$ORACLE" --system-dir "$(mktemp -d)" \
  --replay-input "$RECORDING" "$GAME"
```

Keep routes that exercise useful behavior. Add a nonempty `milestones` array
inside each case with one-based frame numbers. Describe **what you saw**, not
the goal. For example, if the restart happened at step 504:

```json
{"milestones": [{"frame": 504, "label": "Restarted with one fewer life"}]}
```

Retroflux checks frame bounds and replay identity, not the meaning of labels.

Pass the approved inspection report to `freeze --review`. You can remove cases
and edit goals, milestones, fast membership and tags after inspection. Freeze
repeats the double replay and checks the original build and each retained
case's ID, recording, content, effective settings, channels and observations against
the report. Reinspect and review if these change. Freeze requires at least one
milestone per case and all required tags. It publishes a new file beside the
plan only on success. It pins the plan,
reference binary BLAKE3, effective startup options, selected content identity,
recording checksum, frame count, shutdown and a BLAKE3 digest of the ordered
channel hashes and shutdown flag at every boundary. Record source revision,
build settings and scope alongside the lock for handoff. Keep the old lock
and assets when reviewing an update; don't regenerate from the candidate.

For [restoring an approved lock](projects.md#restore-a-missing-approved-lock)
with an explicit plan, add `--expect-lock-sha256 HEX` to `suite freeze`.
Lab only publishes the current or legacy encoding if it reproduces that
exact file digest. Omit this option for new work.

For the pilot above, after editing the plan and approving the observations:

```sh
LOCK="$d/lock.json"
"$lab" suite freeze "$d/plan.json" --reference "$ORACLE" \
  --review "$d/review.json" --output "$LOCK"
"$lab" suite run "$LOCK" --reference "$ORACLE" --candidate "$ORACLE"
```

That last command checks the harness, **not the port**. If the plan sets
reference options, repeat each as `--candidate-option KEY=VALUE` for this
self-comparison. For a real port choose its own equivalent settings.

## Run on a port

Keep platform-specific plans, presets and acceptance tasks in the port's
repository. Set `LOCK`, `ORACLE` and `PORT` to its local lock, pinned reference
and exported candidate library paths. After `mise run build`:

```sh
lab=target/debug/retroflux-lab
"$lab" suite run "$LOCK" --reference "$ORACLE" --candidate "$PORT" --fast
"$lab" suite run "$LOCK" --reference "$ORACLE" --candidate "$PORT" --json
```

### Parallel verification

Use `--jobs N` (or `-j N`) on `verify`, `suite run`, `suite transitions` or
`suite saves` to run independent cases concurrently. The default is 1; the
range is 1–32. Start with 2 or 4. Each case may run multiple native core
processes, with independent work directories and firmware copies. Choose a
limit that fits available CPU and memory. Use serial execution for cores
that access shared external resources, or to diagnose timeouts.

```sh
retroflux-lab --local retroflux.local.toml verify --jobs 4
retroflux-lab suite run "$LOCK" --reference "$ORACLE" --candidate "$PORT" -j 4
```

Suites still run one after another. Each route replays in frame order and
the report follows manifest order. Worker logs on stderr can interleave.
Lifecycle operation durations depend on machine load; do not use them for
speed comparisons. Generation, inspection, freezing and benchmarking
(including `bench --verify-first`) stay serial.

Frozen `suite run`, `verify`, `suite transitions` and `suite saves` runs
show only warnings and errors from the libretro log callback, even with
`RETROFLUX_CORE_DEBUG=1`. Add `--verbose-core-logs` to include DEBUG and
INFO from both cores. This is separate from `suite transitions --verbose`,
which expands the probe report. Direct writes to stderr are unaffected.

Both cores receive the same inputs from power-on. The reference must match
the lock through the first difference. A case stops at the first mismatch,
but the batch continues. Follow a discrepancy with [a trace](traces.md#trace-a-gameplay-recording)
when the adapter matches the configuration. Known differences still count;
don't drop channels to get a green report.

| Exit | Meaning |
| --- | --- |
| 0 | All selected cases passed this action. A subset is not full acceptance. |
| 1 | Candidate mismatch. Details are reference vs candidate. |
| 2 | Blocked or invalid, including missing data, reference drift, mutual early stop, unavailable memory, empty selection or incomplete freeze. Takes precedence over 1. |

`--json` writes one report on stdout, including case results, counts, build
digests, options, lock identity when available, and coverage among successful
selected cases. For full acceptance check `action == "run"`, `full_suite == true`,
the expected lock checksum and exit 0. Reports identify the selection, selected
count and total. Missing tags in a subset are informational. Setup errors such
as an invalid lock can exit before a report; check the exit code and stderr.

## Check a fast mode against exact replay

`suite fast-mode` asks whether a faster engine produces a run consistent with
small timing changes on the **port's exact machine**. It does not replace
`suite run` against the pinned emulator. In particular, `suite run --fast`
just selects cases; it never relaxes equality.

Start with an existing lock. To exercise the wiring without a ROM, use the
[Pulse lock above](#try-the-whole-loop-without-a-rom):

```sh
"$lab" suite fast-mode "$d/lock.json" --case pulse-motion \
  --exact "$pulse" --candidate "$pulse" --control pulse_stride=2 --window 8
```

Pulse's stride is a deliberately large stand-in, not a proposed tolerance.
For a real port, build a **test-only** exact library with independent timing
options, and use the fast library you want to check. Use release builds and
identical content, peripherals and rendering settings. For example, after
adding the illustrative `test_*` options below, set `CPU` to the port's engine
key, `TEST` to its instrumented export, `PORT` to the new build and `OLD` to a
state-compatible previous build:

```sh
"$lab" suite fast-mode "$LOCK" \
  --exact "$TEST" --exact-option "$CPU=interpreter" \
  --control test_cpu_percent=99 --control test_cpu_percent=101 \
  --control test_draw_percent=99 --control test_draw_percent=101 \
  --candidate "$PORT" --candidate-option "$CPU=recompiler" \
  --baseline "$OLD" --window 600 --slip 4 --json
```

Use one `--control KEY=VALUE` per run. Each overrides **one** exact option;
controls never accumulate. Supply both directions on every relevant clock,
not just CPU. Choose perturbations from the hardware and documented shortcuts,
not the game's score. Keep them fixed across cases. The command checks for a
changed advertised option, not that guest code really used it. Test that in
the port, including whether the host actually permits generated code. The
[JIT preflight](recompiler.md#jit-preflight) shows how to check for actual
entries into generated code, not just a selected option.

The command takes a lock path, not a project alias. Add [firmware mappings](#pin-firmware)
when pinned. Lab validates the lock, recording checksum, length, layout and
content identity, and uses the **candidate** controller layout for every run.
It does not apply upstream options to the port, import upstream states or check
upstream observation hashes. First prove exact mode separately with `suite run`.
Only use trusted paths: all library arguments execute native code.

### How to read a window

1. The exact worker plays from power-on with the frozen inputs. Before each
   non-overlapping window (default 600 steps, final window may be shorter),
   Lab transfers its state, save RAM and RTC in memory to fresh workers and
   carries the visible picture across skipped presentations. Every run gets the
   same inputs, not a new player decision. A restored exact replay must match
   the uninterrupted visible picture and audio hashes step by step.
   A refused state or inconsistent restore blocks the check, not a wider margin.
2. For picture and sound separately, Lab aligns the complete sequences in order
   with a maximum offset (`--slip`, default 4 frames). The path must visit every
   frame on both sides; repeated matches retain their largest error. It measures
   the worst eight-frame mean (whole window if shorter) against each exact run,
   and takes the smallest. `nearest` is 0 for unmodified exact, then 1, 2, … in
   control order. `frame` identifies the peak within that stretch, one-based.
3. Picture distance combines the worst and mean 8×8 tile differences in RGB
   and horizontal detail, with a nonzero floor for different pixels. Geometry
   changes cost a full mismatch. Separately, the number of changes of visible
   pixels or dimensions must fall between the exact runs' minimum and maximum.
   Skips and repeats aren't updates. For a count failure, `frame` points to
   the start of the final sustained gap. Sound compares stereo RMS and difference
   energy at lags of 1–64 samples plus the relative sample-count difference.
4. For each channel Lab holds out each exact run in turn and takes the **largest
   nearest-other error** as `limit`. The candidate never sets the limit. The
   ranking `excess` is the largest positive overshoot, including update-count
   distance divided by window length. No per-title thresholds. Exit 0 means
   inside controls, 1 means investigate, 2 means blocked. Replay a reported
   command from the same directory with `retroflux-lab` on `PATH`; `--case ID
   --from-frame N` runs one window after exact pre-roll. If a worker blocks the
   run, stderr identifies the case, window start and role (including the index
   and option key for a control). Use the printed selector on the original
   command, keeping the same `--window` and controls. Reports and worker errors
   can contain local paths; keep them private.
5. Optional `--baseline` runs the previous library with **candidate options**.
   Compare `candidate_ns` and `baseline_ns` or `candidate_over_baseline` (<1
   means less work). `work_clock` is worker process CPU time on macOS, Linux,
   Android and FreeBSD, monotonic elapsed time elsewhere. This sums only step
   calls including host callbacks, not state transfer, IPC or scoring. It's a
   single cold measurement, not instruction counts or a speed gate. Repeat and
   confirm with [paired benchmarks](#benchmark-a-frozen-route).

Each window also lists `hash_matches` (`hash matches` in text): **all** exact
indices whose visible video **and** audio hashes match the candidate at every
step, in order, without alignment. A skipped picture carries forward the last
visible one, including the picture at the window boundary. `[0, 2]` means both
unmodified exact and the second control matched. `[]` means none did, even if
both aligned errors are zero: the outputs could be shifted, the channel scores
could pick different controls, or the sound summaries could hide differences.
This diagnostic does not change the scores, limits or exit status.

A high score is a lead, not proof. A timing-dependent branch can change the
opponent; a divergent control can also hide a real bug. Inspect the first
visible or audible change and shorten the window to isolate it. Images and
sound are summarized: phase, fine detail and quiet voices can escape detection.

### Port integration and shortcut tests

- Exact defines correct behavior. A fast mode may change **when**, not **what**.
  List each shortcut, the skipped work, maximum error in guest ticks, observed
  speed benefit and a reproducing test. Charge fixed costs exactly (including
  palette loads). Estimate scaling costs such as pixels or instructions only
  within the declared bound. Ship extra accounting only to fix an observed
  picture or sound difference; keep other precision in tests.
- In test builds only, expose startup options via the existing SDK option table
  and libretro export. Compile out both keys and nudge arithmetic in normal
  builds. Preserve the chosen engine and nudge across unserialize, and rebuild
  transient caches. Supply a compatible portable state, host-owned persistence
  and readable software pixels. No new SDK or frontend runtime hooks are
  required. The Lab runner uses Unix libretro workers, not a direct native host.
- Build the normal and `timing-controls` exports from the same revision.
  See the [PSX build and controls](https://github.com/nchapman/retroflux-psx/blob/f462bf5f9a6df4cfd8c247a7cdf291edce0fde26/docs/quality.md#checking-fast-mode-against-the-interpreter)
  and [Dreamcast build and controls](https://github.com/nchapman/retroflux-dc/blob/664e681efe19de7c12a6b08b2f0b98d8b4c4f6b6/docs/recompiler.md#lab-fast-mode-replay).
  For calibration, keep the same window and full control list in the same
  order. First use the normal interpreter as candidate: require `0` in
  `hash_matches`. Then use the test interpreter as candidate with one nudge at
  a time: for the nth `--control`, require `n` in `hash_matches`, not just a
  pass or a match to some other index. Multiple matches are possible when a
  nudge has no observable effect in that window. This checks repeatability,
  not whether the controls cover every legitimate timing difference.
- For native tests use `retroflux-test-host` as a dev-dependency. For each
  operation use [`cost::check`](../crates/retroflux-test-host/src/cost.rs)
  to compare the real exact and fast charges on a deterministic sequence of
  operands. Use zero tolerance for fixed charges. Stateful callbacks can keep independent
  fixtures; rerun from the same initial state through the first failing trial
  to reproduce its charges. Also test boundary operands directly. A wrong
  charge can be masked by another during gameplay.

Lab tests use two public fixtures, Pulse and the diagnostic core, plus planted
signal and cost faults. For state transfer see
[RetroArch 1.22.2's exact-sized state payload](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_save.c#L424-L434);
Lab passes the loader's bytes unchanged, not a frontend save-file container.

### Reading results from recorded gameplay

On Apple Silicon with Lab `1f07827` and the two port revisions above, both
experiments used 600-frame windows, a four-frame slip and the ports' documented
controls. Neither used title-specific settings or new inputs. These runs
predate `hash_matches`: their zero aligned errors do **not** establish
frame-by-frame hash equality with the intended exact runs.

**PlayStation (frozen).** The interpreter matched pinned Beetle PSX on the
`ntsc` and `ntsc-wipeout` locks: 20 cases, 114,720 frames, video, audio, AV
metadata, system RAM and save RAM. The normal interpreter and all four nudges
had zero aligned picture and sound errors on `crash-bandicoot` from 3,601,
`rtype` from 5,401 and `wipeout` from 5,401.

The recompiler fell outside controls in 24 of 200 windows across 13 cases.
All 24 reproduced individually. Eight exceeded the picture limit, 13 the
sound limit and six the update range; some exceeded more than one. Examples
show why the highest score need not be the most useful lead. Append these
selectors to the command in the PSX port's guide, using the `ntsc-wipeout`
lock for `wipeout`:

| Replay selector | What to inspect |
| --- | --- |
| `--case rtype --from-frame 601` | At 916 the candidate showed a 640×478 picture just before switching to 256×240. None of the exact runs showed that intermediate size at this transition. The candidate had 84 updates against 83. |
| `--case wipeout --from-frame 4801` | Both channel scores were inside, but the candidate had 327 updates against 329 in every exact run. The sustained gap began at 4,832. |
| `--case thps --from-frame 4801` | In the warehouse window the picture error was zero and all runs had 150 updates. Sound peaked at 4,927 (0.01296 against 0.01025). That warrants listening, not a diagnosis of a missing voice. |

**Dreamcast (diagnostic only).** A separate local probe used the same scorer
and state transfer on existing Crazy Taxi 2 inputs, not a frozen lock. From
4,321 through 4,920 the interpreter and eight nudges had zero aligned picture
and sound errors. The recompiler had 600 updates, zero picture error and sound
error 0.00033 against 0.11201. This says nothing about Flycast parity: a separate
power-on comparison first differed on video at 432, despite matching audio
and AV metadata for all 4,920 frames. The [unstable reference replay](https://github.com/nchapman/retroflux-dc/blob/664e681efe19de7c12a6b08b2f0b98d8b4c4f6b6/suites/gameplay/README.md#macos-handoff)
blocks frozen-suite verification. Do not use a trial plan as a lock.

## Benchmark a frozen route

**Timing alone does not establish parity.** Run `suite run` separately or
add `--verify-first` when benchmarking both cores. Use a
release build of the host and the exact pinned reference library. Keep the
machine otherwise quiet and compare runs on the same hardware.

```sh
mise exec -- cargo build --locked --release -p retroflux-lab
lab=target/release/retroflux-lab

# Compare all cases before timing; redirect stdout for a machine-readable report.
"$lab" suite bench "$LOCK" --reference "$ORACLE" --candidate "$PORT" --verify-first --trials 5
"$lab" suite bench "$LOCK" --reference "$ORACLE" --candidate "$PORT" \
  --fast --json > bench.json

# Time just one core. Frames 1–4499 run untimed, 4500–5499 are measured.
"$lab" suite bench "$LOCK" --candidate "$PORT" --case "$CASE" \
  --from-frame 4500 --frames 1000 --trials 10 --json --per-frame > segment.json
```

For a project, use `--local retroflux.local.toml suite bench --suite NAME --paired`
instead of passing the lock and core paths. Omit `--paired` for candidate only.

With `--verify-first`, Lab first compares both cores on **every frame** of
each selected recording, even for a short timing interval. It uses the same
lock, libraries, firmware, content, inputs and configured options as the timed
runs. Timed workers check effective options against verification. A difference
exits 1; a blocked check exits 2. Either skips **all** timing. See
`cases[].verification` for the channels, frame reached, candidate settings
and differences. `correctness_checked: true` means the selected routes matched
in the untimed preflight, not that timed output was checked or other cases passed.

With an explicit lock, supply either core or both. `--reference` always checks the pinned build and
uses the lock's reference options. `--candidate` uses the candidate defaults
plus any `--candidate-option KEY=VALUE` overrides. Each trial checks the
recording and loaded content against the lock, starts from power-on in a new
process with isolated directories and any pinned firmware, and uses the original inputs. Timed trials never
run concurrently. Each case starts reference first, then alternates order
on successive paired trials. The default is five trials per core per case.

Benchmark workers discard DEBUG and INFO from the libretro log callback
before formatting, even with `RETROFLUX_CORE_DEBUG=1`. Warnings, errors,
frontend messages and direct writes to stderr are unaffected. Use
`--verbose-core-logs` for diagnostics, not speed comparisons: logging I/O
can dominate the timed step. JSON records `core_log_level` (warn or debug).

Choose `--case ID`, `--fast` or all cases. `--from-frame` starts at 1 by
default, `--frames` defaults to the remainder. An explicit interval must fit
every selected recording; the command never silently shortens it.

### Find a segment to profile

For intervals longer than 60 frames, each case reports the slowest contiguous
60-frame window per core. It ranks windows by the median across trials of
the sum of individual frame times, choosing the earliest tie. This helps
separate sustained costs from a single scheduling hiccup. Copy the reported
`--case`, `--from-frame` and `--frames` flags, or widen the window for more
samples. To attach an external sampling profiler:

```sh
"$lab" suite bench "$LOCK" --candidate "$PORT" --case "$CASE" \
  --from-frame 4500 --frames 1000 --wait-for-profiler
```

The worker prints its PID on stderr after pre-roll. Attach to **that PID**,
then press Enter in the original terminal. This mode runs one trial of one
case on one core. Substitute `--reference "$ORACLE"` to profile the reference
alone. Profiler overhead affects timings; use a separate run for comparisons.

### What the numbers mean

- Individual samples surround the unpaced session step, including the
  libretro host and callbacks. Video is discarded with repeat support and
  audio is accepted without playback. No window or audio device is opened.
  Hardware cores still render and synchronize, but the timing worker no
  longer downloads pixels it would discard. Remeasure both sides with
  the same Lab build; don't compare older hardware timings that include
  [readback](hardware-bench.md#when-frames-cross-to-the-cpu) against these.
- Elapsed time covers the entire measured loop, including clock reads,
  iteration and storing samples. Loading, pre-roll, input decoding, option
  checks, hashing, IPC, teardown and statistics are outside this interval.
- Mean and fps use total loop time and actual frame count. Case and suite
  summaries pool all measured trials, not averages of rates. Median, p95
  and p99 use nearest rank on pooled step samples (lower middle for even
  counts). Text shows microseconds; JSON times are nanoseconds.
- JSON identifies the lock, core hashes, intervals and effective options.
  `cases[].trials[]` is in execution order; `--per-frame` adds `samples`
  with one-based `frame` and `ns`. `slowest_window` is keyed by side.
  `aggregate` includes repeated frames from all selected cases.
- For successful paired runs, `comparison.speedup` is candidate fps divided
  by reference fps. `comparison.ranked_cases` sorts by extra candidate
  milliseconds per trial, largest first. Negative means time saved.
- Exit 0 means timing completed; without `--verify-first` outputs may differ. A
  short replay reports actual counts. A failed case stops its remaining
  trials, suppresses the suite aggregate and exits 2 after the other cases.
  A silent worker times out after five minutes plus one second per ten
  replayed steps (including pre-roll). The wait for Enter is not timed.
  Invalid arguments or lock errors can exit 2 before a report is written.

## Check lifecycle transitions

Use the same lock, core paths, candidate options and selection flags. No new
recording, player, save directory or manifest fields are needed.

```sh
"$lab" suite transitions "$LOCK" --reference "$ORACLE" --candidate "$PORT" --fast
"$lab" suite transitions "$LOCK" --reference "$ORACLE" --candidate "$PORT" --full-context --json
```

For SDK ports with host-owned persistent storage, start with a window that
actually changes storage. Require at least one exercised case:

```sh
"$lab" suite transitions "$LOCK" --reference "$ORACLE" --candidate "$PORT" \
  --host-owned-saves --discover-save-change --min-exercised save-ownership=1
```

Run this **in addition to** the normal sweep: discovery can skip games with
no persistent changes. To check actual files across frontend launches, use
[`mise run saves:check`](autosaves.md#verify-saves-without-a-game-or-display).

Read the last line for the **run verdict**. The case counts alone don't tell
you whether a coverage minimum was met. Skipped probes are listed by reason
and flagged on a passing run. Add `-v` (`--verbose`) for full build and suite
hashes, sizes and operation timings. `--json` always includes those details.

### What the probes measure

Each probe starts in fresh workers. If the lock records shutdown on the last
step, reset and state use only the preceding live steps and skip if too short.
Battery can still read the final RAM. The three default checks run independently:

- **Reset** compares the first 60 steps (or the whole recording if shorter) on
  the case's channels, checking the reference against the lock. It then resets
  both live cores and repeats the same inputs against each other. A difference
  before reset prevents the reset comparison. Reset need not equal power-on.
- **State** captures the candidate halfway through the recording, runs up to 60
  more steps, restores and repeats them. Video, audio and AV settings must
  match at each step. No cross-core state exchange or battery rollback is
  assumed. Short recordings without a midpoint and unsupported states are skipped;
  rejected capture or restore blocks the check.
- **Battery** compares candidate save RAM before and after the whole recording.
  If it changed, the worker must close successfully before those bytes are
  copied to a new candidate worker and read back before its first step. Absent
  or unchanged RAM is skipped. This checks memory transfer, not disk I/O, RTC
  behavior or whether a game can resume from its menu.

**`--full-context` adds a fourth probe, `full-context`.** A fresh candidate
worker repeats the state experiment with the same checkpoint, inputs and exact
per-step video, audio and AV comparisons. At the checkpoint it captures state,
save RAM and RTC without stepping between them. It restores **save RAM, then
RTC, then state**, so the core sees the checkpoint's persistent data during
state load. Absent regions count as zero bytes. The same short-recording and
unsupported-state skips apply; invalid regions, size changes at restore and
rejected operations block the probe.

A `state` failure with a `full-context` pass suggests a dependence on persistent
data. **The failure still counts.** This test doesn't rewind the [host clock](rtc-verification.md),
files or other external inputs. Lab keeps the extra checkpoint in worker memory;
no payload goes into the report, lock or save files. `bytes` is the combined
state, RAM and RTC size; capture and restore timings include all three.

**`--host-owned-saves` selects a different restore contract.** Use it only
for cores whose snapshots must leave persistent memory alone. Instead of
`state`, the `save-ownership` probe runs the same segment, then compares
live save RAM and RTC byte for byte immediately before and after loading
machine state. It fails on any change during load. Otherwise it skips if
both regions are absent or still match the checkpoint: without newer bytes
the segment cannot demonstrate protection against rollback. A separate `full-context` probe always runs in
this mode to test exact playback from identical inputs and storage.
Reset and cold battery transfer are unchanged. Don't combine this flag with
`--full-context`, which retains the original state-only playback requirement.

### Target a replay window

```sh
"$lab" suite transitions "$LOCK" --reference "$ORACLE" --candidate "$PORT" \
  --case "$ID" --checkpoint 0 --checkpoint 1200 --replay-length 300 --json
```

- `--checkpoint N` means **after N completed steps**. Zero is just after
  load. Repeat up to 16 times in the order to test. Each gets its own worker
  and prefix from power-on. Reset and battery still run once per case.
- `--replay-length L` (1–3600, default 60) selects steps N+1 through N+L,
  inclusive, clipped to the last live step. A final shutdown is never part
  of this window. An explicit checkpoint with no live step left blocks that
  probe. Without a selector Lab uses half the live length rounded down and
  skips routes with fewer than two live steps.
- Instead of explicit checkpoints, `--discover-save-change` scans the candidate
  from load for the first live boundary where save RAM or RTC bytes differ.
  The window **ends** on that step and starts up to L steps earlier. This
  catches writes even if the next step changes the bytes back. No change
  means a skip, not evidence of a successful restore. Discovery uses hashes;
  it doesn't edit storage or report its contents.
- Each result records `checkpoint`, `window_end` (inclusive) and
  `first_mismatch` where applicable. A later pass never cancels a failure.

### Catch memory drift before the next step

```sh
"$lab" suite transitions "$LOCK" --reference "$ORACLE" --candidate "$PORT" \
  --full-context --replay-memory system,vram,save,rtc
```

Request only regions the **candidate** exposes. Lab checks memory hashes
immediately after restore, before the first instruction can overwrite a bad
value, then after every replayed step. `system` and `vram` apply to state-only
and full-context replay. `save` and `rtc` require `--full-context` or
`--host-owned-saves` and apply only to full-context replay. The ownership
probe always compares live persistent data across the state load, not against
the older checkpoint. Missing or invalid requested regions block the affected
replay. The reference, reset channels and frozen lock do not change.

### Read coverage separately from case results

`transition_coverage.probes` contains only requested probes. Each entry counts
pass, fail, blocked and skip **outcomes** across selected cases, with a
`skip_reasons` breakdown. Multiple checkpoints produce multiple outcomes.
A requested probe with no result for a case contributes to `not_started_cases`
instead. A case can pass even if every ownership check skipped.

`exercised_cases` counts each selected case **once per probe** if any attempt
reached the check and produced a pass or failure (`exercised: true`). A
mismatch **before** reset fails the case but cannot count as a tested reset.
A failure after reset counts as evidence the check ran, not a pass.
Use repeatable `--min-exercised PROBE=CASES` with a positive minimum for
`reset`, `battery`, `state`, `save-ownership` or `full-context` as requested.
An unmet minimum appears in `transition_coverage.unmet` and exits 2 without
changing case verdicts. A fast subset cannot earn credit for unselected cases.

Inspect `cases[].transitions[]` for `pass`, `skip`, `fail` or `blocked` and
an explanation. Skips do not fail the case. A mismatch exits 1; blocked checks
exit 2 and take precedence. These probes don't earn gameplay tag coverage
or replace `suite run`. Candidate `timings_ns` are single elapsed samples
around session operations inside the worker, excluding socket traffic and
observation hashing. Compare repeated release runs on the same machine;
there are no timing thresholds.
