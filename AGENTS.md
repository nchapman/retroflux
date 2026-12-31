# Retroflux player

The desktop, Android and handheld hosts run one Rust frontend.
[Retroflux SDK](https://github.com/nchapman/retroflux-sdk) owns core builds,
Lab, Pulse, the shared loader and frame transport. Follow its instructions
for changes there. See the [workspace boundaries](docs/architecture.md#workspace-boundaries).

## Commands

- `mise run ui -- --help` — launch from a library. `run` is headless only.
- `mise run run -- --help` — inspect the player CLI.
- `mise run check` — gate code changes. For docs only, run `mise run docs:check`;
  stage new link targets first because the checker uses Git’s file list.

## Conventions

- [One frontend owns application behavior](docs/architecture.md#where-application-behavior-belongs).
  Hosts supply facts, trusted resources and OS operations. Don't fork selection,
  launch, input or lifecycle policy by host, even inside the frontend crate.
  Trace all interactive callers and test equivalent facts across host layouts.
- Read [RetroArch source](https://github.com/libretro/RetroArch) early, including
  when planning or delegating. Distinguish the libretro contract from RetroArch's
  choices. Cite the revision, implement idiomatic Rust without copying or
  mechanically translating code and test the result. See [provenance](docs/clean-room.md).
- [Trace a capability](docs/design.md#trace-a-capability-across-the-platform)
  through the host and SDK before extending one adapter. Identify unsupported
  paths explicitly; loader support alone isn't SDK support.
- Optimize [normal playback](docs/design.md#make-the-engineering-decisions),
  not a benchmark-only path. Pick the implementation automatically. For renderer
  changes follow the [presentation gate](docs/hardware-bench.md#presentation-gate).
  Verify menus, shaders, paused redraws and save previews before comparing speed.
  Report missing coverage; disabling features isn't a speedup.

## Boundaries

- Cores execute native code, even during inspection. Use only trusted builds
  and explicitly authorized local configuration.
- Keep private trials, recordings, captures, ROMs, firmware, saves, paths,
  endpoints and credentials out of Git. Never print `.env` contents.
