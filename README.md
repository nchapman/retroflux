# Retroflux

Retroflux is a clean-room Rust frontend for unmodified libretro cores and a
[Rust SDK](CORE_SDK.md) for writing native emulators. Our [design goal](docs/design.md)
is smooth, faithful play without a tuning guide, from desktops to low-end ARM
handhelds. For our own emulators, we aim to ship one well-tested implementation
rather than a choice of speed and accuracy modes.

**Bring your own emulator.** [Run a trusted software-rendered libretro core](#run-a-core)
in a window or headlessly. Windowed runs play audio and accept keyboard and
gamepad input. You can also export an SDK core as a standard libretro library.
[Pulse](cores/pulse) demonstrates both execution paths without a ROM.

RetroArch serves as an
[opt-in black-box compatibility reference](docs/compatibility.md#phase-3-retroarch-oracle),
not a runtime dependency.

## Build and test

Install [mise](https://mise.jdx.dev/) and a C11 compiler and linker (on macOS, the Xcode
Command Line Tools). Linux builds also need `pkg-config` and the development
headers for libudev and ALSA. Review `mise.toml` before trusting it. From the repository root:

```sh
mise trust
mise install
mise run check
mise run demo
mise run run -- --help
mise run run -- --version
```

`check` runs rustfmt, Clippy with warnings denied, a locked workspace build and
the full test suite. Use `mise run build` or `mise run test` for individual steps.
No external cores, ROMs, RetroArch installation or AV devices are required.

## Run a core

Only use trusted libraries: loading one executes native code in the CLI process.
After `mise run build`, try the exported Pulse core on macOS:

```sh
target/debug/retroflux run --core target/debug/libretroflux_pulse_libretro.dylib
```

Expect a moving green bar and a steady 480 Hz tone on stereo output. **Esc**
or closing the window exits; **F11** toggles fullscreen. Use `--fullscreen` to start fullscreen or
`--integer-scale` to scale source rows by a whole number when possible. Both
modes preserve the core's display aspect. Add `--frames N` for a bounded run.
`mise run video:check` checks GPU output and opens two short-lived windows.

For unpaced headless execution, `--frames` is required:

```sh
mise run run -- run --core target/debug/libretroflux_pulse_libretro.dylib --headless --frames 60
mise run pulse:check
```

The first command reports 60 video presentations and 48,000 stereo frames.
The second compares pixels, audio and AV settings against native Pulse.
The frame limit counts emulation steps, not window redraws.
On Unix, [`retroflux diff`](docs/diff.md) steps two trusted cores with the
same scripted input and reports the first difference in video, audio, AV
settings or selected memory blocks.
Add `--compatibility-report` to see the environment requests and responses,
AV mode, controller activity and observed memory sizes on stderr. A false
response can be a rejected value or probe, not necessarily a missing feature.
See the [Gambatte probe](docs/compatibility.md#phase-8-gambatte-cartridge-probe).
Use `--system-dir` and `--save-dir` to override the default `.retroflux/system`
and `.retroflux/saves` directories in the working directory.

Retroflux prints the paths for battery-backed RAM (`.srm`) and real-time
clock data (`.rtc`) when exposed by the core, loads them before the first
step and saves on clean exit. This includes
headless runs. Use `--no-save-ram` for a fresh run that won't touch frontend
saves. The file follows the core name and game bytes, even if you rename
the game. [Save RAM](docs/architecture.md#save-ram) is not a save state;
force-quitting loses changes since launch.

Use `--save-state 0` to capture a session on clean exit, then `--load-state 0`
to resume it on the next launch. Slots 0–9 live under `--save-dir`. Both flags
work together, including headlessly. Only load trusted [state files](docs/architecture.md#save-states).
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
and persist on clean exit. Use `--reset-options` to start from defaults.
[Preferences](docs/architecture.md#core-options) are scoped to the resolved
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
[audio and timing checks](docs/compatibility.md#phase-6-audio-and-timing)
for device tests and Pulse's mono limitation.

## Controls

Use `--list-controllers` to inspect the core's controller IDs and control
labels without playing. For a listed port, `--controller PLAYER=ID` selects
a controller for this run (players start at 1; ID 0 disconnects). Repeat for
other players. Cores with labels but no controller choices use their defaults.

Hold **Z** or the bottom face button in Pulse: the green bar turns red and
moves left. Release it to resume moving right. These are the default bindings:

| Virtual control | Player 1 keyboard | Gamepad |
| --- | --- | --- |
| Directions | Arrow keys | D-pad |
| B / A | Z / X | South / east |
| Y / X | A / S | West / north |
| Select / Start | Right Shift / Enter | Select / Start |
| L / R | Q / W | Shoulders |
| L2 / R2 | E / R | Triggers |
| L3 / R3 | D / F | Stick clicks |

Up to four pads get the first available player slots. Player 1 can use the
keyboard and first pad together. Both sticks report analog axes; use the D-pad
for digital games. `--no-gamepads` skips controller detection. Losing window
focus releases game controls. Headless runs never read physical devices.

Rebind for one run by repeating `--bind PLAYER:BUTTON=KEY` or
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
assignment wins. Esc and F11 are reserved for the window.

## Inspect a core

Inspection reads static metadata without initializing the core or loading a ROM.
For the [pinned Gambatte build](docs/compatibility.md) on macOS ARM64:

```sh
mise run gambatte:check
mise run run -- info --core target/compatibility/gambatte/gambatte_libretro.dylib
```

On macOS ARM64, `mise run compatibility` downloads and runs the
[pinned cores](docs/compatibility.md#phase-7e-nestopia-and-snes9x). It checks
Gambatte metadata and exercises Nestopia and Snes9x with generated test programs.

To run Gambatte, supply your own lawful Game Boy content:

```sh
mise run run -- run --core target/compatibility/gambatte/gambatte_libretro.dylib \
  --integer-scale path/to/game.gb
```

A ZIP containing one matching game also works. See [content handling](docs/architecture.md#content)
for limits and extraction rules.

## Development

Start with the [Pulse tests](cores/pulse/tests/headless.rs) for the authoring
API or the [headless integration test](apps/retroflux/tests/headless.rs) for
lower-level host contracts. See the [architecture](docs/architecture.md),
[clean-room policy](docs/clean-room.md), [compatibility status](docs/compatibility.md)
and [implementation plan](PLAN.md) for the boundaries and roadmap.
