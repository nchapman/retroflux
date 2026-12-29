# Start an emulator port

**Emulator ports are not clean-room projects.** Read the pinned upstream
source and start implementing the Rust machine. In parallel, make sure
another developer can reproduce a named event from power-on without a
player, prior saves, network connection or knowledge of the game.

For a new repository, [scaffold the SDK and libretro workspace](scaffold.md).
For an existing port, [configure Lab directly](projects.md) without replacing
its plans or regenerating its recordings.

## Recommended path

Use upstream source to understand algorithms, timing, initial conditions and
compatibility choices. Record the revision, relevant files, licenses and
notices. Respect the port's licensing obligations. The frontend research
policy does not restrict emulator source inspection. Use the pinned binary
to verify results, not to rediscover every implementation detail by probing.

**One correctness target: reproduce the pinned upstream emulator.** Match
its observable behavior, including quirks, for the agreed configuration and
inputs. Defer external hardware and conformance suites. A pass means oracle
parity on the tested routes, not a claim about physical hardware.

Use the port's presets and **an approved decision player** for new gameplay.
Generate one route on the pinned reference, watch it, then freeze it. Run
the frozen inputs offline from then on. Follow an existing port's explicit
player policy; otherwise reserve offline novelty for testing the tools.
If approval or the endpoint is missing, report the blocker. Don't improvise
a replacement recording.

## First session

1. From the Retroflux checkout, [install the prerequisites](../README.md#quick-start)
   and [run the Pulse suite](suites.md#try-the-whole-loop-without-a-rom) on Unix.
   Get two matches, then deliberately change the stride and see the first bad
   pixel at frame 2. That tests the comparison before you depend on it.
2. In the port repository, read its plan, suite instructions and `mise tasks`.
   If a suite exists, use its presets, pinned build and tasks. For example,
   [GB Color requires the decision player](gambatte.md#record-new-gameplay).
   **New recordings** means use the generator, not handwritten inputs.
3. For a new system, [pin one configuration](#pin-the-experiment), then
   [copy the starter plan and record one route](suites.md#record-a-new-route).
   **Stop for review after one replay.** Name the event and its step. If the
   goal was gameplay and the route stayed in menus, revise the preset and
   try again in a fresh directory. Don't generate a batch from that preset.
4. Freeze the reviewed pilot and compare the reference to itself. Expand to
   each in-scope mode. Hand off a versioned lock with a fast subset for
   iteration and a full run for acceptance, not two sets of expectations.
5. Have a second developer reproduce the case from the [handoff](#handoff-template)
   without a player. In parallel, build [one end-to-end test](#build-one-end-to-end-test).

### Brief for a new port agent

Copy this into the new port's first task. Replace the bracketed fields.

> Port [system/mode] from [trusted reference revision] in [port repo].
> This is not clean-room work. Read the upstream source, check licensing
> and implement the power-on path early. Probe specific discrepancies.
> Start with Retroflux's `docs/port-verification.md` and `docs/suites.md`.
> For a CPU, start with the [checked instruction toolkit](authoring-patterns.md#write-a-cpu).
> Test reserved encodings, operand aliasing and ordered accesses against
> the pinned source. Run production dispatch in tests and frozen replay.
> Use only the pinned emulator to set expected behavior. Don't add external
> correctness suites or chase conflicting verdicts.
> Confirm scope and exclusions. Reuse existing frozen inputs. If missing,
> arrange one route for [goal] with the approved decision player in parallel.
> Use existing port tasks or Lab, not manual input. Stop and report missing
> prerequisites. Show what the replay actually reached before expanding the
> suite. Keep assets private. Provide repeatable generate, inspect, freeze,
> fast, full and single-case commands, the lock digest and the handoff below.
> Demonstrate a passing self-comparison and detection of a known mismatch
> (Pulse is fine). Don't change another port's fixtures or the shared SDK.

### When to use other tools

| Task | Use |
| --- | --- |
| Record new acceptance cases | Port's `suite:generate` task if available, otherwise [Lab `suite generate`](suites.md#record-a-new-route) |
| Explore one goal or extend a verified prefix | [Lab `playtest`](playtest.md#continue-from-a-verified-recording) |
| Check a neutral boot sequence | [Headless recording and replay](recordings.md); not a gameplay route |
| Adopt existing `.rfr` files | Skip generation; [inspect, watch and freeze](suites.md#review-then-freeze) |
| Recheck a port | [Lab `suite run`](suites.md#run-on-a-port) on the approved lock, never regenerate |
| Investigate a timing-loose engine | [Lab `suite fast-mode`](suites.md#check-a-fast-mode-against-exact-replay) against the port's exact mode and timing controls |

## Pin the experiment

The reference here is the **upstream emulator**, not the RetroArch frontend.
Choose a trusted software libretro build. Record its revision, binary digest,
platform, build flags, license and file notices. Label instrumented builds
separately. Check the port's licensing obligations before translating code;
the [frontend research policy](clean-room.md) is a separate matter.

Agree on one [target configuration](design.md#match-the-oracle-first). Record
model, firmware or boot state, clocks, effective options, controller mapping and
initial storage. Inventory timing, graphics, sound, memory mapping, input,
persistence and peripherals. Name exclusions and who approves changes. Lab
workers use empty system and save directories. If boot requires external
firmware or the input device isn't supported, report that blocker rather than
quietly testing a different configuration.

Keep one private workspace per port, mode and trial. Commit portable plans,
presets, synthetic fixtures, checksums and repeatable commands in the port
repo. Follow the port's [recording policy](recordings.md#version-a-recording).
Ignore private content, trial recordings, locks, saves, reports and captures.
Pin the approved lock's digest and arrange access to its exact assets.
Regenerating a similar recording doesn't recover a missing acceptance input.

## Organize suites by purpose

The port owns the recordings and decides what blocks a release. Retroflux Lab
provides the replay and comparison tools. Start with one acceptance plan.
As coverage grows, follow the [Game Boy example](gambatte.md#compare-a-run):
name groups by what a result means, not by file format or generation date.

| Under `suites/gameplay/` | What belongs here | How to use it |
| --- | --- | --- |
| `acceptance/` | Reviewed routes the port promises to match | Require every case in every agreed mode to pass. A fast subset is for iteration only. |
| `compatibility/` | Additional frozen routes, including known differences | Compare just as strictly. Track the first difference without changing the acceptance baseline. |
| `diagnostics/` | Targeted frozen replays or live probes | Compare frozen cases exactly. For live probes, report observations, not a parity verdict. |
| `presets/` | Starting points for new trials | Generate in a fresh workspace, never over reviewed inputs. |

Keep a plan and checksum file per mode, for example `acceptance/dmg.json`
and `acceptance/dmg.sha256`. Private directories can keep stable IDs even
when public names change. Record the Lab revision needed for each group so
trying a new recording format doesn't silently change the acceptance tools.

A game can appear in several [frozen suites](projects.md#broader-coverage-and-live-diagnostics). Identify a reproduction by **lock
and case ID**: two runs of the same title may reach different events. If a
compatibility case catches a bug, replay that exact case after the fix.
Promote it to acceptance only through an explicit review of the new baseline.
Don't replace an older route or drop a channel to get a pass.

Run [lifecycle checks](suites.md#check-lifecycle-transitions) separately.
Matching output from power-on doesn't test reset, restore or save ownership.
For an [uncontrolled clock](rtc-verification.md), keep live comparisons
separate so an unstable observation can't prevent other cases from freezing.

Keep everyday commands in `README.md`, private installation and tool pins in
`setup.md`, measured results and reproduction steps in `results.md`, and
resolved investigations in `history.md`. Report reference self-replay and
port comparisons separately, including failures and blocked cases.

### Choose routes by the events they reach

Pick popular games across genres, then look for missing models and mappers.
Ask for a scroll across a seam, a lost life and restart, or a dialogue that
leads to battle. Record **what actually happened and at which step**. The GB
team kept a Mario Golf route as character creation, not a tee shot. They
excluded a perfectly repeatable Top Gear Pocket 2 route that stayed in menus.
Novelty can reward opening and closing the same menu. Watch the replay.

`inspect` replays twice on fresh reference instances. Investigate unstable
clocks, settings or initialization before judging a candidate. `freeze`
checks the reviewed observations with two more replays. Neither verifies
that a label is true. Have another developer challenge missing coverage.
For gaps, run a small focused program on the same oracle and capture the
missing observation. If the reference is unstable or the channel is unavailable,
report it as blocked. Don't weaken checks or derive expectations from the port.

## Build one end-to-end test

Start with the [native SDK](../CORE_SDK.md) and a thin libretro export of the
same machine. Use a tiny generated cartridge or equivalent fixture that reads
a button, writes a recognizable RAM value and emits pixels and stereo samples.
Check both paths, then unload and start fresh. Test cross-restore between the
native and exported forms of **your own** core. See the [Pulse parity tests](../apps/retroflux/tests/pulse.rs).

Before adding a second device, draw one instruction crossing a presentation
deadline. Mark the input sample, bus accesses, interrupt decision, video
submission and audio drain. Agree on the time unit, who advances it, what ends
a host step, how overshoot carries forward and when output may repeat. If two
developers draw different boundaries, write that test next.

## Work backward from the first difference

Run each build against itself from fresh storage, then run the strict combined
comparison. For a locked case, set `LOCK`, `ORACLE`, `PORT` and `ID` as in
[the suite guide](suites.md#run-on-a-port). Repeat any candidate overrides.

```sh
lab=target/debug/retroflux-lab
"$lab" suite run "$LOCK" --reference "$ORACLE" --candidate "$PORT" --case "$ID"
```

Use [`diff --first-per-channel`](diff.md#find-each-channels-first-difference)
with the same recording, content, channels and **both sides' settings** to find
which symptom came first. Replay the prefix from power-on; start collecting
events just before the failure. Keep the last matching events too. Use the
[GB trace adapter](traces.md#trace-a-gameplay-recording) only for supported GB
configurations; other ports need their own machine-level instrumentation.

| Observation from GB | Test before changing the obvious component |
| --- | --- |
| RAM differed before the first instruction | Compare boot state, fill patterns and physical bank order. A CPU address sweep can include mirrors or locked bytes. |
| Same write to `$CFFB`, same tick, different host steps | Check the presentation cutoff, interrupt entry and overshoot before changing address mapping. |
| Super Mario Land audio diverged at frame 87 | Compare sample counts, timed register writes and the pre-filter mix. Timer interrupt entry was four CPU ticks late at frame 83. |
| Catrap showed a stale pixel after a scroll write | Identify what the fetcher already latched. Apply the write to future fetches, not the whole line. |

Reduce the first unexplained difference to a failing synthetic test. Fix one
cause, replay the original route, then restore all checks. Record the next
difference if the first masked another. A trace adapter can omit events; check
what it observes before deleting a real bus access to make traces agree.

## Test time, state and persistence

Use the [optional building blocks](authoring-patterns.md) and
[conformance checks](conformance.md) to check the port against itself
before attributing a discrepancy to a reference implementation.

- **Batch only until the next observer.** An early synchronization is safe;
  a late one can miss an interrupt, DMA access or register poll. Preserve
  fractional phases, even for silent channels. Settle work at the old rate
  before switching clocks.
- **Compare a simple path with the optimized path.** Give one a long budget
  and the other short slices ending at the same instruction boundary. Check
  pending interrupts *before* forced synchronization, then compare deterministic
  state within one format. Resume both and compare subsequent outputs. A GB
  renderer drew the right pixels but left the wrong FIFO and partial fetch
  state. Document each cache's source, invalidating writes and restore path.
- **Separate reset, rewind and persistence.** Run [transition probes](suites.md#check-lifecycle-transitions).
  Check the prefix before blaming reset. `--full-context` also restores RAM
  and RTC before state; a pass there never cancels a state-only failure.
  If the SDK requires preserving current save RAM and RTC, use
  `--host-owned-saves` to check that invariant and replay the full checkpoint.
  [Find a window with writes](suites.md#target-a-replay-window) and check the
  exercised case count. [Compare memory](suites.md#catch-memory-drift-before-the-next-step)
  to catch invisible drift. Use [the frontend save workflow](autosaves.md#verify-saves-without-a-game-or-display)
  for files and [separate RTC bytes from elapsed time](rtc-verification.md).
  Independently test disk persistence across launches, newer battery data
  after restoring an old state, and rejection of corrupt or wrong-game states
  before mutation. Never compare unrelated emulators' opaque state bytes.

## Measure representative work

[Benchmark frozen routes](suites.md#benchmark-a-frozen-route) in release mode
without tracing. Alternate core order. Rank costs by **frames × excess time
per frame**, then inspect slow windows separately. Count work outside timed
runs and profile each core alone. On GB, reducing one game's mix spans from
about 18,262 to 643 per frame moved the six-route mean only from 176.4 to
172.9 µs/frame. That was a reason to profile other devices, not tune the mixer
again.

Keep each fast path beside its fallback. Explain why no observer intervenes,
what state survives and where detailed execution resumes. Recheck strict
output and rerun release trials after refactoring. A faster mismatch is still
a mismatch. Test pacing on representative target devices too.

## Definition of done

Run the [full frozen suite](suites.md#run-on-a-port) after checking that each
build reproduces its own output. Report matched, differing and blocked counts.

- **Pass:** every case matches the pinned oracle on every agreed channel from
  load through the expected endpoint. Record the revision and lock digest.
- **Fail:** any observed difference, even a known or intentional one. Record
  the last match, first differing step and values, and one-case replay command.
- **Blocked:** missing inputs, unstable reference, unavailable observations
  or incomplete coverage. Report any observed differences too.

A fast subset is for iteration only. Keep project checks, native/export parity
and lifecycle tests as integration checks. Report sustained performance
separately. Neither integration nor speed establishes emulator correctness.

## Handoff template

Copy into each port's `PLAN.md`. Use `unknown` or `blocked` rather than blanks;
keep sensitive values and machine-local paths out of committed instructions.

```text
Scope: models / capabilities / exclusions / reviewer
Reference: source revision / binary digest / platform / flags / license and notices
Start: model / firmware / options / storage / clocks / input mapping
Step: time unit / owner / stop event / overshoot / repeats / audio phase
Suite: version / lock digest / content and input hashes / reached events and steps
Commands: prerequisites / generate / inspect / freeze / fast / full / one case
Oracle: self-replay / channels / full-suite matched, differing and blocked counts
Integration: project checks / native-export parity / cross-restore
Gap: last match / first differing step, tick and value / blocked observations
Lifecycle: reset / restore / battery transfer / disk / rejected states
Performance: host / build / trials / weighting / slow window / output parity
Next test: smallest reproducer / pinned oracle observation
```
