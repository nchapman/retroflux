# Retroflux CLI guide

[Build Retroflux](../README.md#quick-start) first. Run the examples from the
repository root. They use macOS library names; on Linux use `.so` instead of
`.dylib`. Where shown, set `CORE` and `GAME` to your trusted core and game paths.

## Launch from a library

Run `mise run ui -- "$HOME/Retroflux"` or `retroflux ui ROOT`. Pass the
[parent of ROMs](library.md#library-layout). All games, including Pulse, use
libretro libraries from `ROOT/Cores/` or the trusted `Cores/` beside the
executable, in that order. The launcher finds firmware in
`BIOS/`, [saves](library.md#find-and-move-saves) in `Saves/` and `States/`, and
library metadata and media in `ES-DE/`.
**Use a trusted root:** `Cores/` can contain executable libraries and
`retroflux.toml` can [override emulator choices](library.md#launch-games).
Use `--browse-only` to ignore both and disable playback. Games run in the
same process and window. **Esc** ends the game and returns to the library.
The launcher also [resumes games](library.md#launch-games) automatically.
Use **X** instead of Play to start from power-on with battery saves.
Without a root, `retroflux ui` opens the [generated demo](ui.md), or on macOS
the [folder you chose in the app](library.md#set-up-your-retroflux-folder).

### Game shaders

Use `retroflux ui --shader PATH ROOT` to apply a local Slang or GLSL preset
(`.slangp`, `.glslp`) or single shader (`.slang`, `.glsl`) to game video for this launcher session. For example:

```sh
mise run ui -- --shader examples/shaders/scanlines.slangp "$HOME/Retroflux"
```

**Trust the file and its dependencies.** Presets can reference other files and
supply GPU code. Relative command-line paths start in the current directory,
not the library. Use a playable root, not `--browse-only`. If compilation fails,
the launcher reports the error and continues without a shader. The library
and pause menu are not filtered. See [game shaders](shaders.md) for compatibility and examples.

### Windowed shortcuts

`ui ROOT` is the only interactive desktop command. The library and game
share a window; the [shared playback worker](../crates/retroflux-frontend/src/playback/worker.rs)
runs the core. Use `ui --fullscreen ROOT` to start fullscreen.

Press **F1**, **P** or both stick clicks (**L3 + R3**) to open the game menu.
Use Up/Down or the D-pad to move, Enter or A to select and Backspace or B
to go back. F1 returns to play. Select **Save State** or **Load State** and
use Left/Right to choose a slot (0–9). See [in-game options](ui.md#in-game-options)
for scaling, sound, controller mappings, shortcuts and [saving settings](profiles.md).
Choose **Quit Game** to return to the library.

During play, with the menu closed:

| Key | Action |
| --- | --- |
| F | Toggle fullscreen |
| H twice within three seconds | Soft reset |
| Space / hold L | Toggle / temporarily enable fast-forward |
| F9 | Toggle mute |
| F6 / F7 | Previous / next state slot |
| F2 / F4 | Save / load the selected slot |
| Esc | Quit the game and return to the library |

Fast-forward is silent. A core can control the speed or prevent switching.
Saving replaces the selected slot; load only trusted states.

## Run a core

Only use trusted libraries: loading one executes native code in the CLI process.
`run` doesn't open a window. To play, [launch from a library](#launch-from-a-library).

### Headless execution

`run` always requires `--headless`. To step a core, specify `--frames N`
or supply a bounded [input recording](recordings.md) with `--replay-input`.
For `--list-options` or `--list-controllers`, omit both limits. Runs are unpaced,
count video and audio without presenting them, and use neutral input unless
replaying. After `mise run build`, try the exported Pulse core on macOS:

```sh
mise run run -- run --core target/debug/libretroflux_pulse_libretro.dylib --headless --frames 60
mise run pulse:check
```

The first command reports 60 video presentations and 48,000 stereo frames.
The second compares pixels, audio and AV settings against native Pulse.
The frame limit counts emulation steps, not window redraws.

Core logs at INFO and above go to stderr. Set `RETROFLUX_CORE_DEBUG=1`
to include debug logs. Some arcade cores log every CPU timeslice, so only
enable this for short diagnostic runs.

Add `--compatibility-report` to `run` to see the environment requests and responses,
AV mode, controller activity and observed memory sizes on stderr. A false
response can be a rejected value or probe, not necessarily a missing feature.
See the [Gambatte probe](compatibility.md#phase-8-gambatte-cartridge-probe).
Use `--system-dir` and `--save-dir` to override the default `.retroflux/system`
and `.retroflux/saves` directories in the working directory.

To [load a subsystem](frontend-subsystems.md), replace positional content with
`--subsystem IDENT` and repeat `--component PATH` in slot order, using
`--component -` for each empty optional slot.

## Development tools

Use `retroflux` for library play, inspection and [headless recording and replay](recordings.md).
It doesn't forward commands to `retroflux-lab`.
Build the lab alone with `mise exec -- cargo build --locked -p retroflux-lab`
or run it directly with `mise run lab -- <command>`, for example:

```sh
mise run lab -- recording --help
mise run lab -- diff --help
mise run lab -- suite generate --help
mise run lab -- suite bench --help
mise run lab -- profile --help
```

On Unix, [compare native benchmarks](bench-compare.md) with `bench-compare`
or run [native capture](profiling.md#run-a-native-capture) with `profile capture`
from a trusted port checkout. Other `profile` commands analyze JSON offline.
Try the [ROM-free walkthrough](profiling.md#try-it-without-a-rom), or run
`mise run lab -- profile report --help` for examples. Use `report --control`
for different scenes on one build and `compare` for paired builds doing
the same work.

`retroflux-lab recording` can [verify, inspect and convert recordings](recordings.md#inspect-without-a-game-or-emulator) offline, without loading a game or core.

On Unix, [create an emulator workspace](scaffold.md) with `retroflux-lab new NAME`.
[Project commands](projects.md) discover `retroflux.toml` for `doctor`, `verify`
and named suites. Authorize trusted core paths separately with `--local FILE`.

On Unix, [`retroflux-lab diff`](diff.md) steps two trusted cores with the
same scripted or recorded input and reports the first difference in video, audio, AV
settings or selected memory blocks.
The Unix [`retroflux-lab playtest` prototype](playtest.md) tries several inputs
on one core and produces a verified recording using an offline selector or a local
decision model. For port work, [generate recordings from a plan](suites.md#record-a-new-route)
with `retroflux-lab suite generate`, inspect and freeze them, then compare offline.
For model runs, set `RETROFLUX_DECISION_URL` in a private
[`.env` file](playtest.md#ask-a-local-decision-model) and pass
`--player model --env-file .env`. No configuration is needed for offline runs.

Use [`trace`, `diff-trace` and `inspect-trace`](traces.md) in the lab to
capture, compare and search Game Boy CPU traces. For other systems, use
[capabilities and state inspection](authoring-patterns.md),
[case investigation](investigate.md), [hardware timelines](timelines.md),
[execution coverage](execution-coverage.md) and [regression minimization](minimize.md).

## Saves and states

For headless runs with content, Retroflux prints the paths for
battery-backed RAM (`.srm`) and real-time clock data (`.rtc`) exposed by the
core and loads them before the first step. It saves on clean exit only if at
least one step ran. [Recording sessions](recordings.md), `--frames 0` and
`--no-save-ram` skip both loading and saving battery data.

Battery files use the game's name and go directly in `--save-dir`: `Game.gb`
uses `Game.srm`. Its clock is `States/<core>/Game.rtc`, because every emulator has
its own clock format. There is no system folder, because a headless run has no
library. Without content, state files use the core's name. If the name
already belongs to a different game, the run stops without changing its files.
Move them away or choose another `--save-dir`.
[Save RAM](architecture.md#save-ram) is not a save state;
force-quitting loses unsaved changes. See [battery save recovery](autosaves.md).

Use `--save-state 0` to capture a session on clean exit, then `--load-state 0`
to resume it on the next launch. Slots 0–9 are in `States/<core>/` under
`--save-dir`. Both flags work together. Only load trusted [state files](architecture.md#save-states).
A state can include older battery data. Use `--no-save-ram` when exploring an
old state without updating the game's battery save.

## Core options

The loaded core defines these options and their defaults. You can leave them
alone or list its keys, current selections, defaults and valid values without
opening a window or stepping the game:

```sh
target/debug/retroflux run --headless --core "$CORE" "$GAME" --list-options
```

Use `--set-option KEY=VALUE` once per choice. For example, Gambatte accepts
`--set-option gambatte_audio_resampler=cc`. Choices apply during startup
and persist on clean exit outside [recording sessions](recordings.md).
Use `--reset-options` to start from defaults.
[Preferences](architecture.md#core-options) are scoped to the resolved
core library path within `--save-dir`, not to an individual game.

## Video output

For interactive scaling, use **Options → Frontend** in the
[game menu](ui.md#in-game-options). `ui` negotiates graphics automatically.
On Linux Wayland, eligible GL Core and Vulkan games use the core device for
presentation. The Clean menu, paused redraws and unfiltered state previews
work without a separate player. Linux desktop GLES uses CPU readback.
Forced frame transfers and custom WGSL chains are [test cases](hardware-bench.md#presentation-gate),
not CLI options.

The desktop launcher skips known software Vulkan adapters and prefers an
accelerated or unclassified adapter over software GL. Software GL can still
display the library and ordinary pixel frames. For core hardware requests,
`ui` and `run --headless` use the same policy. On Linux they probe Vulkan,
then GL Core, then GLES, and report the first available API as a hint.
Both decline known software drivers before acceptance unless you set
`RETROFLUX_ALLOW_SOFTWARE_GPU=1`. Ordinary pixel output is always allowed.

On Linux and macOS, `run --headless` accepts `--hw-render glcore` or
`--hw-render vulkan` to limit the hardware API offered to a core. Neither
option disables software rendering. Leave the default `auto` for Linux
GLES. See the [Linux graphics requirements](compatibility.md#flycast-on-linux).
On macOS, OpenGL Core goes up to 4.1. The [macOS app](macos.md#vulkan-in-the-app)
includes MoltenVK. Standalone builds need a Vulkan loader with a driver or
MoltenVK directly (`brew install molten-vk`). Windowed
macOS playback shares OpenGL frames through IOSurface and Vulkan frames
through `VK_EXT_metal_objects` with the Metal presenter. If sharing isn't
available, the frontend falls back to CPU readback.

Ordinary headless runs count hardware frames and wait for rendering without
copying pixels. Add `--compatibility-report` to exercise and measure the
full CPU readback path. Neither mode tests window presentation. See
[when frames cross to the CPU](hardware-bench.md#when-frames-cross-to-the-cpu).

## Controls

The [desktop library](ui.md) supports keyboard and controller input. Try
[Pulse](../README.md#quick-start): hold **Z** or the bottom face button to
turn the bar red and move left. Release it to resume moving right.
Use the D-pad for digital games. The keyboard and first gamepad both
control player one. These are the default in-game mappings:

| Virtual control | Player 1 keyboard | Gamepad |
| --- | --- | --- |
| Directions | Arrow keys | D-pad |
| B / A | Z / X | South / east |
| Y / X | A / S | West / north |
| Select / Start | Right Shift / Enter | Select / Start |
| L / R | Q / W | Shoulders |
| L2 / R2 | Unbound | Triggers |
| L3 / R3 | Unbound | Stick clicks |

Headless runs don't read physical devices. To inspect the core's controller
IDs and labels without stepping, use:

```sh
target/debug/retroflux run --headless --core "$CORE" "$GAME" --list-controllers
```

For a listed port, `--controller PLAYER=ID` selects a device for a headless
run (players start at 1; ID 0 disconnects). Repeat for other players. This
sets the emulated device, not a physical binding. By default, ordinary runs
connect player one and disconnect unused standard joypad ports. Recording and
replay keep core defaults unless replaying [pinned devices](recordings.md#wire-format).

## Inspect a core

Inspection reads static metadata without initializing the core or loading a ROM.
For the [pinned Gambatte build](compatibility.md) on macOS ARM64:

```sh
mise run gambatte:check
mise run run -- info --core target/compatibility/gambatte/gambatte_libretro.dylib
```

On macOS ARM64, `mise run compatibility` downloads and runs the
[pinned cores](compatibility.md#phase-7e-nestopia-and-snes9x). It checks
Gambatte metadata and exercises Nestopia, Mesen2 and Snes9x with generated test programs.

To run Gambatte, supply your own lawful Game Boy content:

```sh
mise run run -- run --core target/compatibility/gambatte/gambatte_libretro.dylib \
  --headless --frames 600 path/to/game.gb
```

A ZIP or 7z archive also works, loading its first matching game, as does a single
game compressed with `zstd`, such as `game.gb.zst`. See [content handling](architecture.md#content)
for limits and extraction rules.
