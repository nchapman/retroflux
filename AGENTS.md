# Retroflux

Rust emulator SDK, frontend and Lab. **Read upstream source.** We want an
architecture that fits Retroflux, not a clean-room development process.
Apply this approach to plans, scaffolds, handoffs and delegated tasks.

## Platform capabilities

- Before extending one adapter, [trace the whole capability](docs/design.md#trace-a-capability-across-the-platform):
  show the core-author and embedder APIs, native and libretro paths, and Lab
  verification. Identify unsupported paths explicitly. A loader-only feature
  is not SDK support.

## Frontend

- [One frontend owns application behavior](docs/architecture.md#where-application-behavior-belongs).
  Hosts supply facts, trusted resources and OS operations. Don't fork selection,
  launch, input or lifecycle policy by host, even inside the frontend crate.
  Trace all interactive callers and test equivalent facts across host layouts.

- Consult [RetroArch source](https://github.com/libretro/RetroArch) early
  when designing features, debugging compatibility or evaluating architecture.
  Trace the relevant code paths rather than guessing from black-box probes.
- Distinguish the libretro contract from RetroArch's choices. Learn from its
  design and tradeoffs, then implement in idiomatic Rust using Retroflux's
  ownership and crate boundaries. Don't copy or mechanically translate code.
- Cite the revision for decisions that depend on upstream behavior. Test the
  result. See [frontend research and provenance](docs/clean-room.md).
- Optimize the [normal player experience](docs/design.md#make-the-engineering-decisions),
  not a benchmark-only path. Pick the implementation automatically. Menus,
  shaders, paused redraws and save previews are requirements, not tradeoffs.
- For renderer changes, follow the [presentation gate](docs/hardware-bench.md#presentation-gate).
  Verify behavior before comparing speed. Report missing coverage explicitly;
  a faster run with features disabled is not a replacement.

## Emulator ports

- Read the pinned emulator source and port behavior into idiomatic Rust.
  Record revision, license and attribution; respect file-specific terms and
  notices. Do not copy reference code or impose a black-box-only rule.
- Start with [port verification](docs/port-verification.md#first-session),
  the port's instructions, `mise tasks`, `retroflux.toml` and gameplay presets.
  Build a working power-on path early. Verify with targeted probes and frozen
  replay; don't wait for the full recording campaign.

## Commands

From this checkout, use the release-mode mise tasks:

- `mise run lab -- new --help` — [scaffold a port](docs/scaffold.md).
- `mise run lab -- playtest --help` — [play one route](docs/playtest.md).
- `mise run lab -- suite generate --help` — [record a suite](docs/suites.md).
- `mise run ui -- --help` — play from the library. All interactive hosts use
  the [frontend worker](docs/architecture.md#windowed-playback); `run` is headless only.

Run `mise run check` for code changes. For docs only, stage new Markdown
files before `mise run docs:check`; the checker uses Git’s file list.

## CPU changes

- For CPU toolkit, decoder, arithmetic, dispatch or execution-loop changes, run
  `mise run cpu:check` and follow the [performance gate](docs/cpu-performance.md).
  Compare with `mise run cpu:bench -- --base <known-good>` before repinning.
  For guest edits, also compare the guest itself with `bench:compare`.
- Check compiler and release-profile changes on the same workloads. Investigate
  confirmed slowdowns per CPU and document any accepted tradeoff. Never waive
  a digest or replay mismatch. After repinning, run `cpu:verify` on a trusted
  machine with explicit authorization for the local projects.

## Recompiler changes

- Run `mise run recompiler:check` and `mise run recompiler:bench -- --base <known-good>`,
  then [compare a guest](docs/recompiler.md#checking-a-change). Explain any case
  that got slower. Never waive another state.

## Recording gameplay

- Use the port’s existing tooling and approved AI playtester for new gameplay.
  [Project trials](docs/projects.md#prepare-a-new-trial) require `--player model`
  and an explicit `--endpoint`. [Standalone playtest](docs/playtest.md#ask-a-local-decision-model)
  can use `--player model --env-file .env`. The default `novelty` player is offline.
- If the approved model is unavailable or authorization is unclear, stop and
  report the blocker. Never substitute scripted inputs, a mock endpoint or
  an offline player for AI gameplay. The model flag alone doesn’t prove who played.
- Generate one pilot on the pinned reference. Inspect it and watch the replay
  before scaling up. Record the observed gameplay event and frame. Retry menu-only
  routes in a fresh trial; don’t count them toward a gameplay request.
- Freeze reviewed inputs and replay offline. Reference self-replay establishes
  reproducibility, not candidate parity.

## Boundaries

- Cores execute native code. Only use trusted builds and explicitly authorized
  local configuration. Model play sends screenshots to the decision service.
- Only commit reviewed, shareable controller inputs and portable pins under
  [regressions/](docs/regressions.md). Keep private trials, locks, reports, ROMs,
  firmware, saves, private paths, endpoints and credentials out of Git.
  Never print `.env` contents.
