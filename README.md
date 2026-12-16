# Retroflux

Retroflux is a clean-room Rust frontend for unmodified libretro cores. The frontend
and each platform service are independent crates. RetroArch will serve as a
black-box compatibility reference, not a dependency.

**Phase 0:** the CLI prints help and version information. The workspace includes
headless host implementations and a test session. It cannot load cores or run
games yet.

## Build and test

Install [mise](https://mise.jdx.dev/) and a native linker (on macOS, the Xcode
Command Line Tools). Review `mise.toml` before trusting it. From the repository root:

```sh
mise trust
mise install
mise run check
mise run run -- --help
mise run run -- --version
```

`check` runs rustfmt, Clippy with warnings denied, a locked workspace build and
the full test suite. Use `mise run build` or `mise run test` for individual steps.
No external cores, ROMs, RetroArch installation or AV devices are required.

Start with the [headless integration test](apps/retroflux/tests/headless.rs) to
see the host in use. See the [architecture](docs/architecture.md),
[clean-room policy](docs/clean-room.md), [compatibility status](docs/compatibility.md)
and [implementation plan](PLAN.md) for the boundaries and roadmap.
