# Decision playtester (Unix prototype)

`retroflux playtest` simulates each controller choice on one trusted core,
asks a player to pick an outcome and records only the chosen inputs. The
result is a normal [input movie](movies.md). Neither replay nor [diff](diff.md)
needs a model, a network connection or a save state.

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

Only `--player model` sends observations. Each turn sends one JSON POST.
The `images` array starts with a filmstrip of the last three played inputs
(up to four screens, oldest first), then one preview per choice. The `state`
text links each pair of screens with the buttons held and the number of
steps executed. For example:

```text
Played (oldest first): image 1 --right (6 steps)--> image 2 --a (6 steps)--> image 3
Current screen: image 3. Simulated outcomes from here after up to 6 steps:
```

Screens are PNG data URLs numbered from 1. Missing screens are marked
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
  both), 1–64 decisions and 1–60 steps per hold (default 3). The core can
  stop early. Pass content as a positional path and repeat
  `--set-option KEY=VALUE` as needed. Keep core, options and content fixed for replay.
- The live core pauses during scoring. Each preview starts a fresh worker,
  checks the whole selected prefix and tries one hold. This avoids relying on
  save states but replay work grows quadratically with decision count. Start
  small. The coordinator checks a ten-minute budget between steps.
- After every selected step, Retroflux checks the live result against the
  preview. It then reads the staged movie and verifies the complete route
  from power-on before publishing without overwrite. Checks cover content,
  input, video, audio, AV settings and shutdown, not internal machine state.
- **Verification proves repeatability, not goal completion.** For Pulse, `b`
  shows a red bar and `idle` a green one. Check the decision log or watch a
  replay. For real games, review an independent milestone before accepting a
  [port verification case](port-verification.md).
