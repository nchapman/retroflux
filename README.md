# Retroflux

Retroflux is a clean-room Rust frontend for unmodified libretro cores. The frontend
and each platform service are independent crates. RetroArch serves as an
[opt-in black-box compatibility reference](docs/compatibility.md#phase-3-retroarch-oracle),
not a runtime dependency.

Run a trusted libretro core headlessly, or write a core with the [Rust SDK](CORE_SDK.md)
and export it as a standard dynamic library. [Pulse](cores/pulse) demonstrates
both execution paths without a ROM. Windowed video, device audio and interactive
controls are not implemented yet.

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
mise run run -- run --core target/debug/libretroflux_pulse_libretro.dylib --headless --frames 60
mise run pulse:check
```

The first command reports 60 video presentations and 48,000 stereo frames.
The second compares pixels, audio and AV settings against native Pulse.
Execution is unpaced and stops at the frame limit, shutdown or an error.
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
  --headless --frames 600 path/to/game.gb
```

A ZIP containing one matching game also works. See [content handling](docs/architecture.md#content)
for limits and extraction rules.

## Development

Start with the [Pulse tests](cores/pulse/tests/headless.rs) for the authoring
API or the [headless integration test](apps/retroflux/tests/headless.rs) for
lower-level host contracts. See the [architecture](docs/architecture.md),
[clean-room policy](docs/clean-room.md), [compatibility status](docs/compatibility.md)
and [implementation plan](PLAN.md) for the boundaries and roadmap.
