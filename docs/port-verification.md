# From gameplay to an emulator acceptance suite

**Proposal.** Before starting a port, use the original emulator to build a
repeatable answer to “How will we know when we're done?” Start with the games
people want to play. A console with no public hardware tests should still have
an acceptance suite.

**The player plays. Retroflux records.** Ask a player to start a new game and
win the first battle. Don't ask it to manage files, recognize emulator bugs or
write tests. Once Retroflux has a verified sequence of controller inputs, we
can exercise that battle on every build without another model call.

We have [input movies](movies.md) and [Game Boy CPU traces](traces.md).
On Unix we also have [two-core comparisons](diff.md) and a
[playtester prototype](playtest.md) that ranks short, fixed-duration inputs.
[Gameplay suites](suites.md) support batch generation, review, freezing and
offline comparison. Free-form action sequences and automatic capability
discovery remain proposals.

## The pipeline for each port

```text
Prepare once, before implementation
  Pin oracle and scope → select games and goals → play on the oracle
       → replay from power-on → review coverage → freeze acceptance cases

Repeat during implementation (no player required)
  Same inputs → oracle and port → first difference → reproduce, fix, replay

At handoff
  Run full suite → independent completeness review → preserve matching revision
       → evaluate deliberate improvements separately
```

### 1. Choose what to reproduce

Pin the upstream revision, binary digest, build settings, model, firmware
identity and effective options. [Match one configuration exactly](design.md#match-the-oracle-first),
not every combination upstream supports. For example, choose one audio filter
and match its samples. The port needn't expose a filter menu.

Have a preparation agent review the upstream project and draft a short
inventory of required behavior: hardware variants, timing, graphics, sound,
mappers, input, persistence and peripherals. Record explicit exclusions.
Describe behavior, not a checklist of upstream classes. The owner approves the
scope and any changes to it. Follow the upstream license for port work and the
[compatibility research rules](clean-room.md) for frontend work.

### 2. Pick games and objectives

Start with popular games across genres from a local, lawfully available
collection. Use cartridge metadata to spot missing models and mappers. Give
each session a concrete objective that takes it beyond the title screen:

| Example | Ask the player | Why keep the route? |
| --- | --- | --- |
| Pokémon Red | Choose a starter and finish the first battle | Dialogue, menus, transitions, battle audio |
| Tetris | Start a game and clear a line | Input timing, piece movement, line animation |
| Super Mario Land | Get as far as you can in the first level | Scrolling, collisions, death and restart |

A failed jump followed by a respawn can be a better test than a flawless run.
Keep it under an accurate description. A recording that loops on the title
screen for ten minutes isn't ten minutes of gameplay coverage.

### 3. Let the player play

Run a persistent headless session. Give the player a goal, the controller
layout and the current picture. Pause emulated time while it decides. Accept
a short sequence of button combinations and durations, then return the new
picture. A few evenly spaced frames can convey motion better than one image.

**Proposed free-form protocol (not implemented).** A player might reply:

```json
[
  { "buttons": ["right"], "steps": 12 },
  { "buttons": ["right", "a"], "steps": 8 },
  { "buttons": [], "steps": 4 }
]
```

Retroflux would validate the actions, advance up to 24 steps and record the
actual controller snapshot for each step. A repeat frame still counts;
multiple polls don't advance the recording. Neither model latency nor
observation frequency should change the inputs.

**Proposed session budgets (not implemented).** Stop on shutdown, error or
a limit on steps, decisions, elapsed time or cost. The [prototype](playtest.md)
already limits decisions and checks a fixed ten-minute deadline.

The player can be a person, script, vision model or decision model. Keep the
interface independent of the provider. A local protocol or MCP adapter can
expose the same loop without putting model dependencies in the SDK or cores.
Keep observations local unless the owner approves sending them to a provider.

**Give decision models useful choices.** A visual agent can try a new game
without a custom memory map. A model that only ranks structured choices needs
someone to produce them. For a difficult jump, the harness could try several
short action sequences from a checkpoint, summarize where each landed, and
ask the model to choose among outcomes. Compare it against a simple scripted
selector before paying for inference. Add game-specific, read-only state
decoders only where the extra progress justifies maintaining them.

**Keep only real input timelines.** When exploring branches, restore the
recording cursor with the machine and retain only the chosen branch's inputs.
If snapshots omit persistent data or don't restore reliably, replay the prefix
from a fresh start. Never splice together actions that require a memory edit or
an unrecorded restore. The final movie must work without checkpoints.

### 4. Turn play into a trusted case

Retroflux closes the recording. Before accepting it, check two distinct things:

1. **Did something useful happen?** Review a short filmstrip or check an
   independently measured milestone. Don't trust the model's success report.
   Label the actual event and note the step where it occurred.
2. **Does the route reproduce?** Replay the movie from power-on on fresh
   oracle instances, without the player, save states or user preferences.
   Compare the runs with each other and against observations from the selected
   route. Confirm the milestone, expected end step and shutdown behavior.
   Quarantine unstable cases and diagnose clocks, initialization or settings
   before using them to judge a port.

The suite manifest should identify each case by a stable name, objective,
content and movie digests, oracle configuration, input budget, expected
milestones, comparison channels and associated capabilities. Movies contain
inputs, **not** core settings or firmware. Keep those identities separately.
Pin expected observations or digests so an oracle update can't silently change
the test. Keep ROMs, firmware, saves, private recordings and raw captures out
of Git. Missing local assets must be reported, not counted as passes.

### 5. Check what gameplay missed and freeze the suite

Map the selected cases back to the capability inventory. A popular game
collection might never exercise a clock latch or serial interrupt. Add focused
synthetic programs, persistence round trips and public conformance tests where
available. Record how each test signals completion, including explicit failures
and timeouts. Run the same tests on the oracle before setting expectations.

If gaps remain, instrument the upstream emulator where permitted. Measure
which upstream branches each game or input sequence adds. Try seeded input
variations, retain useful routes and select a small subset for fast feedback.
Coverage helps find omissions; it cannot establish correct timing or substitute
for an observed result. Recheck selected routes on the normal pinned build.

An independent reviewer should challenge missing capabilities and weak
workloads. Resolve gaps or agree on explicit exclusions before freezing a
versioned suite. The implementation agent can add tests, but changing the
oracle, shrinking budgets, dropping channels or weakening expectations requires
review. Don't regenerate expected results from the candidate.

### 6. Port against the suite

Give the implementation agent one fast subset for iteration and one full
acceptance run. Both should use the same case definitions. A failure should
name the case, builds, first differing step and channel, expected and actual
observations, and a command to reproduce just that case.

For a [frozen suite](suites.md), repeat the original candidate options:

```sh
target/debug/retroflux-lab suite run "$LOCK" --reference "$ORACLE" --candidate "$PORT" --case "$ID"
```

For a standalone movie with matching default settings:

```sh
target/debug/retroflux-lab diff --reference "$ORACLE" --candidate "$PORT" \
  --replay-input "$MOVIE" "$GAME"
```

For nondefault settings, include the appropriate side-specific overrides.
Fix the first unexplained difference and replay. For Game Boy, [trace the same
route](traces.md#trace-a-gameplay-recording) shortly before the mismatch when
the adapter matches the configuration. Narrowing a comparison is useful for
diagnosis; restore the full checks for acceptance.

## Definition of done

The first milestone is **parity on the agreed scope**, not a claim of perfect
hardware accuracy. The full report should keep these results separate:

| Check | Required evidence |
| --- | --- |
| Completeness | Every required capability has an implementation and evidence. Independent review finds no material omissions or test-specific shortcuts. |
| Oracle parity | All frozen cases run to their expected endpoints and match exactly on the agreed observations. No unexplained differences. |
| Hardware behavior | Record independent test verdicts for both builds. A shared hardware failure can match the oracle but remains a hardware failure. |
| Integration | Native and exported runs agree. Reset, battery data, clocks and state restoration work where in scope. Compare behavior across emulators, not opaque state bytes. |
| Engineering | Project checks pass. Measure sustained play against agreed device budgets in release builds without tracing, including representative low-end hardware. |

Report **pass** only when every required check is satisfied. Report **fail**
for a known defect or unmet requirement and **blocked** for missing evidence,
unstable references or decisions the agent can't make. Include the smallest
reproduction and the next action. Bound the review and investigation budget;
don't turn a blocker into an endless search or a silent waiver.

Preserve the matching revision. Only then evaluate improvements one at a time,
using hardware evidence and keeping exact checks for unaffected behavior.
Where no independent tests exist, the oracle may be the only correctness
reference. For [Retroflux GB](gambatte.md), apply this retrospectively: record
known improvements and remaining parity gaps rather than undoing verified work.

## What to build first

1. **Prove the loop with Pulse.** The [prototype](playtest.md) now records
   selected inputs, verifies the movie from power-on and has a regression
   test for the first difference after a known stride change.
2. **Pilot a visual player on Gambatte.** Try the three games above with short
   budgets and no game-specific adapters. Compare against simple scripted
   inputs. Measure useful events reached, repeatability, model calls, elapsed
   time and cost per accepted route. Don't optimize for completing games.
3. **Make the results reusable.** [Freeze a small suite](suites.md)
   from accepted routes. Run a fast subset and a full suite against the same
   oracle, a known mismatch and the GB port. Verify that a missing movie or an
   early stop cannot produce a passing report.
4. **Improve the weakest step.** If players stall, try filmstrips, checkpoint
   search and decision models. If routes are redundant, try coverage-guided
   selection. If capabilities are missing, generate focused tests. Validate
   the process on a second console before generalizing it further.

The goal for the next port is to hand a fresh agent a pinned oracle, an
approved scope and a runnable suite **before it writes the emulator**.

## Related experiments

- [VideoGameBench Lite](https://arxiv.org/abs/2505.18134) pauses games during
  model inference and explores the limits of screen-only play.
- [Jev Plays Pokémon Red](https://github.com/christianmat/jev-pokemon) shows
  what a decision model can do with game-specific observations and actions.
- [Jev Mario](https://github.com/4esv/jev-mario) compares direct control with
  ranking simulated outcomes and includes deterministic controls.
