# Retroflux

[Download v0.2.0](https://github.com/nchapman/retroflux/releases/tag/v0.2.0) · [Emulator cores](docs/releases.md#emulator-cores) · [Installation and build instructions](docs/releases.md)

Retroflux is a Rust frontend for libretro cores and an SDK for writing emulators.
Play from a game library. For development, Retroflux Lab replays recorded
inputs against two builds to find the first frame where they disagree.

- **Play:** Open a [trusted library](docs/library.md) with `retroflux ui ROOT`.
  Use a [keyboard or gamepad](docs/cli.md#controls), adjust [in-game options](docs/ui.md#in-game-options)
  and resume supported games where you left off.
- **Build:** Write a [native Rust core](CORE_SDK.md), test it without a display,
  and export the same implementation as a libretro library.
- **Port:** Use [Retroflux Lab and the AI playtester](#start-an-emulator-port-with-retroflux-lab)
  to scaffold a new emulator and record gameplay on a reference core.
- **Profile:** [Capture native timings and stacks](docs/profiling.md#run-a-native-capture),
  compare sampled scenes offline and [benchmark two revisions](docs/bench-compare.md).
- **Debug:** Compare pixels, audio samples, timing settings and selected memory.
  For Game Boy ports, follow a mismatch down to an [instruction or bus access](docs/traces.md).

Retroflux is in development. The [Apple Silicon compatibility report](docs/compatibility.md)
separates pinned core tests from a [250-core startup survey](docs/compatibility.md#macos-arm64-buildbot-survey).
Starting a core doesn't establish gameplay accuracy. RetroArch isn't required.

[Retroflux Handheld](docs/handheld.md) is the experimental Linux frontend for
the TrimUI Brick and Anbernic RG40XX V (SDL2 and GLES 2) and the
[Miyoo Mini and Mini Plus](docs/miyoo-mini.md) (SDL 1.2 and software rendering).
The Mini build has been tested locally and under QEMU, not on hardware.

## Quick start

Try [Pulse](cores/pulse), a tiny test machine with a moving bar and a stereo
tone. No game, firmware or external emulator is needed.

Install [mise](https://mise.jdx.dev/) and a C11 compiler and linker (Xcode
Command Line Tools on macOS). Linux builds also need `pkg-config` and the
development headers for libudev and ALSA. From a checkout of this repository,
review [mise.toml](mise.toml), then install the pinned Rust toolchain and run
the headless demo:

```sh
mise trust
mise install
mise run demo
```

```text
Pulse: 60 frames, 16x8 Rgb565, 48000 stereo samples
```

Now run the **same machine through libretro**. These shell examples use macOS;
on Linux, change `.dylib` to `.so`.

```sh
mise run build
rf=target/debug/retroflux
lab=target/debug/retroflux-lab
pulse=target/debug/libretroflux_pulse_libretro.dylib
"$rf" run --headless --frames 60 --core "$pulse"
```

To **play Pulse**, create a small library. A one-byte `.pulse` file sets
its starting column. The launcher expects the core name without `lib`:

```sh
root=$(mktemp -d)
mkdir -p "$root/ROMs/pulse" "$root/Cores"
cp "$pulse" "$root/Cores/retroflux_pulse_libretro.${pulse##*.}"
printf '\007' > "$root/ROMs/pulse/Demo.pulse"
"$rf" ui "$root"
```

Set the volume low, then open **pulse** and **Demo** with **Enter**.
Hold **Z** to turn the green bar red and reverse its direction. **F1** opens
the game menu; **Quit Game** returns to the library. Use a permanent
[library root](docs/library.md#library-layout) for games whose saves you want to keep.

## Start an emulator port with Retroflux Lab

From this checkout, use `mise run lab -- new --help` for the [scaffold](docs/scaffold.md).
For an existing port, start with its `mise tasks`, `retroflux.toml` and gameplay
presets. Use `mise run lab -- playtest --help` for a [single route](docs/playtest.md)
or `mise run lab -- suite generate --help` for [gameplay suites](docs/suites.md).

**Use the approved AI playtester for new gameplay.** Lab defaults to offline
`novelty`, not AI. [Project trials](docs/projects.md#prepare-a-new-trial) require
`--player model` and an explicit `--endpoint` pointing to the approved model.
If it’s unavailable, stop and report the blocker. Don’t substitute scripted inputs.

[Review one pilot](docs/port-verification.md#first-session) before a batch:
inspect it, watch the replay and identify a gameplay event and its frame.
A repeatable title screen isn’t gameplay. Freeze reviewed inputs for offline
comparison against the pinned reference.

Already have recordings? [Review an existing route](docs/suites.md#use-existing-recordings)
without generating new inputs. [Retroflux GB](https://github.com/nchapman/retroflux-gb)
uses separate frozen suites for release checks and optional long-form replays.

## Find the first difference

`mise run build` builds two independent executables. Use `retroflux` to play
and `retroflux-lab` to compare cores. On Unix, try comparing Pulse against
itself with one change: make the second copy move two columns per frame
instead of one.

```sh
"$lab" diff --reference "$pulse" --candidate "$pulse" \
  --frames 60 --candidate-option pulse_stride=2
```

```text
First difference at frame 2 (reference vs candidate; joypad 0x0000)
  video: pixel (1, 0): #00ff00 vs #000000
```

Both draw the first bar in column zero. On frame two, only the reference draws
in column one. Exit status **1** means a difference, **0** a match and **2** an
error. Remove `--candidate-option pulse_stride=2` to see a match.

## Run a core

**Only load trusted cores.** Even inspecting a library executes native code.
Retroflux is not a sandbox. Supply your own core and content you have the right
to use. For interactive play, put games under `ROMs/` by system, install
[matching cores](docs/library.md#launch-games) under `Cores/` and place any
required firmware in `BIOS/`. Pass the parent of `ROMs/` to the frontend:

```sh
"$rf" ui "$HOME/Retroflux"
```

For diagnostics, `info` reads metadata and `run` executes a bounded,
headless session. Replace the paths below with your files:

```sh
core=/path/to/gambatte_libretro.dylib
game=/path/to/game.gb
"$rf" info --core "$core"
"$rf" run --headless --frames 120 --core "$core" "$game"
```

An [input recording](docs/recordings.md) can supply the step limit instead.
Pass it to [both builds](docs/diff.md) with `retroflux-lab diff --replay-input`
to compare a playthrough. See the [CLI guide](docs/cli.md) for headless saves,
[core options](docs/cli.md#core-options) and controller inspection.

## Development

See the [release gates](docs/releases.md) for build targets and how to
[check a compiled export](docs/export-conformance.md) before distribution.

Our [design principles](docs/design.md) favor one well-tested implementation
for each job in our own emulators. Third-party cores keep their own options.
For emulator ports, [one pinned upstream configuration](docs/diff.md#establish-port-parity)
is the sole correctness reference.

- [Architecture](docs/architecture.md) · [Core SDK](CORE_SDK.md) · [Roadmap](PLAN.md)
- [Compatibility research policy](docs/clean-room.md) · [Compatibility checks](docs/compatibility.md)

Run `mise run run -- --help` for the frontend or `mise run lab -- --help`
for the lab. See [gameplay suites](docs/suites.md) for repeatable comparisons
and benchmarks. To see which code locations or hardware events a route adds,
run [execution coverage](docs/execution-coverage.md) on compatible timeline
captures. It doesn't infer hardware coverage from input recordings alone.

Run `mise run check` for local documentation links, formatting, Clippy, the
locked build and tests. The link check (`mise run docs:check`) uses Git and
Python 3.8+ with no third-party packages. It checks tracked Markdown files
against the working tree, so stage new link targets first. No external cores,
ROMs or devices are required. When reporting a bug, include
the platform, core version, options and steps to reproduce. Keep game images,
firmware, saves and raw captures private.

## License

Retroflux's original code and documentation are licensed under the
[MIT License](LICENSE). The vendored [libretro header](crates/retroflux-libretro-sys/libretro.h)
retains its own MIT notice.

Emulator ports follow their upstream licenses and attribution requirements.
For example, [Retroflux GB](docs/gambatte.md) is a separate GPL-2.0-only port
of Gambatte. The [local trace build](docs/traces.md#reference-provenance)
also includes GPL-licensed Gambatte code.
