# Retroflux roadmap

**Accuracy work paused.** GB, GBA, NES and SNES now report register
accesses during frozen replay. The last verified baselines matched all 168
acceptance routes (11 GB, 50 GBA, 57 NES, 50 SNES). This is not release
qualification. See [next steps](#next-steps-when-accuracy-work-resumes)
and each port’s `ROADMAP.md` before resuming.

See [architecture](docs/architecture.md) for current workspace boundaries,
[compatibility](docs/compatibility.md) for tested builds and [milestone history](#milestone-history)
for the original phases. Phase numbers are not the order of remaining work.

**CPU toolkit:** All six rounds of [adoption](docs/cpu-toolkit-plan.md) across
eight CPUs have merged. See the [results](docs/cpu-toolkit-results.md) for
verified revisions and the [performance gate](docs/cpu-performance.md) for future changes.

**Starting another port?** Follow the [port checklist](docs/port-verification.md)
and [generate a pilot](docs/suites.md#record-a-new-route) before implementing
the machine. Each port owns its presets, approved inputs and results.

## Next steps when accuracy work resumes

1. [Replay the frozen routes](docs/execution-coverage.md#replay-frozen-routes)
   with `mise run coverage:registers` in the relevant port. The reports
   count candidate bus accesses, not device effects or reference agreement.
2. Start with small, original test programs: CGB HDMA status, GBA keypad
   interrupts, NES OAM readback and SNES OAM and palette readback. Compare
   against the pinned reference before changing behavior. Preserve each
   confirmed difference as a regression test and rerun exact acceptance.
3. Decide separately how to handle the GBA reference’s header-dependent
   idle policy. Five F-Zero recordings outside acceptance still differ in
   audio. Keep existing defaults and frozen inputs unchanged pending that
   decision.

## Console-first roadmap

### 1. Verify the first handheld port

Use the [Gambatte handoff](docs/gambatte.md) and the sibling port's `PLAN.md`
for machine-specific coverage. Measure emulator correctness against pinned
Gambatte alone. Report native/export integration and performance separately.

1. **Pin the target.** Record the upstream revision and binary, model, options,
   content hashes, inputs and observations [before comparing builds](docs/diff.md#establish-port-parity).
   Boot a generated cartridge on both Rust paths. Check controls, pixels,
   ordered stereo samples, reset, RTC, battery RAM and snapshot cross-restore.
2. **Extend gameplay coverage.** Replay the port's frozen DMG and CGB suites
   offline. [Generate new routes](docs/gambatte.md#record-new-gameplay) separately.
   Development of the [visual playtester](docs/playtest.md) is paused;
   replay needs no model or decision server. Run both suites
   against the reference, a known mismatch and the port. A missing recording or
   premature stop must never pass.
3. **Explain differences.** Find the first divergent frame, then narrow it with
   [instruction or bus traces](docs/traces.md) where useful. Preserve the last
   matching revision per workload, or record a parity gap. Reduce failures to
   focused tests with expected values from the same Gambatte build.

**Exit criteria:** meet the [port acceptance criteria](docs/port-verification.md#definition-of-done)
for the agreed scope. Require exact matches through the expected endpoints,
independent review and sustained release-build measurements on desktops and
representative low-end ARM handhelds. Report defects and missing evidence
separately. Before starting the next port, hand off a pinned reference, agreed
scope and runnable suite. Validate the process on a second console before
generalizing it.

### 2. Finish everyday playback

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

### 3. Extend compatibility from real cases

- **Controllers:** support port-type changes in native machines. For rumble,
  test routing, strength, disconnect and stopping effects on teardown.
- **Firmware and content:** design a native host service for auxiliary files,
  content overrides, extended game info and VFS lifetimes. Don't expose host
  paths by default. Cover multi-file content, subsystems and disk control with
  real workloads.
- **Hardware video:** [extend Pulse coverage](docs/sdk-video.md#implementation-and-release-gates):
  share renderer lifecycle, keep GL and Vulkan calls direct, and verify native
  and exported runs on screen and offscreen. Use independent C fixtures
  for import and export checks. Keep software-only cores device-free.
- **SDK and export:** add richer logging and notifications, memory maps, cheats
  and state sizes that change during play as needed. A size chosen per load is
  not arbitrary variable-length serialization.

**Exit criteria:** for each capability, demonstrate actual use in a core,
not just a successful probe. Test the applicable frontend, native and export
paths, including rejection and cleanup. Preserve unknown command IDs until the
pinned contract defines them. Never advertise a service the host can't provide.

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
| Hardware-rendered cores | Graphics context negotiation and resource sharing, not just GPU presentation | [Libretro hosting](docs/compatibility.md#flycast-on-linux) and [Wayland fixtures](docs/hardware-bench.md#presentation-gate); [direct SDK renderers and Pulse export](docs/sdk-video.md) |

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
