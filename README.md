# Retroflux

Retroflux is a Rust frontend for playing games with libretro emulator cores.
Browse your library with a keyboard or gamepad, change settings without leaving
a game, and resume where you left off on cores that support save states.
You don't need RetroArch.

[Download Retroflux](https://github.com/nchapman/retroflux/releases/tag/v0.2.0) · [Get emulator cores](docs/releases.md#emulator-cores) · [Build from source](#quick-start)

Writing an emulator or comparing two builds? The [Retroflux SDK and Lab](https://github.com/nchapman/retroflux-sdk)
live in a separate repository.

## Play the desktop release

Download the **v0.2.0** ZIP for Apple Silicon, Linux x86-64 or Windows x86-64.
[Verify the checksum](docs/releases.md), extract it into a new folder and keep
its files together.

Try **Pulse**, the included test core. Turn the volume down and run the command
for your platform from the extracted folder. You'll see a moving bar and hear
a stereo tone. No game or firmware is needed.

| Platform | Open Pulse in a window (v0.2.0 only) |
| --- | --- |
| macOS | `./retroflux run --core ./retroflux_pulse_libretro.dylib` |
| Linux | `./retroflux run --core ./retroflux_pulse_libretro.so` |
| Windows PowerShell | `.\retroflux.exe run --core .\retroflux_pulse_libretro.dll` |

To play your own games, download a [core for your system](docs/releases.md#emulator-cores)
and follow the [v0.2.0 launcher instructions](https://github.com/nchapman/retroflux/blob/v0.2.0/docs/cli.md#launch-from-a-library).
**Only load trusted cores.** They run native code inside Retroflux, not in a
sandbox. Use games and firmware you have the right to use.

## Quick start

The rest of this README covers **current source (`main`)**. The launcher has
changed since v0.2.0: `ui` now takes the folder **containing** `ROMs/`, and
`run` is for headless tests only.

On macOS or Linux, install Git, [mise](https://mise.jdx.dev/), Python 3.12+ and a
C/C++ toolchain (Xcode Command Line Tools on macOS). Linux also needs
`pkg-config` and the development headers for libudev and ALSA. Review
[mise.toml](mise.toml) before trusting it. mise installs Rust, and the build
fetches the [pinned SDK](Cargo.toml) automatically. No second checkout is needed.

```sh
git clone https://github.com/nchapman/retroflux.git && cd retroflux
mise trust && mise install
```

If you're reusing a checkout from before the SDK split, use a fresh build
directory to avoid stale artifacts: `export CARGO_TARGET_DIR="$PWD/target/player"`.

Create a temporary library with one [Pulse](https://github.com/nchapman/retroflux-sdk/tree/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/cores/pulse)
cartridge. `mise run ui` builds the player and puts the Pulse core beside it.

```sh
demo=$(mktemp -d) &&
  mkdir -p "$demo/ROMs/pulse" &&
  printf '\007' > "$demo/ROMs/pulse/Demo.pulse" &&
  mise run ui -- "$demo"
```

Select **Demo** in the **pulse** tab and press **Enter**. Hold **Z** to turn the
bar red and reverse its direction. **F1** opens the game menu. **Esc** returns
to the library.

## Run a core

For a permanent library, group your games by system under `ROMs/` and install
[matching cores](docs/releases.md#emulator-cores) in `Cores/`. For example,
here’s a Game Boy library on Linux:

```text
Retroflux/
├── Cores/
│   └── retroflux_gb_libretro.so
└── ROMs/
    └── gb/
        └── My Game.gb
```

Use `.dylib` on macOS or `.dll` on Windows. Systems that require firmware
look for it in `BIOS/` alongside `ROMs/`. From the checkout, open the parent
folder, not the `gb/` or `ROMs/` folder:

```sh
mise run ui -- "$HOME/Retroflux"
```

Use a library you control: the launcher trusts its cores and emulator settings.
Add `--browse-only` to ignore both and disable playback. Retroflux can also
read an [existing ES-DE library](docs/library.md#library-layout).

- [Choose a core for each system](docs/library.md#launch-games) · [Find and move saves](docs/library.md#find-and-move-saves)
- [Keyboard and gamepad controls](docs/cli.md#controls) · [In-game options](docs/ui.md#in-game-options) · [Shaders](docs/shaders.md)
- [macOS app](docs/macos.md) · [Android development build](docs/android.md) · [Experimental Linux handhelds](docs/handheld.md) · [Miyoo Mini](docs/miyoo-mini.md)

## Test without a display

From the checkout, build Pulse and run 60 frames. On Linux, change
`.dylib` to `.so`.

```sh
bin="${CARGO_TARGET_DIR:-target}/debug"
mise run build &&
  "$bin/retroflux" run --headless --frames 60 --core "$bin/libretroflux_pulse_libretro.dylib"
```

Expect 60 video presentations and 48,000 stereo frames. See the [CLI guide](docs/cli.md)
for core inspection, saves and [input replay](docs/recordings.md). The
[compatibility report](docs/compatibility.md) distinguishes startup checks
from gameplay tests. Loading a core doesn't establish accuracy.

## Contributing

Run `mise run check` for the locked build, tests, lints and documentation checks,
or `mise run docs:check` for Markdown only. See the [architecture](docs/architecture.md),
[frontend guide](docs/frontends.md) and [roadmap](PLAN.md).

When [reporting a bug](https://github.com/nchapman/retroflux/issues), include
your platform, player and core versions, settings and steps to reproduce.
Keep games, firmware, saves and private captures out of reports.

## License

Original Retroflux code and documentation are [MIT licensed](LICENSE).
The SDK's [libretro header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h)
retains its own MIT notice. [Emulator cores](docs/releases.md#emulator-cores) have their own licenses and
attribution requirements.
