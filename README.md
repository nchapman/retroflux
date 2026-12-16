# Retroflux

Retroflux is a clean-room Rust frontend for unmodified libretro cores. The frontend
and each platform service are independent crates. RetroArch serves as an
[opt-in black-box compatibility reference](docs/compatibility.md#phase-3-retroarch-oracle),
not a runtime dependency.

Run a trusted software-rendered libretro core in a window or headlessly, or
write a core with the [Rust SDK](CORE_SDK.md) and export it as a standard dynamic
library. [Pulse](cores/pulse) demonstrates both execution paths without a ROM.
Audio is counted but not played, and game controls remain neutral.

## Build and test

Install [mise](https://mise.jdx.dev/) and a C11 compiler and linker (on macOS, the Xcode
Command Line Tools). Review `mise.toml` before trusting it. From the repository root:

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

A green bar should move across a black background. **Esc** or closing the window
exits; **F11** toggles fullscreen. Use `--fullscreen` to start fullscreen or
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
Use `--system-dir` and `--save-dir` to override the default `.retroflux/system`
and `.retroflux/saves` directories in the working directory.

## Inspect a core

Inspection reads static metadata without initializing the core or loading a ROM.
For the [pinned Gambatte build](docs/compatibility.md) on macOS ARM64:

```sh
mise run gambatte:check
mise run run -- info --core target/compatibility/gambatte/gambatte_libretro.dylib
```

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
