# Gameplay acceptance suites (Unix)

Use `retroflux suite` to turn a set of [input movies](movies.md) into a
repeatable comparison. **Generate occasionally, replay offline on every build.**
The port supplies a trusted libretro library. It doesn't need a model, a
prompt, a network connection or a save state.

A **plan** is editable: what to play, which movies to keep and what you saw.
A **lock** is a reviewed snapshot of that plan and its reference observations.
Run the lock, not the latest plan. Passing means parity on those observations,
not a win in the game or proof of [hardware correctness](port-verification.md).

## Try the whole loop without a ROM

From the repository root on macOS (use `.so` on Linux):

```sh
mise exec -- cargo build --locked -p retroflux -p retroflux-pulse-libretro
rf=target/debug/retroflux
pulse=target/debug/libretroflux_pulse_libretro.dylib
d=$(mktemp -d target/pulse-suite.XXXXXX)
cp examples/suite/pulse.json "$d/plan.json"
"$rf" suite generate "$d/plan.json" --reference "$pulse"
"$rf" suite inspect "$d/plan.json" --reference "$pulse" --json > "$d/review.json"
"$rf" suite freeze "$d/plan.json" --reference "$pulse" \
  --review "$d/review.json" --output "$d/lock.json"
"$rf" suite run "$d/lock.json" --reference "$pulse" --candidate "$pulse" --fast
"$rf" suite run "$d/lock.json" --reference "$pulse" --candidate "$pulse" --json
```

The [example](../examples/suite/pulse.json) includes observations for the
default offline player. Expect one fast case and two full matches. Now change
only the candidate's speed:

```sh
"$rf" suite run "$d/lock.json" --reference "$pulse" --candidate "$pulse" \
  --case pulse-motion --candidate-option pulse_stride=2
```

Expect exit 1 and a video difference at frame 2, pixel (1, 0). Use `--case ID`
with the same libraries and options to reproduce a failure from a longer run.

## Prepare a private plan

Use a fresh directory under `.retroflux/suites/` or outside the repository.
Keep games, recordings, locks, reports and screenshots out of Git. Use only
trusted plans and libraries: a plan can name local files, and a core executes
native code. A checksum catches accidental edits; it is not a signature.

For example, after reviewing a movie you already have:

```json
{
  "version": 1,
  "reference_options": [],
  "required_tags": ["respawn"],
  "cases": [{
    "id": "platformer-restart",
    "content": "games/platformer.zip",
    "movie": "movies/restart.rfm",
    "goal": "Advance through the first level",
    "compare": "video,audio,av,system",
    "fast": true,
    "tags": ["jump", "collision", "respawn"],
    "milestones": [{"frame": 504, "label": "Restarted with one fewer life"}]
  }]
}
```

- Use a nonempty `cases` array. Each case needs a unique `id` (ASCII letters,
  digits, dot, hyphen or underscore), `movie` and `goal`. Omit `content` for
  a no-game core. Relative asset paths resolve beside the plan and lock.
- `reference_options` is a list of `KEY=VALUE` overrides, applied to every
  reference session. The candidate uses **its own defaults** unless given
  repeated `--candidate-option KEY=VALUE` arguments. Workers use fresh, empty
  system and save directories; this workflow doesn't supply external firmware.
- `compare` defaults to `video,audio,av`. Use the same exact channels and
  semantics as [diff](diff.md). Include `system`, `vram`, `save` or `rtc`
  only when available and deterministic. These comparisons don't inform the
  player. Shutdown is always checked. Frame 0 is before the first emulation step.
- `fast` defaults to false. `tags` describe observed coverage. List the tags
  you require across the whole suite in `required_tags`. These are **reviewer
  labels**, not measurements of branches, hardware features or player success.

### Generate new recordings (optional)

Skip generation for existing movies. Otherwise supply `decisions` (1–128),
`hold` (1–60 steps per decision) and `choices` (2–8 distinct P1 chords, e.g.
`["idle", "start", "right", "right+a"]`). Create the parent directories.
Leave milestones out until review. A declared budget must match the movie
length exactly. For a manual recording, omit all three generation fields.

`generate` uses the [playtester](playtest.md), verifies the selected inputs
from power-on and never replaces a file. Default `novelty` and `--player first`
are offline. Only `generate --player model --endpoint "$DECISION_URL"` sends
instructions and screen previews to a trusted decision server. Include game
controls and rules in `goal` for that mode. Each case gets its own playtest
budget. Successful files survive other cases failing. To retry one case use
`--case ID` with a fresh output path.

### Review, then freeze

`inspect` runs each movie twice on fresh reference instances. Check for
duplicate movies, few distinct video observations and long unchanged endings.
An animated menu can look busy; a dialogue box can be static. These are
review hints, not automatic reasons to accept or discard a case.

Save the inspection with `--json` as above. Watch each recording using the
same reference and `--set-option` overrides. Supply a fresh, empty system
directory so optional firmware in your normal directory can't change the boot:

```sh
"$rf" run --core "$ORACLE" --system-dir "$(mktemp -d)" --replay-input "$MOVIE" "$GAME"
```

Keep routes that exercise useful behavior. Record nonempty `milestones` with a
one-based frame and label per case. Describe **what you saw**, not the goal.
Retroflux checks frame bounds and replay identity, not the meaning of labels.

Pass the approved inspection report to `freeze --review`. You can remove cases
and edit goals, milestones, fast membership and tags after inspection. Freeze
repeats the double replay and checks the original build and each retained
case's ID, movie, content, effective settings, channels and observations against
the report. Reinspect and review if these change. Freeze requires at least one
milestone per case and all required tags. It publishes a new file beside the
plan only on success. It pins the plan,
reference binary BLAKE3, effective startup options, selected content identity,
movie checksum, frame count, shutdown and a BLAKE3 digest of the ordered
channel hashes and shutdown flag at every boundary. Record source revision,
build settings and scope alongside the lock for handoff. Keep the old lock
and assets when reviewing an update; don't regenerate from the candidate.

## Run on a port

Keep platform-specific plans, presets and acceptance tasks in the port's
repository. Set `LOCK`, `ORACLE` and `PORT` to its local lock, pinned reference
and exported candidate library paths:

```sh
"$rf" suite run "$LOCK" --reference "$ORACLE" --candidate "$PORT" --fast
"$rf" suite run "$LOCK" --reference "$ORACLE" --candidate "$PORT" --json
```

Both cores receive the same inputs from power-on. The reference must match
the lock through the first difference. A case stops at the first mismatch,
but the batch continues. Follow a discrepancy with [a trace](traces.md#trace-a-gameplay-recording)
when the adapter matches the configuration. Document intentional differences
separately; don't drop channels to get a green report.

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

## Check lifecycle transitions

Use the same lock, core paths, candidate options and selection flags. No new
recording, player, save directory or manifest fields are needed.

```sh
"$rf" suite transitions "$LOCK" --reference "$ORACLE" --candidate "$PORT" --fast
"$rf" suite transitions "$LOCK" --reference "$ORACLE" --candidate "$PORT" --json
```

Each probe starts in fresh workers. If the lock records shutdown on the last
step, reset and state use only the preceding live steps and skip if too short.
Battery can still read the final RAM. The three checks run independently:

- **Reset** compares the first 60 steps (or the whole movie if shorter) on
  the case's channels, checking the reference against the lock. It then resets
  both live cores and repeats the same inputs against each other. A difference
  before reset prevents the reset comparison. Reset need not equal power-on.
- **State** captures the candidate halfway through the movie, runs up to 60
  more steps, restores and repeats them. Video, audio and AV settings must
  match at each step. No cross-core state exchange or battery rollback is
  assumed. Short movies without a midpoint and unsupported states are skipped;
  rejected capture or restore blocks the check.
- **Battery** compares candidate save RAM before and after the whole movie.
  If it changed, the worker must close successfully before those bytes are
  copied to a new candidate worker and read back before its first step. Absent
  or unchanged RAM is skipped. This checks memory transfer, not disk I/O, RTC
  behavior or whether a game can resume from its menu.

Inspect `cases[].transitions[]` for `pass`, `skip`, `fail` or `blocked` and
an explanation. Skips do not fail the case. A mismatch exits 1; blocked checks
exit 2 and take precedence. These probes don't earn gameplay tag coverage
or replace `suite run`. Candidate `timings_ns` are single elapsed samples
around session operations inside the worker, excluding socket traffic and
observation hashing. Compare repeated release runs on the same machine;
there are no timing thresholds.
