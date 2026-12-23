# Decision playtester (Unix prototype)

`retroflux-lab playtest` simulates each controller choice on one trusted core,
asks a player to pick an outcome and records only the chosen inputs. The
result is a normal [input recording](recordings.md). Neither replay nor [diff](diff.md)
needs a model, a network connection or a save state. Use [gameplay suites](suites.md)
to batch these runs or promote existing recordings to offline acceptance tests.

For new port recordings, start with [the suite generator](suites.md#record-a-new-route).
Use the approved decision player for gameplay and offline Pulse for a smoke test.
Use the commands below to experiment with one case.

`--single-pad` selects a digital P1 joypad and disconnects P2 for every
preview, live and verification worker. Controller choices registered by the
core take precedence: P1 must offer device 1 and P2 must be present. Only
when there are no choices can Lab use input descriptors instead. Both P1 and
P2 must label at least one standard joypad button (device 1, index 0, ID 0–15).
This fallback doesn't enable manual `--controller` overrides. Check the core's
logs to confirm the layout: libretro doesn't acknowledge device changes.

Use `.rfr` and repeat the flag when extending such a prefix. The
frontend and Lab `diff` apply the recorded devices automatically on replay.

## Try Pulse offline

From the repository root on macOS (use `.so` on Linux):

```sh
mise exec -- cargo build --locked -p retroflux-lab -p retroflux-pulse-libretro
lab=target/debug/retroflux-lab
pulse=target/debug/libretroflux_pulse_libretro.dylib
"$lab" playtest --core "$pulse" --choice idle --choice b \
  --decisions 12 --hold 3 --record-input target/route.rfr
"$lab" diff --reference "$pulse" --candidate "$pulse" --replay-input target/route.rfr
"$lab" diff --reference "$pulse" --candidate "$pulse" --replay-input target/route.rfr \
  --candidate-option pulse_stride=2
```

Expect 36 verified steps, a match, then a deliberate video difference at
frame 2 (exit 1). Use a fresh filename each time. The default `novelty` player
prefers nonterminal branches, then more unseen video observations, more
changes, less-used actions and finally earlier options. Compare `--player first`
to always take the first choice. Both stay offline.

## Fresh button presses

By default, repeating `right+a` keeps A down. In a game that checks for
new presses, that may mean one jump and then a long run into an enemy.
Offer both a hold and a fresh press so the model can preview the difference:

```sh
--choice right --choice right+b --choice right+a+b --choice 'right+a!+b'
```

A `!` after a digital button means press it anew. If it was already down
(including at the end of a prefix), release it for the first frame. Hold it
through the penultimate frame and release it on the last. With `--hold 4`,
repeating `right+a!+b` after `right+a+b` produces four frames of Right+B
with A **off, on, on, off**. Repeating the fresh press again gives **on, on,
on, off**. No extra frames or model decisions are added.

Use a hold of at least three frames. Mark buttons independently, including
on different ports, e.g. `'p1:a!+p2:b!'`. Axes and `idle` cannot take `!`.
The same syntax works in suite choices. Lab previews the actual inputs and
verifies the selected frames from power-on, not just the button names.

### Compare progress at different timings

In an NES Super Mario Bros. pilot, we replayed the same 360-frame
model-played opening into World 1-1 on FCEUmm `fb919fb`. Over the next
20 decisions at 30 frames each, the hold-only player ran into the first
enemy. With fresh presses and a prompt explaining them, Mario passed the
enemy by frame 510 with one coin and 200 points. He still lost a life
between the second and third pipes.

For a longer comparison, we kept the opening, goal, choices and 256-turn
budget fixed. Use a reviewed opening, an approved model and a new output
file per run. Set `HOLD` to `20` or `30`:

```sh
"$lab" playtest --core "$REFERENCE" --set-option fceumm_up_down_allowed=enabled \
  --prefix-input "$OPENING" --record-input "$OUTPUT" \
  --player model --env-file .env --prefer-new-views --decisions 256 --hold "$HOLD" \
  --choice idle --choice 'start!' --choice right --choice 'right+a!' \
  --choice right+b --choice right+a+b --choice 'right+a!+b' \
  --goal 'Play Super Mario Bros. World 1-1. Reach the flag on the right without losing lives. Right+B runs. Right+A!+B is a running jump. Jump over enemies, pipes and gaps. Keep up momentum; look ahead for safe landings. Keep holding A during a long jump for height. Only press Start on the title screen, never in the level.' \
  "$GAME"
```

- **20 frames:** the model picked `right+a!+b` on 253 turns. Mario was
  still blocked at the third pipe at frame 5,460.
- **30 frames:** Mario passed the fourth pipe and cleared the first pit by
  frame 1,500. In a later game, after a checkpoint restart, he crossed the
  second pit by frame 5,820 and had two coins and 600 points at frame 5,850
  (decision 183). He didn't finish the level.

Both frozen inputs matched the reference offline. These are individual
runs, not win rates. Changing the hold changes both jump duration and
available game time. Count landmarks and lives, not just frames or unique
screens: the stalled run produced more distinct video observations.

## Two controllers

Each choice specifies all controls. Join simultaneous terms with `+`. Prefix
**each** term with `p1:` through `p4:` (default P1). Use button names or
`lx`, `ly`, `rx`, `ry` for left/right stick X/Y with signed decimal values
from -32768 to 32767. Negative X is left; negative Y is up. Omitted controls
are neutral. Duplicate buttons, repeated axis assignments and choices that
produce identical snapshots are errors.

For example, with an approved model, trusted cores, content and any required
firmware configured, try one pilot. Here the reference advertises device
517 on both ports ([Beetle PSX input.h at 0e58788](https://github.com/libretro/beetle-psx-libretro/blob/0e58788ab10521f18a96c5b0a956589044a7c6c1/input.h)).
The candidate uses startup options instead:

```sh
"$lab" playtest --core "$REFERENCE" --player model --env-file .env \
  --goal 'Move both players in opposite directions and try their actions' \
  --reference-controller 1=517 --reference-controller 2=517 \
  --choice p1:lx=-24000+p1:a+p2:rx=18000+p2:b \
  --choice p1:ly=20000+p1:b+p2:ry=-16000+p2:a \
  --hold 12 --decisions 4 --record-input target/pair.rfr "$GAME"
"$lab" recording inspect target/pair.rfr
"$lab" diff --reference "$REFERENCE" --candidate "$CANDIDATE" \
  --candidate-option retroflux_psx_pad1=dualshock \
  --candidate-option retroflux_psx_pad2=dualshock \
  --replay-input target/pair.rfr "$GAME"
```

Playtest verifies the published inputs against the reference from power-on.
Watch the replay and check the actual gameplay event and frame before scaling up.
Use `--candidate-controller PLAYER=ID` for candidates with advertised devices.
Either side accepts repeated assignments on distinct players, including ID 0
to disconnect an advertised port. Unspecified ports retain that core's defaults.
Check IDs with the frontend's `--list-controllers`; manual selections require
an exact advertised ID. Don't combine with `--single-pad`. Repeat both sides'
assignments when extending a prefix. Add `--rumble` to verify motor levels and
`--compare video,audio,av,rumble` to [compare them offline](diff.md).

## Ask a local decision model

For `playtest` and `suite generate`, copy [`.env.example`](../.env.example)
to `.env` **if you don't already have one**. Set `RETROFLUX_DECISION_URL` to
the full approved HTTP decision URL, including the lane and `/v1/decisions`.
Use a literal URL. Lab rejects files containing `$` to prevent variable
expansion from silently changing the destination. If your general `.env`
uses substitutions, use a dedicated `.env.lab` with `--env-file .env.lab`.
Keep credentials out of the URL. Lab supports HTTP only; use loopback or a
private encrypted link. HTTP alone doesn't authenticate or encrypt traffic.

Pass **both** `--player model` and `--env-file .env`. This sends the goal,
recent actions and screen previews to the selected service. Get approval
first. Only use a trusted file. Lab reads the exact path relative to the
working directory, never searches for files and doesn't export file entries
to workers. No file or variable activates a model on its own.

- Use `--endpoint URL` **instead of** `--env-file PATH` for a one-off override.
- With neither flag, model runs read exported shell variables. In either
  source, `RETROFLUX_DECISION_URL` wins over the older `DECISION_URL`.
  An explicitly selected file must supply the URL; there is no fallback to
  a shell setting. Keep just one definition of each key.
- The local `.env` is ignored by this repository. Don't commit or print it.
  No endpoint is needed for offline players, inspection or frozen replay.

```sh
"$lab" playtest --core "$pulse" --player model --env-file .env \
  --goal 'Choose the preview with a red vertical bar.' \
  --choice b --choice idle --decisions 4 --hold 3 --record-input target/red.rfr
"$lab" diff --reference "$pulse" --candidate "$pulse" --replay-input target/red.rfr
```

### Keep the prompt short

The model gets the trimmed `--goal` on every turn. Start with the controls
and a few game rules, not a route through a level. To press a button again,
release it first or offer a [fresh press](#fresh-button-presses). Keep system-specific
presets and review targets with the emulator's [suite plans](suites.md).

### Run a longer session

Keep the hold fixed and increase `decisions` to get more model turns, not
longer button presses. For example, 256 decisions at 30 frames per turn
produce 7,680 frames unless the core stops early. That's twice the previous
limit at the same cadence.

For an NES pilot, we used one `tetris` case with `suite generate --player
model --env-file .env`, FCEUmm `fb919fb`, `fceumm_up_down_allowed=enabled`,
checkpoint previews, no prefix and these generation fields:

```json
{
  "decisions": 256,
  "hold": 30,
  "choices": ["idle", "start", "a", "b", "down", "right", "left", "right+a"],
  "goal": "Play NES Tetris. Tap Start and release between menus to start A-type at level 0. During play, never pause. Keep the stack low by filling gaps, rotating with A or B and moving left or right, then Down to drop. Aim to clear lines and stay alive. Start a new game if you lose."
}
```

The model made 256 decisions in about 306 seconds. The first board appeared
by frame 480. At frames 2,490–2,520, `right+a` turned a horizontal bar
vertical and moved it to the right wall. The board topped out by frame
6,540. The model used Start to enter a second game by frame 6,660 and
rotated another bar at the right wall by frame 6,720. It cleared no lines.
This measured session length across two games, not survival on one board.

[Inspect, freeze and replay](suites.md) the reviewed inputs offline. The
pilot matched the same reference on video, audio and AV metadata through
frame 7,680. That verifies reproducibility, not candidate parity. A fresh
model run can take a different route.

### Experiment with direct NES controls

Standalone `playtest --player model` can replace **all** `--choice` flags
with `--experiment direct`, `--experiment rewind` or `--experiment memory`.
Use a trusted NES reference with its default digital P1 layout and set
`--hold` to 3–60. To compare modes from the same gameplay screen, pass the
same reviewed model-played `--prefix-input` to each. The player sees the last
screen and held P1 buttons but cannot undo into the prefix. These experiments
don't accept controller overrides, rumble or preview options. They do not change suite
generation or existing recordings.

Each turn costs one request. The service must support multiple `choice`
decisions in one response. It sees the goal, current screen and up to four
recent moves and their starting screens, **not** simulated futures. It picks
one of nine D-pad states (neutral, four directions or four diagonals) plus
independent Release, Tap or Hold for A, B, Start and Select. A tap lasts up
to four steps, releasing first if already held and always ending released.
All controls act together for the same turn length.

- `direct`: execute the chosen controls.
- `rewind`: the model can instead undo up to four recent moves. Undo spends
  the turn and ignores that turn's controls. Lab restarts from power-on and
  checks every retained step. The last turn always plays forward.
- `memory`: also show the most recently abandoned actions and their final
  screen until their branch point leaves the recent history.

Only the surviving route is written and verified from power-on. Compare
runs with equal goals and decision budgets; report retained frames, undo
counts, elapsed time and observed gameplay separately. A shorter recording
can reflect retries rather than a failed run. As with normal previews, keep
screens, logs and input files private and review one pilot before batching.

### Continue from a verified recording

To extend the Pulse recording above by four decisions:

```sh
"$lab" playtest --core "$pulse" --player model --env-file .env \
  --prefix-input target/red.rfr --record-input target/red-extended.rfr \
  --goal 'Choose the preview with a red vertical bar.' \
  --choice b --choice idle --hold 3 --decisions 4
```

`--prefix-input` works with any player. It replays a complete recording of up to
15,360 frames (256 decisions at the longest hold) before the first decision,
checks the checksum and content, and rejects shutdown during setup.
The new recording includes the prefix, so
replay still starts at power-on. The decision budget counts only new moves.
The filmstrip starts at the last prefix screen; a matching final input still
counts as held. The offline novelty player counts prefix video observations
as seen. With checkpoints, each worker runs the prefix once, not once per choice.

`--prefer-new-views` is an optional model hint, not a filter. When a turn
offers both familiar and different previews, it labels them `same view`
(current), `recent view` (earlier in the filmstrip) or `new view` and asks
the model to prefer new views. It skips the hint if the current screen or
any preview is missing, or a choice ends play. Same-sized previews match
when fewer than 1% of their RGB pixels differ, so a ticking clock alone
needn't look like progress. This can miss small but important movements,
so try without it too. It never changes verification or drops a choice.

### What the model sees

Only `--player model` sends observations. Each turn sends one JSON POST.
The `state` links the last three played inputs (oldest first) to their
screens, with the number of steps in parentheses. For example:

```text
Played: image 1 --right (6)--> image 2 --a (6)--> image 3
Now: image 3. Choices preview 6 frames.
```

The `images` array numbers PNG data URLs from 1 in order of first use:
history, current screen, then previews. Identical pictures share a number,
not a choice. For example, `hold a → image 3` and `right → image 3` offer
different inputs even though neither visibly changes the screen. A choice
that ends play also reports how many steps ran. Missing screens are marked
`no image` and take no slot. A skipped video callback leaves the previous
picture visible. Only selected, verified outcomes enter the filmstrip.
It needs no game-specific memory map. At 60 steps per second, `--hold 6`
spaces the pictures 100 ms apart **in the game**. Wall-clock time between
decisions depends on preview work and model latency.

The single
`decisions` entry has ID `move`, type `choice`, the goal in its instructions
and keys `A` onward in command-line order. Retroflux sends `"order_passes": 2`
so the scorer evaluates two option orders to reduce position bias. Both passes
happen in one request. The URL selects the lane; no `model` field is sent.
An example response:

```json
{"decisions":[{"id":"move","type":"choice","choice":"A"}]}
```

No ROM bytes, paths, audio, memory dumps or save states are included. Screens
and goals can still be sensitive. The client disables environment proxies and
redirects, limits replies to 64 KiB and allows at most 60 seconds per request.
An invalid reply or request failure aborts the run; there's no fallback move.

## What a verified recording means

- For preview-based play, supply 2–8 distinct choices (`idle` releases
  everything; `right+a` holds both), 1–256 decisions and 1–60 steps per hold
  (default 3). The core can
  stop early. Pass content as a positional path and repeat
  `--set-option KEY=VALUE` as needed. Keep core, options and content fixed for replay.
- Repeat `--firmware NAME=FILE` to supply trusted firmware to every worker,
  including previews and the final verifier. Keep these files fixed separately
  or [pin them in a suite](suites.md#pin-firmware).
- The live core pauses during scoring. By default (`--preview auto`), a
  separate worker checkpoints the core and visible screen once per decision,
  tries each hold and restores after each one. It then follows the selected
  inputs. Only this worker uses save states; they never leave its process.
- If the core rejects capture or restore, or a preview ends play, Retroflux
  discards the batch and switches to fresh power-on previews for the rest of
  the run. Force this slower path with `--preview replay`. It checks the whole
  prefix for each choice, so work grows quadratically with decisions. Both
  modes check a wall-clock budget between steps, including during final verification.
  The budget is ten minutes for up to 128 decisions and a prefix of up to
  10,000 frames. A 256-turn run from power-on gets twenty minutes. Lab
  scales by the largest increase over the previous limits in decisions,
  prefix length or estimated frames replayed (up to eight previews or one
  undo per turn). With a long prefix the budget can reach 33 minutes and
  15 seconds. Slow cores can still time out. Each model request is limited
  to 60 seconds.
- `--preview-jobs N` (1–8, default 1) lets a single playtest simulate up to
  N power-on alternatives concurrently in isolated workers. Use it with
  `--preview replay` for expensive resets. Each alternative still replays
  and checks the entire prefix. More workers cost memory and CPU; they do
  not change choice order, checkpoint previews or the number of model calls.
- The selected checkpoint preview and the worker following that choice must
  match live video, AV settings and shutdown on every step. A mismatch stops
  the run; retry with `--preview replay`. Restored audio can drift, so a second
  uninterrupted core checks **all** live channels, including audio. In replay
  mode the selected power-on preview itself provides that exact check.
- Before publishing without overwrite, Retroflux reads the staged recording and
  verifies the complete route from power-on in a fresh process. Checks cover
  content, input, video, audio, AV settings and shutdown, not internal machine
  state or the accuracy of unselected previews.
- **Verification proves repeatability, not goal completion.** For Pulse, `b`
  shows a red bar and `idle` a green one. Check the decision log or watch a
  replay. For real games, review an independent milestone before accepting a
  [port verification case](port-verification.md).
