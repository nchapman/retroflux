# Frontend consolidation and RetroArch parity

Completed checklist, from Retroflux `37bda10` through `676dd32`. For current
ownership rules, see [architecture](architecture.md#where-application-behavior-belongs).

One frontend owns product
behavior; hosts supply resources, capabilities, events and platform operations.
This is a source audit against [RetroArch 1.22.2](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576), not a claim of paired runtime parity.
See [provenance](clean-room.md) and [intentional differences](retroarch-differences.md).
Checked evaluations record a decision, not necessarily a new feature.

## Architecture investigation and change order

The [existing ownership rule](architecture.md#where-application-behavior-belongs)
is correct. The failure was allowing two implementations *inside* the
frontend, plus callers that select different policies. The paths below name
the audit baseline. Treat the following as the combined change list, in
dependency order, with parity IDs defined below. Each change must test the
same decisions with equivalent facts from different host layouts.

### 1. Core selection and inputs

- [x] **A1 One resolver** (P3). Replace `emulators/desktop.rs` and
  `emulators/installed.rs` decision trees with one selection path. Separate
  allowed locations, naming, optional preferences and mappings from candidate
  ordering. Test equivalent choices across library, package and executable
  layouts, explicit failures, indirect paths, archives and resume. Keep the
  trusted library ahead of the application directory. No new native-code roots.
- [x] **A2 Capability selection** (P3, P15). Use trusted optional sidecar
  extension facts to skip known mismatches before opening an automatic core.
  Don't execute candidates while browsing. Check the actual selected core
  before loading content. Do not retry a failed launch. Keep explicit mappings
  authoritative and preserve native containers.
- [x] **A3 Input facts** (P1). Fix Android `controls.rs` and SDL `input.rs`
  trigger loss through shared normalization. Keep device indices, scan codes,
  axis ranges and physical buttons in adapters. Test simultaneous key/axis input.
- [x] **A4 Theme selection** (P4). Stabilize `menu/appearance/themes.rs`
  without doing unbounded manifest reads on startup.

### 2. Launch, storage and lifecycle

- [x] **B1 Launch plan.** Replace host-specific assembly in desktop
  `launcher/host.rs`, handheld `host.rs` / `drivers.rs` / `miyoo/main.rs` and
  Android `activity.rs` with one launch plan carrying selected core, save,
  firmware, core-save and option identity, and fresh/resume intent. Hosts
  authorize opening native code and supply surface and wake hooks. Keep existing
  on-disk layouts; test missing BIOS, M3U saves and cancellation.
  [LaunchPlan](../crates/retroflux-frontend/src/playback/plan.rs) binds
  intent and layout before the worker opens content. Compare RetroArch
  [runloop.c:4286–4305](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L4286-L4305):
  Retroflux keeps playlist identity and does not require firmware for all cores.
  The layout matrix and desktop resume tests cover both fresh and resumed games.
- [x] **B2 Storage and browsing** (P15, P17). Unify frontend extension filters
  and group complete disc sets in library discovery. Model browse-only separately
  from launch availability. Test equivalent catalogs and preference round trips
  with split card roots, private app data and a trusted desktop root. Never read
  executable mappings from untrusted ROMs.
- [x] **B3 Activity and shutdown** (P2, P17). Feed focus, visibility, surface
  readiness and OS lifecycle facts to one transition table in `Application`.
  Keep native handle cancellation before joining. Preserve pause vs suspend
  audio behavior. Test minimize/restore, surface loss, pause, quit, failed
  finish, playtime credit and error precedence. Add interval checkpoints.
- [x] **B4 Scheduling.** Consolidate pad polling, menu redraw and inactive
  deadlines. Hosts translate deadlines to OS waits and report refresh; keep
  SDL 1.2 polling limitations. Test fractional cadence and inactive wakeups.
  [Activity and scheduling](../crates/retroflux-frontend/src/application/activity.rs)
  test all 16 focus, visibility, resume and surface combinations and deadline
  precedence. Unlike [RetroArch's optional pause on focus loss](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L6540-L6574),
  suspension is independent of a user's pause. Application shutdown tests
  cover simultaneous host and save errors; native request cancellation remains
  the host's responsibility before joining.

### 3. Interaction and presentation

- [x] **C1 Controls** (P6–P9). Move shortcut, Back, navigation, repeat and
  chord decisions out of host key handlers. Share repeat machinery between
  `Application::poll` and `MenuPad` while preserving context-specific actions.
  Test press/hold/release across library, game, pause and focus changes.
  [Keyboard](../crates/retroflux-frontend/src/keyboard.rs) and
  [controller](../crates/retroflux-frontend/src/pad.rs) tests cover context
  switching and release barriers. Physical device brightness chords stay in
  adapters because the OS intercepts them.
- [x] **C2 Settings** (P15, P16). Supply capabilities for actions and hints
  instead of product checks on platform names. Add compatible-core selection
  and preferences UI; verify unsupported choices cannot enable native loading.
- [x] **C3 Video** (P5, P10, P12, P13). Give frame transforms, preview
  availability and retry decisions shared owners. Surface adapters report
  classified failures and perform recreation. Distinguish recoverable surface
  loss from fatal device errors. Test equivalent pixels, retries and shutdown
  with fake providers before hardware probes.
- [x] **C4 Core protocols** (P11, P14, P17). Keep ABI handling in the loader,
  audio mechanisms in audio, and user-facing fallback in the frontend. Verify
  with diagnostic cores and paired upstream runs where behavior is uncertain.

### 4. Enforcement and release

- [x] **D1 Guardrails.** Keep selection behind a shared API; enforce host and
  reusable-crate dependency direction in [check_frontend.py](../tools/check_frontend.py).
- [x] **D1b Follow-up.**
  Require behavioral matrices for new hosts and cross-host actions. Review target-specific
  branches and remove redundant direct dependencies after tracing all features.
  Don't ban native surface, device, or CLI dependencies by name alone.
- [x] **D2 Verification.** Run workspace checks, coverage, feature builds,
  trusted Linux graphics probes, ARM cross-builds and Android checks where
  available. Distinguish simulated layout tests from physical device results.
  Review each batch and record any remaining blockers here.

  A1–A4: Linux desktop launcher and handheld tests passed, including separate
  Mesa Vulkan, GLES and software fallback probes. Brick and RG40XX V cross-builds
  and the QEMU smoke check passed. Android lint passed with NDK 28.2 via
  `ANDROID_NDK_HOME`. These checks do not cover physical handhelds or Android
  devices. B1–B4 repeated these gates with 90.7% workspace line coverage.
  D1b: classified apps in the dependency check and documented the required
  matrices in [architecture](architecture.md). The manifest audit found
  direct host edges used by CLI, adapters, feature-specific paths or tests;
  retained those dependencies. Pause rows consume video and shortcut
  capabilities instead of identifying hosts.

  C1 (`e9bf9f6`): workspace checks and coverage passed (90.8%), as did
  Android lint, Linux launcher tests and ARM builds. For the remaining batch:

  - The integrated `mise run check` and `mise run coverage` passed with
    44,269 of 48,773 production lines covered (90.8%, 90% threshold).
    Coverage serialized fixture-heavy test executables on macOS.
  - On macOS arm64, `bindings:check` verified header and ABI layouts;
    `video:check` exercised GPU readback, UI rendering and a window smoke
    test. `sdk:graphics` compared native and exported GL Core against software.
    `video:bench` passed both CPU presentation benchmarks.
  - On Linux Wayland with Intel graphics and Mesa, `sdk:graphics`,
    `hardware:check` and `handheld:vulkan` passed. The native Wayland
    resize/duplicate test and SDL retained-video test ran, not just compiled.
    Pulse exercised GL Core, Vulkan, GLES 2.0–3.2 requests and fallback paths.
    The desktop launcher suite passed 14 tests. `audio:bench`, `hardware:bench`
    and all four `vulkan:bench` tests passed. The synthetic 1280×960 GPU
    transfer run presented 210 GL frames with no readbacks or stalls.
    These are device observations, not general performance guarantees.
  - Brick and RG40XX V cross-builds passed without a dynamic Vulkan dependency.
    The QEMU smoke run and Android NDK 28.2 lint passed. No physical Android
    or handheld run, motor feedback, power measurement or actual GPU reset
    is claimed. Device loss tests inject failures.
  - Review regressions failed first, then passed: automatic preflight can
    skip missing firmware without retrying a launched core, and subsystem
    registration rejects nonpersistent standard IDs. Custom storage follows
    the [trusted-core writable memory contract](frontend-subsystems.md).

## Parity inventory

### Already landed on this branch

- [x] Reset frame time on pause even without a run, use reference intervals
  on manual steps and fast-forward, and test resume (`148c962`).
- [x] Restore bounded state payloads at their saved length across sessions.
- [x] Preserve desktop trigger pressure; gate inactive desktop keyboard input
  and restore SDL keyboard focus independently of minimization.
- [x] Recover from isolated oversized audio callbacks without unbounded buffering.
- [x] Decode ZIP and 7z for single matching cartridges, preserve native archive
  handling and check Lab workload/trace identities (`37bda10`).

### Correctness and durability

- [x] **P1 Android pressure.** Preserve fractional L2/R2 through mapping and
  recording, independent of digital presses. Test 0.3/0.7 and digital fallback
  (`input/input_driver.c:920–960`). Check SDL sources too.
- [x] **P2 Save durability.** Schedule changed SRAM and RTC checkpoints during
  uninterrupted play (`save.c:220–253`). Snapshot on the core thread; bound
  pending writes, order them against pause/exit, surface failures and test
  interrupted sessions without sleeping. Do not overwrite saves on failed restore.
  [Checkpoint tests and ordering](frontend-checkpoints.md).
- [x] **P3 Selection.** Filter automatic candidates by system and known format
  before choosing a library (`core_info.c:2210–2236`). Preserve explicit choices,
  trust roots and save identity. Never retry after core initialization fails.
- [x] **P4 Themes.** Make selection deterministic for collections above the
  startup scan cap. Test opposite enumeration orders and saved preferences.

### Presentation, input and transport

- [x] **P5 Rotation.** Implement `SET_ROTATION` (`runloop.c:1872–1892`,
  `gfx/video_driver.c:1963–1964`). Check all quarter turns, odd-turn aspect,
  live changes, software and GPU presentation, screenshots and previews.
- [x] **P6 Frame advance.** Expose a shared paused-step action (`runloop.c:6583–6589`);
  run exactly once, report stepping throttle during the run, refresh the preview,
  suppress audible output and remain paused. The player primitive alone is not UI.
- [x] **P7 Paused reset/load.** Invalidate stale previews or show a known snapshot.
  Preserve zero hidden runs unless deliberately changing policy; RetroArch runs
  extra frames (`retroarch.c:3397–3403,3456–3461`). Decide how paused fast-forward
  toggles affect resume and test held-key release.
- [x] **P8 Controls.** Offer opt-in stick-to-D-pad modes with analog-aware
  suppression (`input/input_driver.c:1887–1905`); check rumble availability vs
  active ports and physical delivery. Keep polling base IDs.
- [x] **P9 Rewind.** Evaluate bounded interactive rewind separately from seek;
  test memory limits, audio reset, save consistency and unsupported cores.

  Evidence: [frame stepping and preview invalidation](frontend-stepping.md),
  [stick conversion and rumble routing](frontend-stick.md), and
  [rewind experiments](frontend-rewind.md). Keep rewind unavailable because
  live restores can persist inconsistent battery regions.
- [x] **P10 Software repeats.** Compare unnegotiated null frames after first
  video against RetroArch with a diagnostic core before relaxing strict handling. [Paired results](frontend-repeats.md) support keeping strict negotiation.

### Core and platform compatibility

- [x] **P11 Subsystems.** Copy subsystem descriptions and launch ordered,
  optional components with `retro_load_game_special` (`runloop.c:7909–7912`).
  Check extension overrides, content identity and per-component saves.
- [x] **P12 GL.** Evaluate legacy compatibility-profile contexts separately
  from GL Core (`runloop.c:2239–2245`). Test context loss, repeated reset,
  repeated negotiation and resource teardown; evaluate caching only on restart.
- [x] **P13 Vulkan.** Exercise repeated swapchain invalidation, frame retention
  and device-loss teardown. Keep retries bounded; investigate stalled idle waits
  without freeing in-flight resources (`gfx/common/vulkan_common.c:1875–1888`).
- [x] **P14 Audio.** Probe rates outside 8–192 kHz, underrun prediction vs
  RetroArch's 25% threshold (`runloop.c:7247–7286`) and hostless batch returns.
  Keep current bounds until quality, cost and a real incompatibility are measured. See [audio probes](frontend-audio.md).
- [x] **P15 Library UX.** Explain missing cores/firmware before launch, show
  compatible choices and persist game/system preferences. Evaluate optional
  trusted `.info` metadata, explicit archive member selection and ZIP64 directory
  support. Preserve single-member safety and 7z solid-block budgets.
- [x] **P16 Options and diagnostics.** Document malformed re-registration policy;
  test visibility refresh ordering. Evaluate localization, username and on-screen
  messages instead of hardcoded English/console-only reporting.
- [x] **P17 Lifecycle.** Verify explicit close on all exits, Android destroy
  without a preceding surface termination, idle power when SDL loses focus,
  enable flags for muted/headless hosts, disc index restoration and stable
  per-game keys across alternate path spellings.

### Verification notes

- P5: [rotation and presentation](frontend-rotation.md).
- P11–12: [ordered subsystem launches](frontend-subsystems.md) and
  [GL negotiation and loss](frontend-gl.md).
- P13: [bounded surface recovery and idle-wait limits](frontend-vulkan.md).
- P15: [Game Actions and preference priority](library.md) and
  [firmware probes](../crates/retroflux-frontend/src/emulators/metadata/firmware.rs).
  RetroArch `69a4f0e` checks extensions and firmware in `core_info.c:2210–2290`
  and recognizes archive-delimited paths in `menu/cbs/menu_cbs_ok.c:2648–2669`.
  Keep unambiguous extraction: member selection would need a stable member
  identity across browsing, saves, recordings and full-path loads, not a
  delimiter guessed from a real path. The [archive tests](../crates/retroflux-libretro/src/content.rs)
  accept ZIP64 member fields within an ordinary directory. Don't add ZIP64
  directories: the 4096-entry, 8 MiB directory and 256 MiB archive caps
  already fit classic fields. Extra locator/end records would need separate
  validation before allocation. Retain the independent 7z solid-block cap.
- P16–17: [options, language and messages](frontend-options.md) and
  [close, idle, disc and identity probes](frontend-lifecycle.md).

### Findings not to implement as reported

- `state_size()` already checks persistent quirks before restore. Recorded
  `Frame::poll` does not advance playback. Do not change either based on the
  behavior of a separate scripted test input.
- Keep Vulkan graphics+compute and documented image layouts (upstream
  `libretro-common/include/libretro_vulkan.h:150,326–328`). Do not assume
  a transfer-only layout can be sampled.
- Keep content overrides within advertised extensions (vendored
  `libretro.h:8249–8254`), geometry within declared limits and run-phase
  restrictions. Do not treat rejected malformed options as a new core session.
- Keep explicit close distinct from best-effort Drop: the environment route
  survives without host sinks. Preserve mismatched battery-size rejection,
  intentional session-only appearance settings and rejection of ambiguous
  archives. These are not regressions to fix by copying RetroArch.
