# Compatibility scenarios v1

Run `mise run oracle:capture` then `mise run oracle:compare` on macOS ARM64.
See [the pinned release and procedure](../../docs/compatibility.md#phase-3-retroarch-oracle).
This directory contains authored requirements, not raw captures. The
[scenario list](../../tools/oracle/src/lib.rs) is closed: no external content,
fault injection or arbitrary core paths. Each process gets three neutral input
steps at most, no firmware, and the same fixture binary as its counterpart.

| Scenario | Generated input | Required observations | Baseline |
| --- | --- | --- | --- |
| `observe` | No content | No-game accepted, diagnostic playback | Pass |
| `observe-memory` | `test.diag`: `test`, NUL, `data` | Memory load, diagnostic playback, reference auto-save | Pass |
| `observe-path` | Same nine bytes | Full-path load, diagnostic playback | Pass |
| `observe-reject` | No content | Failed load, no frames or unload, deinit | Pass |
| `pulse` | No content | No-game accepted, Pulse playback | Pass |
| `pulse-memory` | `start.pulse`: byte `0x0d` | Memory load, Pulse playback | Pass |

## Assertions and allowed differences

The [checker](../../tools/oracle/src/check.rs) validates each frontend independently.
A matching bug on both sides still fails. It consumes every event, checks required
phases in order and reports the first broken expectation on each side. Counts in
the comparison report are for review, not a raw trace equality test.

- Require metadata and an active environment before init, then load. Metadata can
  precede environment registration. At setup boundaries allow reordered or
  repeated AV/input setters, but require all five before the first frame.
  No setters are required for a rejected load. A successful load must have one
  unload before deinit. A rejected load must not unload, even though the pinned
  reference exits with 0 (Retroflux: 1).
- Diagnostic: require active options `first|second`, value `first`, no update,
  and distinct, stable system/save responses at registration, init and deinit.
  Paths are interned locally in encounter order. Compare roles and equality,
  never absolute prefixes. Require active logging on both frontends.
- The reference makes two extra environment calls before active setup and two
  before playback. In the diagnostic it makes another pair **inside** the AV
  change. Validate the probe responses separately: no options, logging or
  directories and, where queried, no-game accepted then declined. These are
  observations of this release, not requirements for other frontends. The
  [C regression](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core/smoke.c) exercises nested metadata and environment
  calls without replacing the live environment route.
- Both require accepted RGB565 and the ordered [diagnostic](v1/diagnostic.frames)
  or [Pulse](v1/pulse.frames) events: AV, polling, input coordinates and values,
  frame dimensions and pitch, stereo counts, and diagnostic dupe, resize, timing
  and shutdown. These are callback observations, not a display or speaker test.
- Only the reference `observe-memory` enables auto-save. Require at least one
  four-byte size query and a successful serialization of frame 3 before unload.
  These paired CLI runs don't request a Retroflux state slot. The C host
  checks restore; [separate tests](../../apps/retroflux/tests/states.rs)
  cover Retroflux's on-disk slots.

## Historical run (before Retroflux logging)

This capture predates Retroflux logging support. All six pairs passed on
macOS 27.0.1 (26A434), ARM64, Rust 1.99.0 debug,
Retroflux 0.1.0 and RetroArch 1.22.2 (69a4f0ea), using [this config](retroarch.cfg).
Two consecutive captures produced the same event hashes. Successful runs saw
5 AV/input registrations in Retroflux vs 17 in the reference; neither side
short-wrote an audio batch. Diagnostic playback submitted six stereo frames,
Pulse 2,400. The observed build hashes below are provenance, not pins for local
rebuilds. Each new capture records its own SHA-256 values.

| Local build | SHA-256 |
| --- | --- |
| Retroflux | `33282769400aa1d0321ba9b9c70c7dfde17883d44b8f261ae223f9d15580ecd5` |
| Diagnostic | `f842fa57e62a6232f012f40d0885c13b4c42c087955819b4dd99205f3f65ba83` |
| Pulse (`oracle` feature) | `60ff37f801315ca89c3376eef721efff32c92e5b964d38ecdd2b7ae93498d808` |
