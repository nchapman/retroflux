# Retroflux

Retroflux is a clean-room Rust frontend for unmodified libretro cores. The frontend
and each platform service are independent crates. RetroArch will serve as a
black-box compatibility reference, not a dependency.

**Current status:** run [Pulse](cores/pulse), an original test machine, through
the [native Rust core SDK](CORE_SDK.md) and headless runtime, or inspect a
trusted libretro core with `retroflux info --core PATH`. Playing content through
libretro and exporting Rust cores as dynamic libraries are planned.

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

## Inspect a core

Only use trusted libraries: loading one executes native code in the CLI process.
Inspection reads static metadata without initializing the core or loading a ROM.
For the [pinned Gambatte build](docs/compatibility.md) on macOS ARM64:

```sh
mise run gambatte:check
mise run run -- info --core target/compatibility/gambatte/gambatte_libretro.dylib
```

## Development

Start with the [Pulse tests](cores/pulse/tests/headless.rs) for the authoring
API or the [headless integration test](apps/retroflux/tests/headless.rs) for
lower-level host contracts. See the [architecture](docs/architecture.md),
[clean-room policy](docs/clean-room.md), [compatibility status](docs/compatibility.md)
and [implementation plan](PLAN.md) for the boundaries and roadmap.
