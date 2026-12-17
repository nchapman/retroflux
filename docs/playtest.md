# Decision playtester (Unix prototype)

`retroflux playtest` simulates each controller choice on one trusted core,
asks a player to pick an outcome and records only the chosen inputs. The
result is a normal [input movie](movies.md). Neither replay nor [diff](diff.md)
needs a model, a network connection or a save state. Use [gameplay suites](suites.md)
to batch these runs or promote existing recordings to offline acceptance tests.

## Try Pulse offline

From the repository root on macOS (use `.so` on Linux):

```sh
mise exec -- cargo build --locked -p retroflux -p retroflux-pulse-libretro
rf=target/debug/retroflux
pulse=target/debug/libretroflux_pulse_libretro.dylib
"$rf" playtest --core "$pulse" --choice idle --choice b \
  --decisions 12 --hold 3 --record-input target/route.rfm
"$rf" diff --reference "$pulse" --candidate "$pulse" --replay-input target/route.rfm
"$rf" diff --reference "$pulse" --candidate "$pulse" --replay-input target/route.rfm \
  --candidate-option pulse_stride=2
```

Expect 36 verified steps, a match, then a deliberate video difference at
frame 2 (exit 1). Use a fresh filename each time. The default `novelty` player
prefers nonterminal branches, then more unseen video observations, more
changes, less-used actions and finally earlier options. Compare `--player first`
to always take the first choice. Both stay offline.

## Ask a local decision model

Set `DECISION_URL` in your shell to the **full** trusted HTTP endpoint, e.g.
`http://localhost:8080/upstream/LANE/v1/decisions` with your lane name.
Use loopback or a private encrypted link such as Tailscale. Plain HTTP does
not authenticate the server or encrypt traffic itself.

```sh
"$rf" playtest --core "$pulse" --player model --endpoint "$DECISION_URL" \
  --goal 'Choose the preview with a red vertical bar.' \
  --choice b --choice idle --decisions 4 --hold 3 --record-input target/red.rfm
"$rf" diff --reference "$pulse" --candidate "$pulse" --replay-input target/red.rfm
```

### Game Boy examples

The [Game Boy presets](../examples/playtest/game-boy.sh) run the same model
player from power-on with a short goal, fixed choices and 128 decisions.
Set `DECISION_URL` as above, `core` to a trusted Game Boy libretro library
and `rom` to your own dump of the selected game. Use a new output path for
each run. The script uses `target/release/retroflux` unless you set
`RETROFLUX` to another binary.

```sh
mise exec -- cargo build --locked --release -p retroflux
CORE="$core" DECISION_URL="$DECISION_URL" sh examples/playtest/game-boy.sh \
  tetris "$rom" target/tetris-01.rfm
target/release/retroflux run --core "$core" --replay-input target/tetris-01.rfm "$rom"
```

| Preset | Frames per choice | Look for during replay |
| --- | ---: | --- |
| `tetris` | 24 | A piece locks, another spawns, or a line clears |
| `super-mario-land` | 18 | World 1-1 scrolls, a jump lands, or a life is lost and play restarts |
| `pac-man` | 16 | Dots disappear, the score rises, or a ghost catches the player |
| `kirbys-dream-land` | 22 | The stage scrolls, an enemy is inhaled, or Kirby flies |
| `pokemon-red` | 60 | Dialogue advances, names are chosen or the starting room appears |

Every turn starts with the same objective:

> Always choose the outcome that advances the action or story toward your
> goal. Progress means getting further in the game, not simply moving,
> changing the screen, or repeating an action that isn't working.

The game’s controls and rules follow. Super Mario Land, Pac-Man and Kirby’s
Dream Land also ask the model to consider what might block its goal:

> Watch for obstacles and enemies that could block your progress. Choose
> an outcome that gets you past them safely.

All presets warn against pressing Start during gameplay. Start remains a
choice for setup and resuming a paused game.

Judge progress from `Now`, not just how different a preview looks. If the
board is active and only the Start preview says “HIT START TO CONTINUE”,
choosing it **pauses** the game. If that message is on the current screen,
resuming play moves the action forward.

The hold varies with the pace of play, so compare runs of the same preset,
not raw scores or frame counts across games. Record the core and game
versions, model, first gameplay frame and furthest visible event. Note a
menu loop or pause as such, even if the movie verifies. The review targets
are not automatic checks or instructions to the model.

### Keep the prompt short

The model gets the trimmed `--goal` on every turn. Start with the controls
and a few game rules, not a route through a level. For a Catrap baseline
from power-on, set `core` to a compatible core and `rom` to your own dump.
Keep the same six choices available in menus and during play:

```sh
controls='Start: title only. A: confirm PLAY or undo. Arrows move. Up climbs ladders.'
game='Explore as the black cat. Walk into enemies to defeat them. Push rocks into holes.'
"$rf" playtest --core "$core" --player model --endpoint "$DECISION_URL" \
  --goal "$controls $game" --choice left --choice right --choice up \
  --choice down --choice start --choice a \
  --hold 40 --decisions 64 --record-input target/catrap.rfm "$rom"
```

This gives the model 64 decisions (up to 2,560 frames) with individual
screenshots, recent inputs and simulated previews. The controls are advice,
not restrictions: the model can still choose Start during play. A repeated
chord keeps its buttons down. To press a button again, release it first.

For Alleyway, try left, right, Start and A with shorter holds (`--hold 22`)
and a different goal: `Start: title only. A serves. Arrows move. Catch the
ball with the paddle.` These are examples, not built-in mappings.

### Continue from a verified movie

To see what happens just beyond the decision limit, run this after the
Catrap example with the same goal and choices:

```sh
"$rf" playtest --core "$core" --player model --endpoint "$DECISION_URL" \
  --prefix-input target/catrap.rfm --record-input target/catrap-extended.rfm \
  --goal "$controls $game" --choice left --choice right --choice up \
  --choice down --choice start --choice a --hold 40 --decisions 4 "$rom"
```

`--prefix-input` works with any player. It replays a complete movie of up to
10,000 frames before the first decision, checks the checksum and content,
and rejects shutdown during setup. The new movie includes the prefix, so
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

## What a verified movie means

- Supply 2–8 distinct P1 choices (`idle` releases everything; `right+a` holds
  both), 1–128 decisions and 1–60 steps per hold (default 3). The core can
  stop early. Pass content as a positional path and repeat
  `--set-option KEY=VALUE` as needed. Keep core, options and content fixed for replay.
- The live core pauses during scoring. By default (`--preview auto`), a
  separate worker checkpoints the core and visible screen once per decision,
  tries each hold and restores after each one. It then follows the selected
  inputs. Only this worker uses save states; they never leave its process.
- If the core rejects capture or restore, or a preview ends play, Retroflux
  discards the batch and switches to fresh power-on previews for the rest of
  the run. Force this slower path with `--preview replay`. It checks the whole
  prefix for each choice, so work grows quadratically with decisions. Both
  modes check a ten-minute budget between steps.
- The selected checkpoint preview and the worker following that choice must
  match live video, AV settings and shutdown on every step. A mismatch stops
  the run; retry with `--preview replay`. Restored audio can drift, so a second
  uninterrupted core checks **all** live channels, including audio. In replay
  mode the selected power-on preview itself provides that exact check.
- Before publishing without overwrite, Retroflux reads the staged movie and
  verifies the complete route from power-on in a fresh process. Checks cover
  content, input, video, audio, AV settings and shutdown, not internal machine
  state or the accuracy of unselected previews.
- **Verification proves repeatability, not goal completion.** For Pulse, `b`
  shows a red bar and `idle` a green one. Check the decision log or watch a
  replay. For real games, review an independent milestone before accepting a
  [port verification case](port-verification.md).
