# Retroflux

[Download v0.2.0](https://github.com/nchapman/retroflux/releases/tag/v0.2.0) · [Emulator cores](docs/releases.md#emulator-cores) · [Installation and build instructions](docs/releases.md)

Retroflux is a Rust frontend for libretro cores. Open a [trusted library](docs/library.md)
with `retroflux ui ROOT`, use a [keyboard or gamepad](docs/cli.md#controls),
adjust [in-game options](docs/ui.md#in-game-options) and resume supported
games where you left off.

To write emulators, build cores or compare recordings with Retroflux Lab,
use the separate [Retroflux SDK](https://github.com/nchapman/retroflux-sdk).

Retroflux is in development. The [Apple Silicon compatibility report](docs/compatibility.md)
separates pinned core tests from a [250-core startup survey](docs/compatibility.md#macos-arm64-buildbot-survey).
Starting a core doesn't establish gameplay accuracy. RetroArch isn't required.

[Retroflux Handheld](docs/handheld.md) is the experimental Linux frontend for
the TrimUI Brick and Anbernic RG40XX V (SDL2 and GLES 2) and the
[Miyoo Mini and Mini Plus](docs/miyoo-mini.md) (SDL 1.2 and software rendering).
The Mini build has been tested locally and under QEMU, not on hardware.

## Quick start

Install [mise](https://mise.jdx.dev/), Python 3 and a C11 compiler and linker (Xcode
Command Line Tools on macOS). Linux builds also need `pkg-config` and the
development headers for libudev and ALSA. From a checkout of this repository,
review [mise.toml](mise.toml), then build the player:

```sh
mise trust
mise install
mise run build
rf=target/debug/retroflux
"$rf" ui --help
```

The [pinned SDK](Cargo.toml) builds the diagnostic core and Pulse export
in the player’s target directory. No sibling checkout is needed.
To try the player without a game or firmware, use [Pulse](https://github.com/nchapman/retroflux-sdk/tree/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/cores/pulse),
a tiny test machine with a moving bar and a stereo tone. These examples use
macOS; on Linux use `.so` instead of `.dylib`:

```sh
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
Pass it to [both builds](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/diff.md) with `retroflux-lab diff --replay-input`
to compare a playthrough. See the [CLI guide](docs/cli.md) for headless saves,
[core options](docs/cli.md#core-options) and controller inspection.

## Development

See the [release gates](docs/releases.md) for build targets and qualification.
Run `mise run run -- --help` for frontend commands.

- [Architecture](docs/architecture.md) · [Design principles](docs/design.md) · [Roadmap](PLAN.md)
- [Build your own frontend](docs/frontends.md) · [Write a core](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/CORE_SDK.md)
- [Compatibility research policy](docs/clean-room.md) · [Compatibility checks](docs/compatibility.md)

Run `mise run check` for local documentation links, formatting, Clippy, the
locked build and tests. The link check (`mise run docs:check`) uses Git and
Python 3.8+ with no third-party packages. It checks tracked Markdown files
against the working tree, so stage new link targets first. No external cores,
ROMs or devices are required. When reporting a bug, include
the platform, core version, options and steps to reproduce. Keep game images,
firmware, saves and raw captures private.

## License

Retroflux's original code and documentation are licensed under the
[MIT License](LICENSE). The SDK’s [libretro header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h)
retains its own MIT notice. [Emulator cores](docs/releases.md#emulator-cores)
have their own licenses and attribution requirements.
