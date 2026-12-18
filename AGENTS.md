# Retroflux

Rust emulator SDK, frontend and Lab. For emulator work, start with
[port verification](docs/port-verification.md#first-session) and the target
port’s instructions, `mise tasks`, `retroflux.toml` and gameplay presets.

## Commands

From this checkout, use the release-mode mise tasks:

- `mise run lab -- new --help` — [scaffold a port](docs/scaffold.md).
- `mise run lab -- playtest --help` — [play one route](docs/playtest.md).
- `mise run lab -- suite generate --help` — [record a suite](docs/suites.md).
- `mise run run -- --help` — play or watch a recording in the frontend.

Run `mise run check` for code changes. For docs only, stage new Markdown
files before `mise run docs:check`; the checker uses Git’s file list.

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

- Follow the [clean-room policy](docs/clean-room.md). Don’t copy reference code.
- Cores execute native code. Only use trusted builds and explicitly authorized
  local configuration. Model play sends screenshots to the decision service.
- Keep ROMs, firmware, saves, recordings, private paths, endpoints and credentials
  out of Git. Never print `.env` contents.
