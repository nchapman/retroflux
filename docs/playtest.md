# Decision playtester (Unix prototype)

By default, `retroflux-lab playtest` simulates each controller choice on one trusted core,
asks a player to pick an outcome and records only the chosen inputs. The
result is a normal [input recording](recordings.md). Neither replay nor [diff](diff.md)
needs a model, a network connection or a save state. Use [gameplay suites](suites.md)
to batch these runs or promote existing recordings to offline acceptance tests.

For new port recordings, start with [the suite generator](suites.md#record-a-new-route).
Use the approved decision player for gameplay and offline Pulse for a smoke test.
Use the commands below to experiment with one case. To keep alternatives and
rewinds as well, opt into a [private decision journal](#capture-decisions-locally).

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

Use `~` for a **one-frame tap** instead. For example, `--choice 'left~'`
can nudge a piece while `--choice left` slides it across the board. The
turn lasts the same number of frames either way. A tapped button is up on
frame one, down on frame two, and up for the rest of the turn. This also
rearms a held button. With `--hold 4`, `right+a~` produces Right, Right+A,
Right, Right. Very short taps can be missed by games that sample less often.

To preview a short adjustment and its result together, use a **tap burst**
like `--choice 'left*2>down!'`. The part before `>` is one digital button
and a positive tap count. Two taps take five frames: neutral, Left, neutral,
Left, neutral. The final chord uses the remaining frames of the same turn.
Leave at least one frame for it, or three if it contains `!` or `~`.
The model sees and selects the whole gesture as one choice.

For either suffix, use a hold of at least three frames. Mark buttons independently, including
on different ports, e.g. `'p1:a!+p2:b!'`. Axes and `idle` cannot take either suffix.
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
Check IDs with [headless controller inspection](cli.md#controls); manual selections require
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

### Play live without previews

Use `--live` with `--player model` and `--decisions` to run **one** playing
session. The model chooses from the usual gestures using the current screen
and up to three recent moves and their starting pictures. It sees no future
outcomes. If power-on has no picture, the first request says `no image`;
use `--prefix-input` to start from a reviewed screen. The core waits while
the model decides. Lab runs only the chosen gesture, without checkpoints,
probes, rewinds or speculative workers.

```sh
"$lab" playtest --live --core "$REFERENCE" --player model --env-file .env \
  --goal 'Reach the far side of the road. Wait for gaps before hopping.' \
  --choice idle --choice 'up!' --choice 'left!' --choice 'right!' \
  --hold 12 --decisions 24 --record-input target/live.rfr "$GAME"
```

Controller assignments, core options, firmware and `--rumble` work as usual.
Fixed `--planner-every` reviews and `--player-tip` are optional. Omit preview
flags, `--prefer-new-views`, `--experiment`, `--until-goal` and adaptive
planner options.

After play, a fresh process still checks the entire recording from power-on.
On the first mismatch Lab reports the frame and channels, exits nonzero and
leaves `--record-input` unpublished. To retain the **unverified** inputs for
diagnosis only, add `--divergent-input target/live-divergent.rfr`. Use two
new, distinct filenames. This second file is written only on replay observation
divergence, never on a match or model error. It is a normal input file with
no embedded failure marker; keep it separate from verified routes.

### Split a library into playtests and boot tests

For existing games, [restore the shared regressions](regressions.md) instead
of paying to play them again. Use the workflow below for a new library.

Pick exact editions in a public JSON list
like the [NES](../tools/nes-playtests.json), [SNES](../tools/snes-playtests.json),
[Game Boy](../tools/gb-playtests.json) or [Game Boy Color](../tools/gbc-playtests.json)
selection. The first row is the pilot. With 500+ cartridges, pick 100; with
200–499 pick 60; with 41–199 pick 40; otherwise play every cartridge. Pass
`--count` when the target isn't 100. Generate both private manifests in one pass:

```sh
trial=.retroflux/nes-trial
mise run lab:library -- "$NES_LIBRARY" --extension .nes \
  --selection tools/nes-playtests.json --output "$trial"
```

For SNES, use a separate output directory, `--extension .sfc`,
`--selection tools/snes-playtests.json` and `--option snes9x_overscan=auto`
with the pinned Snes9x reference. For Game Boy and Game Boy Color, split each
library separately with `.gb` or `.gbc` and its own selection. Use the pinned
Gambatte build and pass each `reference_options` entry from the matching
[shared plan](regressions.md) as a separate `--option`. Pass the same options
to the playtest campaign. Use the same procedure for these libraries:

| System | Selection | Library arguments |
| --- | --- | --- |
| `gba` | `tools/gba-playtests.json` | `--extension .gba` |
| `genesis` | `tools/genesis-playtests.json` | `--extension .md --bundles` |
| `sms` | `tools/sms-playtests.json` | `--extension .sms --count 60` |
| `gg` | `tools/gg-playtests.json` | `--extension .gg --extension .sms --count 60` |
| `sg1000` | `tools/sg1000-playtests.json` | `--extension .sg --skip-sf7000 --count 40` |
| `ng` | `tools/ng-playtests.json` | `--extension .zip --count 40 --frames 900` |
| `segapico` | No selection or play queue | `--extension .md --boot-only` |

For large disc systems, **sample before splitting**. Use a private directory
with just 40 gameplay titles and 60 other titles, not the entire library.
The [PlayStation](../tools/psx-playtests.json), [Dreamcast](../tools/dc-playtests.json)
and [Sega CD](../tools/segacd-playtests.json) selections list the gameplay CHDs;
the [shared regressions](regressions.md) specify the remaining CHDs, frame
counts, core settings and firmware pins. `lab:library` otherwise queues every
unselected file in its input directory for a boot test. For Sega CD, use
`--system genesis` for the three-button pad in `lab:campaign`, but
`--system segacd` to compare the published sample with `lab:regressions`.

For Neo Geo, use parent sets with their exact short names and keep the BIOS
outside the game folder. See the [MVS firmware and clock requirements](regressions.md).

`--bundles` also accepts `Title/Title.md` (optionally `.zst`) with an optional
`Title (Lock-on).bin` companion. Only the primary cartridge is tested.
`--skip-sf7000` reports and skips `.sf` disks, not cartridges. For Game Gear,
select native `.gg` titles for gameplay; `.sms` compatibility games get boots.

`game` matches the filename without the cartridge extension and optional
`.zst` suffix (for example, `.sfc` or `.sfc.zst`). Hidden entries are
ignored. Unexpected formats or subdirectories, symlinks, duplicate editions and
missing picks are errors. Use a new directory for a new split. `games.json`
contains the picks; `boot.json` covers every remaining title, if any.

**Boot regressions are offline.** Use a trusted known-good build for the
baseline and the build under test for later checks:

```sh
mise run lab -- boot record "$trial/boot.json" --reference "$BASELINE" -j 6
mise run lab -- boot check "$trial/boot.json" --candidate "$CANDIDATE" -j 6 --json
```

Each boot runs from power-on for 600 neutral frames (`lab:library --frames`
changes this). `record` requires two matching cold runs before saving the
input and ordered video, audio, AV and shutdown fingerprints in `boots/ID/`.
Repeat to resume; changed pins block rather than overwrite. Pass reference
settings with `lab:library --option KEY=VALUE` and candidate settings with
`boot check --candidate-option KEY=VALUE`. When a system needs firmware,
add the [suite firmware pins](suites.md#pin-firmware) to `boot.json` and pass
matching `--firmware NAME=FILE` arguments to both `boot record` and `boot check`.
Changing firmware invalidates a cached boot just like changing the cartridge.
`check` runs only the candidate. Use `--case ID` to isolate a failure. Exit 0
means all selected cases matched, 1 means a difference (first frame reported),
2 means blocked or invalid, even if other cases differed. A match against an
earlier build detects regressions, not compatibility or player control.

**Playtests are separate and paid.** With Pillow installed in the campaign's
Python environment and `OPENROUTER_API_KEY` exported, run the pilot on the
trusted, pinned gameplay reference:

```sh
mise run lab:campaign -- "$trial/games.json" --system nes \
  --core "$REFERENCE" --core-sha256 "$PIN" --option fceumm_up_down_allowed=enabled \
  --output "$trial/play" --research --openrouter --mode auto --planner-every 4
```

`--research` authorizes automatic guide generation on cache misses.
`--openrouter` replaces `--env-file` and authorizes sending screenshots and
instructions to OpenRouter. It pins `typesafe/jev-1.16` for moves and
`deepseek/deepseek-v4.1-flash-1214` for guides and optional coaching. Jev
gets one Decisions request per move, not the local two-order evaluation.
Small player views are padded to 512×512. The key stays in Python; Lab gets
a temporary loopback URL. `usage.jsonl` per case contains reported move and
planner costs, not a spending cap or a complete bill. Use a limited key.

To try a second player, add **`--gemini-recovery`** to the command above in a
fresh output directory. This authorizes paid `google/gemini-decision-2` moves
with the same screenshots, options and advice as Jev. It requires `--openrouter`
and `--planner-every`. Flash labels each review; it does not pick the model.

- `stuck` (no useful progress) or `failed` (lost attempt) switches the next
  moves to Gemini. `progressing` or `waiting` returns control to Jev. A rewind
  takes priority over the label.
- After 12 Gemini decisions in a row, Jev takes over even if still stuck.
  Repeated distress reports or rewinds don't refill the budget. A `progressing`
  or `waiting` review without a rewind arms the next recovery. This limits one
  episode, not total spending.
- `usage.jsonl` records `state` and `rewind` on planner replies and the actual
  model on each move. These are assessments, not proof of gameplay. The
  opening and final reviews are included, as are calls from failed retries.
- Separately, `--planner-rewind` with `--planner-every` and `--mode auto` or
  `replay` allows the planner to discard moves and try a different branch.
  The review interval becomes a maximum. Discarded moves still cost money and
  count against `--decisions`, so leave rewind off for fixed-length trials.

Follow the [pilot review](#run-a-private-campaign) below before batching.
The example uses previews and asks the planner every four turns to sustain
play through 96 × 30 (2,880 frames), treating guide objectives as waypoints.
OpenRouter coaching requests advice without a goal verdict so entering a level
doesn't end the recording. Check the actual length and watch for stalls.
Keep older routes unless review shows a better or longer gameplay recording. Freeze
only reviewed inputs in a [gameplay suite](suites.md) for offline regression.

### Run a private campaign

On Unix with Python 3.11+, create `.retroflux/games.json` with public titles,
unique lowercase IDs and content paths relative to the manifest:

```json
[
  {"id":"first", "game":"First Game (USA)", "content":"roms/first.zip"},
  {"id":"second", "game":"Second Game (USA)", "content":"roms/second.zip"}
]
```

Use an explicitly trusted core and its independently pinned digest. Supply the
approved decision URL in `.env` as above. **`--research` authorizes paid
requests** using `OPENROUTER_API_KEY` from the process environment. OpenRouter
receives the public title, system and guide prompt, not the game or screenshots.
The decision service receives screenshots and guide text. Keep the manifest,
cache and output private. Do not put credentials in the manifest.

```sh
mise run lab:campaign -- .retroflux/games.json --system nes \
  --core "$REFERENCE" --core-sha256 "$PIN" --env-file .env \
  --output .retroflux/trial --research
```

The first run plays only the pilot (96 decisions × 30 frames by default).
Watch `cases/first/route.rfr` on the reference and inspect `review.png`, a
sampled fresh replay with one-based frame numbers. If you see interactive
play, repeat the command with `--approve-pilot FRAME 'visible event'` and
optionally `--jobs 8`. This runs up to eight games at once, not eight moves
per game. Adjust `--jobs` (1–32, default 1) on resume without repinning. More
workers can increase concurrent charges and provider rate-limit errors.
Use the actual frame and event. If not, keep the miss
and start a fresh trial. Later runs resume automatically. Use `--retry-failed`
for failed steps only; it may incur another research charge. Never combine
attempts. Use a new output directory for changed builds, settings or inputs.
The campaign pins a digest of the entire `--env-file` so a resumed run cannot
silently switch decision services. Even unrelated edits to that file require a
new trial. Prefer a dedicated file containing only the decision URL.

- `--system` accepts `nes`, `snes`, `gb`, `gbc`, `gba`, `genesis`, `sms`, `gg`,
  `sg1000`, `ng`, `psx` or `dc`. Neo Geo MVS uses `select!` to insert a coin;
  PlayStation defaults to one digital pad unless you specify controllers.
  On the Sega two-button pad, 1 maps to `b` and 2 to `a`.
  Only Game Gear exposes Start; avoid console Pause on SMS and SG-1000. Repeat `--option`
  and `--controller` for core settings and controller assignments. Repeat
  `--firmware NAME=FILE` for trusted BIOS files. The campaign checksums private
  snapshots for resume and uses them for play and replay review. `--mode`
  defaults to `live`; `auto` and `replay` use previews instead. Set `--hold`
  to 3–60 frames; campaigns always offer fresh button presses.
- Guide research uses the selected system's standard controller map, not a
  guess about which buttons the game actually reads. Lab has eight action
  slots, including combinations. Idle, Start and the default confirm button
  take three. `startup_actions` reserves up to five more before ranked gameplay
  choices, so a menu direction or Select doesn't get cut to make room for a
  combo. On NES, for example, `["up", "down", "select!"]` leaves two slots.
  This is a set of available buttons, not a scripted sequence. Check the
  replay: the guide can still miss a required button or give bad advice.
- A manifest row can supply `"guide":"guides/first.json"` (the guide object
  defined by `guide_schema(system)` in `tools/playtest_controls.py`). Its `game`
  and `system` must match the manifest title and `--system` exactly. Older
  saved guides and overrides without `startup_actions` remain usable. Fresh
  research uses a new cache key. To generate a guide automatically, omit
  the override and use the cache. The
  runner uses `.retroflux/guides` or `--cache`. Only authorized cache misses
  call DeepSeek Flash with Parallel Fast search and Response Healing. Require
  one reported search and a complete schema-valid JSON answer. Reject invalid
  responses without extracting Markdown. Reported guide costs exclude failed
  requests. Inspect guides: valid JSON does not imply accurate advice.
- `results.json` summarizes completed cases after batching. A nonzero exit
  means the campaign is incomplete or a replay or review step failed. Check
  private `play.log` files. A replay match is **not** evidence of gameplay or
  candidate parity. Review each route for visible player control and survival;
  reject menus and demos. `divergent.rfr` and its replay sheet are diagnostic
  only. The sheet may not show what the player saw.

### Give each game a finish line

By default the model gets the trimmed `--goal` on every turn. Lead with **one result
visible in the replay**, then give tips about controls, hazards and recovery.
Explain how to recognize a good move, not which buttons to play in sequence.
For repeated buttons, explain when to release or offer a [fresh press](#fresh-button-presses).

| Game | Goal and tips to pass to the model | Evidence to look for |
| --- | --- | --- |
| NES Super Mario Bros. | [Finish World 1-1](playtest-goals/nes-super-mario-bros.txt) | Mario touches the flagpole. Clearing a pit is partial progress. |
| NES Tetris | [Clear one line](playtest-goals/nes-tetris.txt) | The line counter increases, not just the score. |
| Game Boy Frogger | [Cross the road](playtest-goals/gb-frogger-road.txt) | A live frog lands on the safe strip above all five lanes. |
| Game Boy Frogger, from the median | [Reach the last log](playtest-goals/gb-frogger-river.txt) | The frog lands on a log directly below the homes. |
| Game Boy Frogger, full crossing | [Reach a home](playtest-goals/gb-frogger-home.txt) | A previously empty home fills. |
| Pico Frogger | [Reach a home](playtest-goals/pico-frogger.txt) | A home fills at the top, not just a hop onto a log. Use the PICO-8 port's official visual adapter. |

These are reusable prompts, not automatic win detectors. Read the appropriate
one-line file from the repository root and pass `--goal "$goal"` to the
player, or copy its text into the case's `goal` in a new [suite plan](suites.md).
Keep the target fixed when comparing controls. If you shorten it for a new
experiment, report that as a different task. Review the event and frame
before adding a milestone; never relabel a near miss as a win.

Match tips to the offered controls. For example, `up!` in the road prompt
assumes a fresh press; change it to `up` for a hold-only comparison. The
[Game Boy example](#compare-frogger-with-mario) loads the prompt from disk.

### Let a planner coach the player

For standalone preview or live play, add `--planner-every 4` to a `--player model`
command such as the [Frogger example](#compare-frogger-with-mario). Choose
1–8 turns between reviews. This requires a trusted llama-swap URL of the form
`http://HOST/upstream/MODEL/v1/decisions`. The flag also authorizes sending
screens to **the same host's** `/v1/chat/completions` with that model ID.
It doesn't enable a different model or work with the direct pad experiments.

- **Planner:** before the first move, chat gets the opening view, original
  goal, controls and timing. It writes a nearby objective and tips. At each
  review it sees the previous observation and advice, the starting view and
  every played button choice and resulting screen in this window. It never
  sees unchosen previews. Lab also reviews a short final window.
- **Player:** the usual decision endpoint gets the planner's instructions
  instead of the original goal. It still selects every move, without previews in `--live` mode.
  Use `--player-tip 'Tap to steer; hold to travel. Start pauses during play.'`
  to put a short reminder before the current advice on every move. This
  optional tip goes only to the player. Keep the objective and any mechanics
  the planner needs in `--goal`. Chat calls take time but don't spend turns
  or add input frames.
- **Verdict:** the planner must cite a newly played, pictured frame for the
  original goal, or return zero. On a positive report Lab stops at the end
  of that window and verifies the whole recording, including any moves after
  the cited frame. An invalid reply aborts without publishing. A negative
  verdict still permits a verified recording. Read stderr for advice and
  verdicts; keep these logs private.

A planner report is **not** proof of a win. It can misread a sprite or miss
an event between decisions. Watch the replay before recording a milestone.
Keep the opening, choices, timing and goal fixed for a comparison without
`--planner-every`.

### Retry from an earlier screen

Add `--planner-rewind` to a planned run to make `--planner-every` a maximum.
The planner can ask to see the next move immediately or give the player
several turns. It sees the previous plan and advice, new views and sampled
older screens with game times, not the previous assessment.

The planner writes two pieces of guidance. **Now** applies only to the first
move after a review or rewind. **Plan** tells the player how to set up the
next few moves, what visible change to watch for and what to try if blocked.
The player gets this plan and its place in the review window on every turn.
For example, “Back up now” expires after one turn, while “Build speed toward
the obstacle, jump before the edge and watch for a safe landing” stays until
the next review. The player uses live previews rather than following a script.

The adaptive planner can also keep a short **Progress** note about completed
milestones and remaining targets. Both models see it across reviews, even
after the original pictures leave the window. A rewind restores the note
from the selected boundary, not the discarded attempt. The note is model
advice, not verified evidence. It isn't stored in the recording: when
resuming, the planner must reassess the opening picture.

For small details the adaptive planner can ask to **inspect** up to eight
points in the next review's newest picture. Coordinates are percentages
from the left and top. Lab reports mean RGB and the range of the brightest
channel in a patch about 5% of the picture's width and height, clipped at
the edges. For example, the planner can compare repeated icons against a
solid background. The numbers describe the displayed pixels, not object
identities. They neither select a move nor confirm the goal.

If the player chooses `idle` three times during a review window while probes
still respond and previews differ, Lab requests an early review. It asks the
planner to reconsider the wait or give a clear cue to end it. If at least
two active choices remain, the planner can choose `break wait` to keep
progress but omit `idle` for one decision. The player still chooses the move
from previews. The planner can instead keep waiting, for example to see the
outcome of a transition. If it notices a death late, it can rewind up to ten
emulated seconds across reviews. Time follows the
core's frame rate, not the model's response time or an on-screen timer.

Lab offers earlier decision boundaries where previews produced different
pictures. When probes show a loss of control with responsive alternatives,
Lab keeps the latest such fork visible even as it thins older pictures.
It can offer this fork even if the initial previews looked identical.
This lets the planner retry before a death it only recognizes at respawn.
A changed picture doesn't
prove that the player can still escape. The planner sees the number of
distinct results and exact screen repeats. When at least three views differ,
Lab looks for a small patch of pixels unique to the selected result. It
reports the patch center as a possible position, not as proof of player
identity or progress. No unchosen picture goes to the planner.

After three retries at the same point, if play is still within the failed
stretch and an earlier fork exists, Lab offers only earlier rewind targets.
The planner can always keep playing. Once it moves beyond the failed stretch,
normal rewind options return. `Planner fork` lines count retries at each
point on the current branch.

For continuous play, add `--planner-recovery` alongside `--until-goal` and
`--planner-every` to separate failure diagnosis from choosing a retry point.
The first review can request `recover` without choosing a timestamp. Only
then does Lab ask the same planner to compare up to three pairs of played
screens. Each pair shows the picture before one move and the result of that
move. The planner chooses the **before** picture and coaches from there;
the decision model still picks the input. The extra call shares the turn's
deadline. Neither review sets an output token limit in this mode.

Lab offers the two most recent eligible pairs and, if available, a third
older pair. It favors the last loss of control for that third slot, otherwise
the oldest eligible pair. Missing pictures, exhausted retries and the frozen
prefix still constrain the choices. Without a complete pair, Lab omits
`recover`. Only the first review can cite goal evidence. Without this flag,
the planner still chooses rewind durations directly in a single review.

Check the replay, not just the rewind count. In a four-minute Mario pilot
with local Qwen 4 for both roles, the planner retried once and retained 170
of 177 moves. Yet the replay showed two lives at frame 2,616, one at 3,048
and a fresh 1-1 start at 4,080. Choosing among fewer retry points doesn't
help when the first review misses the failure.

Lab replays the retained inputs from
power-on, checks them, and resets the player's history. The planner sees the
discarded sequence at the next review. When retrying the same boundary, Lab
excludes recent failed first choices for one turn, leaving at least two
options. The model still chooses every move. Retries count against a fixed
budget; the final review can judge but not rewind.

For continuous play, **replace** `--decisions N` with, for example:

```sh
--planner-every 6 --until-goal target/stop-playtest
```

This enables rewind automatically. Use a new stop path. To save without a
win, run `touch target/stop-playtest` in another terminal. Lab checks between
turns and verifies the surviving branch before publishing. Resume with
`--prefix-input` and new recording and stop paths. The prefix is protected;
planner memory doesn't persist. This isn't crash recovery: interruption or
an invalid response can lose the run. Recording capacity, core shutdown and
a ten-minute watchdog per move still apply. Replay costs grow with the route.
Monitor the log: repeated rewinds can make unbounded model calls without
filling the recording. Use `--decisions` instead if you need a hard limit.

### Check whether a move leaves the controls responsive

With `--player model`, use `--preview-after CHOICE` to compare delayed
outcomes. For example, if `a!` is among your choices, `--preview-after 'a!'`
shows each immediate preview and what pressing A for the next turn would do.
Only the first turn is played and recorded. The player decides again from
that point. The extra previews cost simulation time and may add images to
each request. A follow-up that shuts down the core has no second picture.
This option cannot be combined with `--probe-control` or direct control.

With `--until-goal`, add `--probe-control 'left!' 'right!'` if both are
listed as choices. Pick two different controls that usually have visibly
different effects during play. For each preview Lab tries **both** follow-ups
from the same point, each for another hold. Differences in the second half
of that hold's video suggest continued control. In replay mode this costs
two power-on replays per option rather than one. Neither probe adds any
recorded input or supplies a picture for the goal verdict.

With probes and `--planner-every 4` or higher, the single-review planner
asks for four moves of routine play per review. The player still sees fresh
previews on every move. The planner can shorten the plan for retries or
when a new observation will change its advice. This is a preference, not a
minimum: the full interval range and automatic early reviews remain available.
Smaller intervals and `--planner-recovery` retain their usual guidance.
Probed runs don't set an explicit output token limit on planner requests.

The player gets a response label per choice. If results differ, the
instructions name the moves that preserved control. When the selected move
loses response but another option retained it, Lab asks the planner to review
immediately. Once a responsive fork is available, Lab skips later rewind
points where no tested move preserved control. This avoids retrying a death
animation merely because a pause button still works. A rewind restores the
screen **before** the chosen move. If that move lost control or its probe
was inconclusive, the planner sees which alternatives responded at that
screen and can plan the retry around them. The planner can keep a desired transition or rewind a mistake.
This is a hint, not a death detector: a menu can respond to input and a
successful finish can disable input. The model still chooses every move.

### Cost per verified clear

Divide **API spend across all attempts** by **visually confirmed clears
that replay from power-on**. Include both models, discarded moves, rejected
answers and failed attempts. With no clears, report spend and zero successes
rather than a cost of zero.

We ran five fresh World 1-1 attempts per version with `typesafe/jev-1.16`
decisions and `deepseek/deepseek-v4.1-flash-1214` planning (reasoning off),
24-frame holds, `--planner-every 4`, `--prefer-new-views` and
`--probe-control left+b right+b`. The adapter requested a stop at $0.05 per
attempt; totals include calls that took the run over budget. All ten routes
replayed. Eight showed Mario on the flagpole with a visible bonus.

| Retry policy | Clears | Discarded moves | Total USD | USD per clear |
| --- | ---: | ---: | ---: | ---: |
| Same fork (`7d94d4b`) | 5/5 | 170 | 0.177523 | 0.035505 |
| Overlapping game times (experiment) | 3/5 | 370 | 0.211147 | 0.070382 |

The experiment remembered three discarded intervals across deeper rewinds.
When all three overlapped, it offered earlier forks instead of nearby retries
where possible. Matching times need not mean matching obstacles. One run
backed up 22 moves at once; another stopped just short of the pole at frame
2,400. The two failures cost $0.100547 together. Counting only successful
attempts would have put the experiment at $0.036866 per clear. We kept the
same-fork policy. This small comparison covers one level, not other games.

### Which inputs cost the most?

In one additional World 1-1 clear, the adapter enlarged each 256×224 view
2× on a black 512×512 canvas for Jev. The 143 decisions used 1,082 images
and 928,323 input tokens. Jev accounted for $0.01949 of the $0.03508 total;
its 10,243 output tokens carried no separate charge. DeepSeek input cost
$0.01239 and output $0.00320. Only 16 of its 564 pictures were exact
within-request duplicates. These are provider usage figures, not estimates
from PNG bytes. Neither the bills nor the model replies tell us which
pixels the model attended to.

We resubmitted the same 34 decisions (every fourth turn starting at turn 11)
with identical controls, history, advice and preview pixels. Only layout
and image references changed. The grid used the original 256×224 pictures,
not smaller renditions. Shared views occupied one slot at the larger size
if needed. Agreement means choosing the original move, **not** correctness.

| Jev layout | Input tokens | Agreement |
| --- | ---: | ---: |
| Separate enlarged views, repeated | 235,854 | 32/34 |
| Pack history only; enlarge current and alternatives | 196,057 | 29/34 |
| Enlarge current only; pack history and alternatives | 105,488 | 27/34 |
| Pack all views (`--preview-grid`) | 88,791 | 28/34 |

With the [same setup and stop threshold](#cost-per-verified-clear), the
five `--preview-grid` runs all cleared 1-1. They cost $0.106182 together,
**$0.021236 per verified clear** versus $0.035505 for separate views.
Jev spending fell from $0.099685 to $0.037163, while DeepSeek went from
$0.077838 to $0.069018. Both groups used the same planner; route and pricing
variation also affect totals. The grid group had 702 decisions and 246
planner requests versus 718 and 244. All reported clears showed the flag
bonus and matched offline from power-on. Keep the grid optional: this is
one level, one decision model and one image billing scheme.

Enlarging only the current view in the adapter also cleared 5/5, at
$0.125642 total or **$0.025128 per clear**. It took 744 decisions, 273
planner requests and 70 rewinds versus 44 rewinds for the all-grid runs.
Packing history alone cleared once for $0.025995; that was a single pilot,
not another five-run comparison. These adapter variants aren't CLI modes.

The planner sees played frames, not alternatives. On 11 paired reviews,
halving the dimensions of only the earlier frames while keeping new frames
intact gave 41,783 reported input tokens versus 41,781 at full size. Provider
counts varied even for identical requests. We saw no reason to sacrifice
that detail. A separate shorter prompt reduced output from 2,521 to 2,102
tokens on 12 reviews, but five replies in its live trial needed another
call for invalid instructions. We kept the original planner prompt.

### Planner observations

In [World 1-1](#compare-progress-at-different-timings) we asked for just
one pipe: Mario had to land with the pipe behind him. With 30-frame holds
and four turns per review, the planner cited frame 570. The replay shows
Mario on the ground between the first two pipes. Lab stopped at frame 600
after eight moves and verified all 600 frames. In a separate coin trial the
planner correctly withheld success after Mario died without collecting one.

**The longer Mario trial regressed.** We repeated the 256-turn, 30-frame
flagpole experiment above with `--planner-every 8`. Mario got between the
second and third pipes at frame 5,700, short of the reactive player's second
pit. The planner identified a likely pause and advised pressing Start once.
That advice stayed in effect for eight turns; the player pressed Start all
eight times (decisions 241–248). The run ended without the flag. The 33 chat
calls and 256 moves took 329 seconds including verification, versus 261 for
the reactive run. Both 8,040-frame recordings matched offline. A correct
short-term verdict doesn't imply better long-term play.

In [Game Boy Frogger](#compare-frogger-with-mario), the result depended on
what we asked the planner to track:

- From the curb with the home goal, the reactive player never moved forward
  in 24 turns. With six turns per review, the planner set a nearer road goal.
  The player entered traffic but crashed. No home was filled.
- From the median, the reactive player waited all 14 turns. With four turns
  per review, the coached player reached a log by frame 1,152. The planner
  mistook the subsequent death for a log ride. Neither player reached home.
- With the road goal and seven turns per review, the planner **missed** a
  successful crossing at frame 1,128. The screenshot showed the frog on
  the median, while the planner described the starting strip.

These are individual runs with the same 12-frame controls, not win rates.
The frozen recordings matched their references offline.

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

### Verify a two-level Mario run

One continuous-play trial used 24-frame choices, `--planner-every 8`,
`--probe-control left+b right+b` and `--prefer-new-views`. We resumed
from whole model recordings with `--prefix-input`, without splicing moves.
The planner once rewound during the second castle sequence, mistaking the
bonus countdown for a timeout. On retry it waited through the fireworks.

We checked these frames in the final recording from power-on:

| Frame | Visible evidence |
| ---: | --- |
| 2,232 | Mario on the 1-1 flagpole |
| 2,880 | WORLD 1-2 intro |
| 3,648 | Underground play in 1-2 |
| 6,120 | Mario on the 1-2 flagpole |
| 6,696 | Raised castle flag, still 1-2 |
| 6,792 | WORLD 1-3 intro |

The frozen suite matched the same reference offline through frame 6,792
on video, audio and AV metadata. This confirms both transitions on that
route, not how often the model will succeed on a fresh run.

### Compare Frogger with Mario

In [Mario](#compare-progress-at-different-timings), 30-frame running jumps
cleared obstacles that stopped the player at 20 frames. In Frogger, traffic
can hit the frog between decisions. We tested two versions separately.

**Pico Frogger (official PICO-8 0.2.7).** At 12 turns of 30 frames, the
first pilot started Level 1 but stayed at the curb. With a stronger prompt
to advance, the frog reached traffic. `SPLAT!` appeared at frame 128,
even though the model chose idle for frames 121–150. A second collision
was visible by frame 252. Independent official visual replays matched all
360 observations in each trial. This adapter uses held directions, not
Lab's `!` syntax. No audio or SDK comparison was made.

**Frogger (Game Boy, Gambatte `c0d68b5`).** We froze a 960-frame
model-played opening at the Level 1 curb with one player. Use the GB port's
DMG reference options and `--preview replay --preview-jobs 4`: a checkpoint
preview diverged on video at frame 931 during setup. We discarded that
attempt. To try the crossing from the reviewed opening:

```sh
IFS= read -r goal < docs/playtest-goals/gb-frogger-road.txt
"$lab" playtest --core "$REFERENCE" --player model --env-file .env \
  --prefix-input "$OPENING" --record-input "$OUTPUT" --goal "$goal" \
  --preview replay --preview-jobs 4 --decisions 14 --hold 12 \
  --set-option gambatte_gb_colorization=internal \
  --set-option 'gambatte_gb_internal_palette=GB - DMG' \
  --set-option gambatte_gbc_color_correction=disabled \
  --set-option gambatte_audio_resampler=sinc \
  --choice idle --choice 'up!' --choice 'left!' --choice 'right!' --choice 'down!' "$GAME"
```

**Two separate model runs reached the median at frame 1,128** (decision 14)
on the second life. Both used the road goal and fresh presses at 12 frames
per turn. The longer run continued onto a log by frame 1,152 and lost the
frog in the river by frame 1,200. Neither filled a home.

| Goal from the same curb | Controls | Frames per turn | Result |
| --- | --- | ---: | --- |
| Cross the road | Fresh | 8 or 10 | Reached the third lane, then died in each trial. |
| Cross the road | Fresh | 12 | Reached the median in both the 14- and 48-turn trials. |
| Cross the road | Plain | 12 | Two collisions and still in traffic after 24 turns. |
| Cross the road | Fresh | 15 | Repeated first-lane collisions. |
| Fill a home | Fresh | 12 | Stayed at the curb for 24 turns. |

For plain directions we removed `!` from both choices and tips. The two
successful runs went straight up through a gap after respawning. Neither
showed the model could sidestep. From the frozen median, a home prompt
produced 14 idle turns. The last-log prompt got the frog onto a log at
frame 1,164, but it died before reaching the last row.

The frozen Game Boy runs matched offline on the same reference (video,
audio, AV metadata and system RAM). That verifies replay, not a win rate
or candidate parity. Timing, tips and the starting traffic pattern all
matter. Count safe landings on one life: 40 points could mean four failed
first hops or a much deeper crossing.

### Verify a full Frogger crossing campaign

A later Game Boy run reached **LEVEL 2** using the same adaptive planner
and preview player as Mario. We used `--until-goal`, 12-frame fresh presses,
replay previews and `--probe-control 'left!' 'right!'`. We resumed whole
verified recordings at frames 3,588, 4,848, 6,504 and 7,176. The final
extension used `--planner-every 6`. We clarified the visible mechanics
between attempts: a normal hop can score even on a miss, a TIME bonus
confirms a home, and a temporary hazard can obscure an opening. The model
requested samples of the home row and chose the moves. Lab didn't interpret
the samples as a game state.

| Frame | Evidence from the final power-on replay |
| ---: | --- |
| 1,824 | Center home occupied |
| 4,056 | Center and center-right occupied |
| 5,424 | Rightmost home also occupied |
| 7,176 | Leftmost home bonus; one opening remains |
| 7,332 | Four markers and a fresh frog |
| 9,264 | Frog under the remaining opening |
| 9,276 | Final entry, TIME 01 and score 3,660 |
| 9,468 | Five occupied homes |
| 9,600 | Level Two introduction |
| 9,780 | LEVEL 2 on the gameplay screen |

The planner had incorrectly reported success at frame 7,176. We continued
from that recording rather than accepting the verdict. In the last extension
it discarded 93 moves across 38 rewinds, including a failed hop at frame
9,192. The winning route matched the same reference offline on video, audio,
AV metadata and system RAM through frame 9,780. We also checked the recorded
buttons against the surviving model choices in both games. Including retries,
the contributing sessions used 1,040 decisions for Frogger and 538 for Mario.
These are observed counts, not turn budgets or estimates of success rates.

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

`--prefix-input` works with any player. It replays a complete recording before
the first decision, checks the checksum and content, and rejects shutdown
during setup. The 15,360-frame prefix limit (256 decisions at the longest
hold) applies unless you use `--until-goal`.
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

Only `--player model` sends observations. Each preview turn sends one JSON
POST for the move, separate from any [planner](#let-a-planner-coach-the-player) calls.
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

Standalone `playtest --player model --preview-grid` can reduce the number
of images sent to a scorer that charges per image or pads each to 512×512.
It packs up to four distinct pictures into one 512×512 RGB PNG, centered
on black in reading order. For example, `Now: image 1 bottom right` and
`right → image 2 top left` identify the fourth and fifth distinct views.
Empty cells have no labels. If any view exceeds 256 pixels in either
dimension or fewer than two distinct pictures exist, the whole turn uses
the usual individual PNGs. The grid copies the existing preview pixels
without scaling. It doesn't change the planner's images, actions, control
probes or review schedule. Check how your endpoint resizes inputs: a model
may have more difficulty reading a quadrant than a full image, and grids
can cost more on endpoints that already accept small pictures cheaply.

The single
`decisions` entry has ID `move`, type `choice`, the goal in its instructions
and keys `A` onward in command-line order. Retroflux sends `"order_passes": 2`
so the scorer evaluates two option orders to reduce position bias. Both passes
happen in one request. The URL selects the lane; move requests have no `model` field.
An example response:

```json
{"decisions":[{"id":"move","type":"choice","choice":"A"}]}
```

No ROM bytes, paths, audio, memory dumps or save states are included. Screens
and goals can still be sensitive. The client disables environment proxies and
redirects, limits replies to 64 KiB and allows at most 60 seconds per request.
An invalid reply or request failure aborts the run; there's no fallback move.

## Capture decisions locally

Add `--capture-decisions DIR.rfdecisions` to **standalone** `playtest`. For
example, with the [Pulse setup](#try-pulse-offline), no model or game is needed:

```sh
"$lab" playtest --core "$pulse" --choice idle --choice b --choice right \
  --decisions 3 --hold 3 --record-input target/pilot.rfr \
  --capture-decisions target/pilot.rfdecisions
```

Use a **new** directory in a trusted, private location. Lab creates it with
owner-only access and never resumes or replaces an existing capture. The flag
works with offline players, model previews, live play and controller experiments.
It does not enable a player, issue extra inference requests or change the input
recording. Replay still uses only the recording and the usual trusted resources.

Treat the directory as private, unencrypted data. It can grow by multiple PNGs
per turn, including discarded turns, without a size cap or automatic cleanup.
Encoding and writing cost wall time within the usual watchdog. A write failure
fails the command; already published files remain. Check free space, especially
with `--until-goal`. Delete the entire directory when done. `*.rfdecisions/`
is Git-ignored here; don't copy it into a suite, package, log or issue.

Lab does not log endpoint URLs, transport headers, environment, command lines,
private file names, core option strings, raw errors, ROMs, firmware, audio,
memory or save states. **Screenshots, goals, tips and model text are private**
and may themselves reveal sensitive information. Use only approved sources and
never put paths or credentials into that content. Review permissions separately
before sharing, curating or training. Keep any derived data outside the journal.

### Decision journal v1

Read the numbered JSON files in lexical order. Each event has a session-local
`id`, `kind` and `parent` (last `played` ID on this branch, null at the root,
including after a prefix). Each file is published whole after its referenced
images. Ignore temporary files and unreferenced PNGs after interruption. There
is no promise of durability against storage failure or power loss.

- `session` starts with `status: incomplete` and records schema, Lab and prompt
  versions, objective, player and timing/settings. Without `end`, it **remains
  incomplete**. `machine` identifies the core and optional prefix by BLAKE3,
  content by the recording content ID, controls and the model lane when known.
  The lane is not proof of a particular provider build.
- `decision` is the pre-choice context: frame, history, current view, advice,
  ordered `options`, preview lengths, shutdown, optional follow-up and control
  `responsive` results (null if unavailable). `held` is a zero-based option
  index. `inputs` are standard base64, one 40-byte recording snapshot per
  frame in wire order. Options give planned holds; `played` gives actual inputs
  through any early shutdown. Direct experiments instead give the controller
  questions in the request. Missing pictures are null. Original views are
  lossless native-size RGBA PNGs, before resizing or packing. PNG names are
  BLAKE3 of the file bytes plus `.png`; equal pictures never merge choices.
- `request` contains the exact model-facing JSON body with generated PNG data
  URLs replaced by `{"png":"HASH.png"}`. This preserves labels, grids, option
  order, prompts, schemas and inference settings as sent, not any subsequent
  provider processing. Roles are `player`, `direct`, `planner` and `recovery`.
  `response` links by request ID and records elapsed milliseconds, allowlisted
  answers (including rejected choices or review text), model identifiers,
  probabilities, token counts and cost when returned. Transport or JSON failure
  has no answer body. No raw error page is saved.
- `selected` and `played` link back by `decision` ID. `review` records the game
  clock, review timing, original view and eligible rewind targets. Only
  `accepted_review` indicates accepted advice or a goal **claim**; `evidence`
  points to the played view when present. A `rewind` names its `destination`
  and `discarded` played IDs; a retry gets fresh IDs, even at the same frame
  with identical pictures. Discarded does not mean bad.
- `replay` records the independent power-on verdict, **not** goal verification.
  `end` records status (`complete` or `failed`), stop reason, current `route`
  in played-ID order and BLAKE3 of the published recording on success. A
  decision budget, manual stop or capacity limit can yield a verified recording
  with no goal. A `diagnostic` hash identifies a separately requested **unverified**
  divergent input, not a successful replay. No future outcome is added to an earlier context.

### Inspect without a core or service

Run locally against a trusted journal. This prints only event IDs, kinds and
parents. `requests` reconstructs the original request bodies in memory; there
are none for the offline Pulse example. To make a different grid, use the
original `view` files in option order, **not** the served grid or a set of
unique images. The optional last block uses Pillow to build a single strip.

```python
import base64, json
from pathlib import Path

root = Path('target/pilot.rfdecisions')
events = [json.loads(p.read_bytes()) for p in sorted(root.glob('[0-9]*.json'))]
for e in events:
    print(e['id'], e['kind'], e['parent'])

def image(obj):
    if set(obj) == {'png'}:
        data = (root / obj['png']).read_bytes()
        return 'data:image/png;base64,' + base64.b64encode(data).decode('ascii')
    return obj

requests = [json.loads(json.dumps(e['body']), object_hook=image)
            for e in events if e['kind'] == 'request']

# Optional, for the Pulse example:
from PIL import Image
turn = next(e for e in events if e['kind'] == 'decision')
views = [Image.open(root / o['view']) for o in turn['options'] if o['view']]
strip = Image.new('RGBA', (sum(v.width for v in views), max(v.height for v in views)))
x = 0
for v in views:
    strip.paste(v, (x, 0))
    x += v.width
```

## What a verified recording means

- For preview-based play, supply 2–8 distinct choices (`idle` releases
  everything; `right+a` holds both), 1–256 decisions or `--until-goal`, and 1–60 steps per hold
  (default 3). The core can
  stop early. Pass content as a positional path and repeat
  `--set-option KEY=VALUE` as needed. Keep core, options and content fixed for replay.
- Repeat `--firmware NAME=FILE` to supply trusted firmware to every worker,
  including previews and the final verifier. Keep these files fixed separately
  or [pin them in a suite](suites.md#pin-firmware).
- The live core pauses during scoring. Outside `--live`, by default (`--preview auto`), a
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
  prefix length or estimated frames replayed (up to eight previews plus
  three worker rebuilds per turn with planner rewind). Adaptive budgets
  allow a review every turn. `--planner-every` adds five seconds to the
  session budget per scheduled chat request (opening plus one per window,
  up to 257 calls). Slow sessions can still time out. Each model request
  is limited to 60 seconds.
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
