# Retroflux roadmap

See [architecture](docs/architecture.md) for player boundaries,
[compatibility](docs/compatibility.md) for tested builds and
[milestone history](#milestone-history) for the original phases.
The [pre-split roadmap](https://github.com/nchapman/retroflux/blob/c86a574b6047672bc5b430201db75924fea4866c/PLAN.md) records paused accuracy work,
port baselines and handoffs. Core development now belongs in the
[Retroflux SDK](https://github.com/nchapman/retroflux-sdk).

## Finish everyday playback

[Desktop shortcuts](docs/cli.md#windowed-shortcuts), [profiles](docs/profiles.md)
and [battery checkpoints](docs/autosaves.md) have landed ahead of the original
sequence. Follow up with per-core mappings and runtime option visibility
updates. Deterministic tests cover missed display deadlines, audio recovery
with simulated clock drift, and restart after save failures. Verify fast-forward
timing and core overrides on more real cores.

**Exit criteria:** exercise pause, single-step, reset, remapping, slot hotkeys
and periodic saves under display stalls and failure. Check that controls stay
responsive, audio and pacing recover, and a failed write preserves the last
valid save. Test pacing with a controllable clock and simulated device drift,
not just a display whose refresh rate happens to match the core.

## Extend compatibility from real cases

- **Controllers:** test routing, rumble strength, disconnect and stopping
  effects on teardown.
- **Firmware and content:** cover multi-file content, subsystems and disk
  control with real workloads. Don't expose host paths by default.
- **Hardware video:** verify on-screen and offscreen playback with independent
  fixtures and [Pulse exports](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/sdk-video.md). Keep software-only cores device-free.

**Exit criteria:** demonstrate actual use in a core, not just a successful
probe. Test the frontend and shared loader, including rejection and cleanup.
Never advertise a service the host can't provide.

### Candidate real-core matrix

These are **coverage targets**, not support claims. For each run use authorized
homebrew or test content and [record](docs/compatibility.md#recording-a-result)
the exact build, host target, content hash, firmware, options, features exercised
and outcome. A smoke test doesn't establish the entire row.

| Core | Coverage target | Recorded evidence |
| --- | --- | --- |
| Gambatte | Handheld rendering, options, input, RTC and saves | [First metadata and playback checks](docs/compatibility.md#gambatte-game-boy-and-game-boy-color), [MBC3 probe](docs/compatibility.md#phase-8-gambatte-cartridge-probe) |
| MesenCE (`mesen2`) | NES playback, battery and snapshot restoration | [NES probe](docs/compatibility.md#mesence-nes) |
| Nestopia | Basic software-rendered execution | [Phase 7e](docs/compatibility.md#phase-7e-nestopia-and-snes9x) |
| Snes9x | Geometry changes and audio timing | [Phase 7e](docs/compatibility.md#phase-7e-nestopia-and-snes9x) |
| mGBA | Save memory and content loading | Candidate |
| Genesis Plus GX | Multiple systems and controller configurations | Candidate |
| Beetle PSX | More demanding content and system requirements | Candidate |
| Hardware-rendered cores | Graphics context negotiation and resource sharing, not just GPU presentation | [Libretro hosting](docs/compatibility.md#flycast-on-linux) and [Wayland fixtures](docs/hardware-bench.md#presentation-gate); [direct SDK renderers and Pulse export](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/sdk-video.md) |

### Later, not prerequisites

Defer measured display synchronization, rewind/run-ahead, netplay and
achievements. Instrumentation and memory maps alone don't implement
achievements. Prioritize consoles and
handhelds over raw keyboard/text, mouse, MIDI and other specialty peripherals.

## Decision rules

- Follow the [design principles](docs/design.md): one well-tested experience
  for our own machines, not accuracy presets. Respect third-party options and
  accept unmodified host-compatible cores without requiring Rust adapters.
- [Study RetroArch source](docs/clean-room.md) for behavior and design
  tradeoffs. Choose an architecture that fits Retroflux. Pin the public
  header and generation procedure. Distinguish ABI requirements from
  implementation choices and verify compatibility with reproducible tests.
- Keep ordinary [checks](docs/architecture.md#fixtures-and-tools) headless and
  independent of external cores, games and RetroArch. Benchmark hot paths.
  Keep raw captures, game images, firmware and saves private.

### Callback safety

Preserve the [loader lifetime](docs/architecture.md#core-inspection) and
[callback invariants](docs/architecture.md#playback). Before allowing in-process
replacement, verify loader close behavior and native hook lifetimes on every
supported target. Defer asynchronous callbacks until ownership, synchronization
and teardown are tested. A fresh process isolates a run; it isn't a sandbox.

## Milestone history

**Completed phases 0–8.** These summarize the original exit checks, not a
current component list or a claim that every core works.

| Phase | Delivered and checked |
| --- | --- |
| 0 — Scaffold | Cargo workspace, pinned mise toolchain, lint and build policy, shared contracts, fixture and oracle skeletons, CLI help/version, architecture and provenance logs. |
| 0a — Native SDK | Deterministic Pulse input, video and audio via a test host without a library or devices. |
| 1 — ABI | Pinned bindings, fixture inspection, incompatible library errors and opt-in Gambatte metadata without a ROM. |
| 2 — Headless and export | [Native/exported Pulse parity](docs/compatibility.md#phase-2-local-checks), including direction changes and reset; independent diagnostic lifecycle and failure checks. |
| 3 — Frontend oracle | [Six paired scenarios](docs/compatibility.md#phase-3-retroarch-oracle) for exported Pulse and the diagnostic core against RetroArch 1.22.2. |
| 4–6 — Interactive playback | [Windowed software frames](docs/compatibility.md#phase-4-windowed-video), [keyboard and gamepad controls](docs/compatibility.md#phase-5-controls), [resampling, pacing and bounded audio](docs/compatibility.md#phase-6-audio-and-timing). |
| 7a–b — Persistence | [Atomic battery saves](docs/compatibility.md#phase-7a-save-ram), failure preservation, [slot identity, integrity and serialization quirks](docs/compatibility.md#phase-7b-save-states). |
| 7c–e — Compatibility | [Modern and legacy options](docs/compatibility.md#phase-7c-core-options), overrides, persistence and update notifications; [SDK/export parity](docs/compatibility.md#phase-7d-sdk-and-export-parity); pinned Nestopia and Snes9x checks. |
| 8 — Console SDK and diagnostics | Reporting, logging, timing, controller negotiation, RTC, dynamic software AV and richer options; fixtures and the generated Gambatte cartridge probe. |

**Original follow-ons:** phase 9 was the first port, 10 console playback and
11 extended compatibility. Work now overlaps those phases. The frontend and
Lab split into separate applications in `9c59256`; use the [workspace map](docs/architecture.md)
for command ownership rather than historical examples.
