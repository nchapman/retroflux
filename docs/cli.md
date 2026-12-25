# Retroflux CLI guide

[Build Retroflux](../README.md#quick-start) first. Run the examples from the
repository root. They use macOS library names; on Linux use `.so` instead of
`.dylib`. Where shown, set `CORE` and `GAME` to your trusted core and game paths.

## Launch from a library

`retroflux ui ROMS` browses files without loading native code. Add
`--emulators DIR` to [play from a trusted directory](library.md#launch-games).
Games use the windowed `run` defaults with `--game-menu` enabled, in the
same process and window. **Esc** ends the game and returns to the library.
The launcher also [resumes games](library.md#launch-games) automatically.
Use **X** instead of Play to start from power-on with battery saves.
Without a ROM root, `retroflux ui` opens the [generated demo](ui.md).

## Run a core

Only use trusted libraries: loading one executes native code in the CLI process.
After `mise run build`, try the exported Pulse core on macOS:

```sh
target/debug/retroflux run --core target/debug/libretroflux_pulse_libretro.dylib
```

Expect a moving green bar and a steady 480 Hz tone on stereo output. **Esc**
or closing the window exits; **F** toggles fullscreen.
**P** pauses or resumes. **K** advances one core step and stays paused,
even when pressed during playback. Press again for each step; holding the key
doesn't repeat. A notification shows when playback is paused. The last picture
stays available on redraw; a step need not produce a new picture. Manual
steps are silent and count toward the frame budget. Pauses don't consume
recording inputs or record idle frames. Use `--fullscreen` to start fullscreen or
`--integer-scale` to scale source rows by a whole number when possible. Both
modes preserve the core's display aspect. Add `--frames N` for a bounded run.
`mise run video:check` checks GPU output and opens short-lived windows.

### Windowed shortcuts

With `--game-menu`, press **F1** or click both sticks together to pause
and open the game menu. Navigate with Up/Down or the D-pad. Enter, Space
or A selects. B or Backspace goes back one level or resumes at the top.
F1 resumes from any screen. See [in-game options](ui.md#in-game-options)
for settings, remapping and saving overrides. The game stays visible behind
the menu. On Save State or Load State, use Left/Right to change slots (0–9)
and see the saved frame, when available. Saving stays paused; a successful
menu load resumes play. Select Reset twice to confirm and resume. Quit Game, Esc
or closing the player window exits through normal save handling.

| Key | Action |
| --- | --- |
| H twice within three seconds | Soft reset without unloading the game |
| Space / hold L | Toggle / temporarily enable fast-forward (uncapped by default) |
| F9 | Toggle mute on an open audio device |
| F6 / F7 | Previous / next slot, wrapping from 0 to 9 and back |
| F2 / F4 | Save immediately / load the selected trusted state |

The selected slot starts at 0, independently of launch and exit flags. Saving
replaces that slot. Reset and successful load clear the old picture. When
paused, press K or P for a fresh frame; saving before then won't attach a
stale preview. A missing or corrupt file leaves play running;
if a core operation fails during reset, save or restore, the session ends
without new exit snapshots because the machine may be partially modified.
Earlier saves and checkpoints remain available.
Notifications appear over the picture, not in the core's video.

Fast-forward runs silently, still counting all core steps and samples. The
core can request a speed limit or take control of fast-forward. Losing focus
releases L without changing the Space toggle. Pause suspends acceleration. While
paused, Space leaves the toggle unchanged, but L still tracks presses and
releases. Hold L as you resume to fast-forward.
F9 cannot open a device disabled with `--mute`. Recording and replay disable
reset, slot commands and speed changes to preserve the recording timeline.

Save your bindings and playback settings with `--save-profile global` or
`--save-profile game`. Load one explicitly with `--load-profile`; see
[windowed profiles](profiles.md) for examples and overrides.

### Headless execution

For unpaced headless execution, use `--frames` or a bounded
[input recording](recordings.md) via `--replay-input`:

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

## Development tools

`retroflux` provides `run` (including [input recording and replay](recordings.md)),
`info` and `audio-devices`. It doesn't forward commands to `retroflux-lab`.
Build the lab alone with `mise exec -- cargo build --locked -p retroflux-lab`
or run it directly with `mise run lab -- <command>`, for example:

```sh
mise run lab -- recording --help
mise run lab -- diff --help
mise run lab -- suite generate --help
mise run lab -- suite bench --help
mise run lab -- profile --help
```

Use [the native frame profiler](profiling.md) to analyze capture JSON offline.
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

For runs with content, including headless runs, Retroflux prints the paths for
battery-backed RAM (`.srm`) and real-time clock data (`.rtc`) exposed by the
core and loads them before the first step. It saves on clean exit only if at
least one step ran. [Recording sessions](recordings.md), `--frames 0` and
`--no-save-ram` skip both loading and saving battery data.

Save files normally follow the core name and game bytes, even if you rename
the game. [M3U playlists](library.md#recover-multi-disc-progress) also use
a per-path directory so identical lists of relative names don't share saves.
[Save RAM](architecture.md#save-ram) is not a save state;
force-quitting loses changes since the last successful save. In a window,
use [`--autosave-interval 60`](autosaves.md) to checkpoint RAM and RTC
every minute during play.

Use `--save-state 0` to capture a session on clean exit, then `--load-state 0`
to resume it on the next launch. Slots 0–9 live under `--save-dir`. Both flags
work together, including headlessly. Only load trusted [state files](architecture.md#save-states).
A state can include older battery data. Use `--no-save-ram` when exploring an
old state without updating the game's battery save.

## Core options

The loaded core defines these options and their defaults. You can leave them
alone or list its keys, current selections, defaults and valid values without
opening a window or stepping the game:

```sh
target/debug/retroflux run --core "$CORE" "$GAME" --list-options
```

Use `--set-option KEY=VALUE` once per choice. For example, Gambatte accepts
`--set-option gambatte_audio_resampler=cc`. Choices apply during startup
and persist on clean exit outside [recording sessions](recordings.md).
Use `--reset-options` to start from defaults.
[Preferences](architecture.md#core-options) are scoped to the resolved
core library path within `--save-dir`, not to an individual game.

## Audio

Windowed playback uses the default audio output. Use `--volume 25` for 25% gain
or `--mute` to skip audio setup entirely. To choose another device, run
`target/debug/retroflux audio-devices` and pass the first column as
`--audio-device 'ID'`. An unavailable default output warns and continues
muted; an invalid explicit choice fails at startup.

If audio breaks up, try `--audio-latency 64`. This sets the software queue
target in milliseconds (16–128, default 32), not total latency. Large device
buffers or slow core frame rates may raise the target. Emulation runs at
the core's native speed, not the monitor refresh rate. See
[audio and timing checks](compatibility.md#phase-6-audio-and-timing)
for device tests and Pulse's mono limitation.

On exit, `Pacing` reports normal-speed steps whose work took longer than one
core frame, including the last such step. `Recent` gives median, 95th and
99th percentiles for the latest 600 normal-speed steps, including those
within budget, or fewer on short runs. Compare work time with start
lateness to distinguish a slow step from a late wakeup. Neither measures
physical display latency. `Audio startup` counts leading silent source
frames skipped at launch and after soft resets. They're still included in
the core's `Audio` total.

## Video output

Normal playback negotiates the core API and frame transfer automatically.
On macOS and Linux, `run --hw-render glcore` or `--hw-render vulkan` restricts
the hardware API without disabling software rendering. Neither flag is
required for a Vulkan-only core. On macOS, OpenGL Core goes up to 4.1 and
Vulkan requires a Vulkan loader with a driver, or MoltenVK directly
(`brew install molten-vk`). Both APIs use CPU readback for presentation.

On Linux, `--video-transfer cpu` forces windowed
readback; `--video-transfer gpu` requires shared hardware frames and fails if
unavailable. Use `--compatibility-report` to check the actual transfer counts.
See [requirements](compatibility.md#flycast-on-linux) and the
[hardware benchmark](hardware-bench.md).

On Linux Wayland, ordinary standalone playback uses the core's graphics
device for presentation when available. No extra flag is needed, including
with the game menu and multiple shaders:

```sh
retroflux run --core "$CORE" --game-menu --shader examples/shaders/scanlines.wgsl -- "$GAME"
```

The launcher keeps its existing window renderer. Software cores, other
window systems and offscreen fallback use the same controls, shader files
and menu layout. The transfer overrides above are for diagnostics.

`Native present call` measures from input sampling to the last successful
swap/present call in a step, without a publication handoff. `Video` includes
repeats; `Display` counts actual successful calls. Same-device callback times
include presentation, unlike the separate display thread below.

For runs with a separate display renderer, compare `Presentation` and `Present call` with `Pacing`:

- Distinct publications count new images or geometry changes submitted to
  the window. Bypassed publications were superseded before the last such
  submission. Redrawing the same publication doesn't add a timing sample.
- `sample to call` starts just before the worker samples input for that step.
  `publication to call` starts when it hands the image to the display thread.
  Both stop just before the host calls present. `interval` is the time
  between those calls for distinct publications.
- Each series covers up to 600 recent measurements. Unlike the normal-speed
  step report, these include manual steps, fast-forward and gaps across
  pauses. Menu draws don't count. For a steady-state comparison let playback
  run uninterrupted at normal speed.

These aren't button-to-screen measurements. They don't include waiting for
the next input sample, compositor queuing or panel scanout. A submitted
frame can still be replaced before it's visible.

Append `--shader examples/shaders/scanlines.wgsl` to a windowed `run`
command to try the [scanline effect](../examples/shaders/scanlines.wgsl).
Repeat the option to chain trusted local WGSL files in order. Each defines
`fn effect(uv: vec2f) -> vec4f`. Coordinates run from top left to bottom
right. Use `nearest(uv)` for a clamped sample or `textureLoad` on `pixels`
for individual texels. Samples are linear on sRGB surfaces. Each CLI pass
renders at the fitted viewport size, without the black bars. Notifications
and menus come afterwards. Effects don't change saved previews or core data.

## Controls

Use `--list-controllers` to inspect the core's controller IDs and control
labels without playing. For a listed port, `--controller PLAYER=ID` selects
a controller for this run (players start at 1; ID 0 disconnects). Repeat for
other players. Cores with labels but no controller choices use their defaults.

For ordinary play, Retroflux initializes advertised standard joypad ports in
order, connecting player one and disconnecting unused players. Explicit
choices win; use `--controller 2=1` to connect a second advertised pad.
Special-only ports and recording/replay keep core defaults unless replaying
[a Lab recording with pinned devices](recordings.md#wire-format). This lets Flycast
discover VMUs without a synthetic option change. Worker-thread rumble updates
are coalesced and applied on the session owner.

Hold **Z** or the bottom face button in Pulse: the green bar turns red and
moves left. Release it to resume moving right. These are the default bindings:

| Virtual control | Player 1 keyboard | Gamepad |
| --- | --- | --- |
| Directions | Arrow keys | D-pad |
| B / A | Z / X | South / east |
| Y / X | A / S | West / north |
| Select / Start | Right Shift / Enter | Select / Start |
| L / R | Q / W | Shoulders |
| L2 / R2 | Unbound | Triggers |
| L3 / R3 | Unbound | Stick clicks |

Up to four pads get the first available player slots. Player 1 can use the
keyboard and first pad together. Both sticks report analog axes; use the D-pad
for digital games. `--no-gamepads` skips controller detection. Losing window
focus releases game controls. Headless runs never read physical devices.

Rebind for one windowed run by repeating `--bind PLAYER:BUTTON=KEY` or
`--bind-pad PLAYER:BUTTON=SOURCE`. For example, add these flags to `run`:

```sh
--bind 1:b=space --bind 2:start=tab --bind-pad 1:a=south --bind-pad 1:b=east
```

Players are numbered 1–4. Names are case-insensitive. Use the table's virtual
button names, `up`, `down`, `left` or `right`. Pad sources use the same names
except face buttons use `south`, `east`, `west` or `north`. Keys are physical
US positions: letters, digits, directions, `enter`, `space`, `tab`, `backspace`,
`lshift`, `rshift`, `comma`, `period`, `slash` or `semicolon`. `none` removes a
binding. Moving a source within a player clears its previous action; the last
assignment wins. Esc is reserved. If any player's final keyboard mapping uses
P, K, F, H, L or Space, that key controls the game **instead of** triggering the hotkey.
For example, to restore the previous extended button bindings, use
`--bind 1:l2=e --bind 1:r2=r --bind 1:l3=d --bind 1:r3=f`; this disables
the fullscreen shortcut. See [desktop compatibility notes](clean-room.md#desktop-playback-controls).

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
  --integer-scale path/to/game.gb
```

A ZIP containing one matching game also works. See [content handling](architecture.md#content)
for limits and extraction rules.
