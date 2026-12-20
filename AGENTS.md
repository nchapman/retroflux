# Retroflux

Rust emulator SDK, frontend and Lab. For emulator work, start with
[port verification](docs/port-verification.md#first-session) and the target
port’s instructions, `mise tasks`, `retroflux.toml` and gameplay presets.

## Emulator port policy

**Emulator ports are NOT clean-room reimplementations.** Read the pinned
upstream emulator source and use it to port behavior into idiomatic Rust.
The frontend research policy does not apply to emulator cores. Record the
revision, license and attribution; respect file-specific terms and notices.
Do not copy reference code.

Start implementing a working power-on path early. Use targeted probes and
frozen replay to check the implementation, not as a prerequisite to understanding
every device. Reuse existing pilots; don't wait for a full recording campaign.

Apply this distinction to every scaffold, plan, roadmap and delegated task.
Never impose a black-box-only rule on a port. The pinned binary verifies
results; it is not the only permitted source of engineering information.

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

- For frontend work only, follow the [frontend research policy](docs/clean-room.md).
- Cores execute native code. Only use trusted builds and explicitly authorized
  local configuration. Model play sends screenshots to the decision service.
- Keep ROMs, firmware, saves, recordings, private paths, endpoints and credentials
  out of Git. Never print `.env` contents.
