# Retroflux implementation plan

**Status: Phases 0–8 complete.** The [console-first roadmap](#console-first-roadmap) prioritizes the first native handheld port. [Save RAM](docs/architecture.md#save-ram) and [save states](docs/architecture.md#save-states) are supported. [Core options](docs/architecture.md#core-options) are configurable. Native and [exported SDK cores](CORE_SDK.md) can opt into these capabilities. [Compatibility checks](docs/compatibility.md#phase-7e-nestopia-and-snes9x) cover pinned Gambatte, Nestopia and Snes9x builds. See the [README](README.md) for current functionality.

Retroflux is an independently implemented Rust frontend for unmodified, dynamically loaded libretro cores. RetroArch is a behavioral reference, not a design template. The first playable target is a software-rendered core on macOS ARM64. Keep the portable layers usable on Linux and Windows from day one.

## 1. Design principles

Follow the [product design principles](docs/design.md) when deciding what to build and which trade-offs to accept.

- **One recommended experience.** For our own emulators, ship one well-tested implementation rather than accuracy presets. Check sustained play on representative low-end ARM handhelds as well as desktops.
- **Bring your own core.** Existing libretro cores should not need recompilation, patches, or Rust adapters. Respect core-defined options and document the capabilities and host ABI each supported core requires.
- **Separate responsibilities.** Replacing the display, audio device, or controller implementation must not require changing libretro dispatch. No platform crate needs to understand libretro.
- **Headless first.** Test core execution without a window, GPU, audio device, physical controller, or commercial game content.
- **Safe Rust by default.** Deny unsafe code outside explicitly audited boundaries. Keep C pointers, callback routing, and dynamic library ownership out of the runtime and backends.
- **Small interfaces.** Add abstractions at meaningful boundaries, not around every implementation detail.
- **Reproducible development.** Use mise for toolchains and development tools, Cargo for Rust dependencies, and commit `Cargo.lock`.

## 2. Compatibility research policy

Use the [public libretro documentation](https://docs.libretro.com/development/cores/developing-cores/) and the standalone public `include/libretro.h` from [libretro-common](https://github.com/libretro/libretro-common) as the interface contract. Keep the commit permalink, file hash, license and generation procedure in the [provenance log](docs/clean-room.md). Never generate against a moving branch. Preserve applicable notices.

Use a released RetroArch binary to observe externally visible behavior through our own diagnostic core. Record the binary version, platform, configuration, inputs, and observations. Targeted source inspection may clarify observable frontend behavior under the [research policy](docs/clean-room.md). Record pinned sources separately from binary observations. Keep design and code independent; never copy or translate RetroArch code.

Distinguish API requirements, optional capabilities, and observed quirks. If the oracle differs from the documented contract, record the discrepancy and justify any compatibility accommodation with a reproducible test. Do not blindly reproduce bugs.

## 3. Workspace and dependency boundaries

```text
retroflux/
├── Cargo.toml
├── Cargo.lock
├── mise.toml
├── rustfmt.toml
├── .gitignore
├── README.md
├── crates/
│   ├── retroflux-core/
│   ├── retroflux-libretro-sys/
│   ├── retroflux-libretro/
│   ├── retroflux-runtime/
│   ├── retroflux-video/
│   ├── retroflux-audio/
│   ├── retroflux-input/
│   ├── retroflux-window/
│   ├── retroflux-movie/
│   ├── retroflux-trace/
│   ├── retroflux-sdk/
│   ├── retroflux-test-host/
│   └── retroflux-libretro-export/
├── apps/
│   ├── retroflux/
│   └── retroflux-lab/
├── cores/pulse/
├── tests/
│   ├── test-core/
│   ├── compatibility/
│   └── fixtures/
├── tools/oracle/
└── docs/
    ├── architecture.md
    ├── clean-room.md
    └── compatibility.md
```

Four layers: application composition, session runtime, independent core integration and platform services, and shared contracts. Selected dependencies (arrows mean **depends on**, not data flow):

```text
retroflux (frontend)   ───► retroflux-runtime ──► retroflux-core
                       ├──► retroflux-libretro ─► retroflux-core
                       │                       └► retroflux-libretro-sys
                       ├──► retroflux-video ────► retroflux-core
                       ├──► retroflux-audio ────► retroflux-core
                       ├──► retroflux-input ────► retroflux-core
                       ├──► retroflux-window ───► retroflux-core
                       └──► retroflux-movie ────► retroflux-core

retroflux-lab (tools)  ───► retroflux-libretro
                       ├──► retroflux-movie
                       └──► retroflux-trace ────► retroflux-movie
```

| Crate | Owns |
| --- | --- |
| `retroflux-core` | Platform-neutral session and host contracts, frames, samples, controls, timing metadata. No FFI or platform dependencies. |
| `retroflux-libretro-sys` | Raw C ABI types, constants, layouts, callback and exported function signatures. |
| `retroflux-libretro` | Dynamic library ownership, symbol resolution, lifecycle, environment negotiation, callback bridge, safe session adapter. |
| `retroflux-runtime` | Session orchestration, emulation clock, frame pacing, state and save policy. No concrete backend dependencies. |
| `retroflux-video` | Frame conversion, textures, scaling, aspect ratio and presentation. |
| `retroflux-audio` | Buffering, resampling, device output and timing feedback. |
| `retroflux-input` | Physical device state, mappings and virtual controllers. |
| `retroflux-window` | Native window lifetime, event loop, display management and normalized events. |
| `retroflux-movie` | Shared [input movie](docs/movies.md) format, controller `Frame`, recording and replay. |
| `retroflux-trace` | [SM83 instruction and bus traces](docs/traces.md), including Game Boy movie input mapping. |
| `retroflux` | Frontend: `run` (including movie recording and replay), `info` and `audio-devices`. |
| `retroflux-lab` | Independent CLI for `diff`, `suite` (including benchmarking and profiling), `playtest`, `trace`, `diff-trace`, `inspect-trace` and their hidden workers. |

The frontend supplies the runtime with a session implementing the shared contract and the selected host services. Window and renderer integration belongs at composition time. Do not let `retroflux-core` become a general utilities crate or a mirror of the C header.

### Native Rust cores

The [SDK](CORE_SDK.md) is a second session pathway, not an alternative ABI.
`retroflux-sdk` adapts an `Emulator` to `retroflux_core::Session`.
The native Pulse test machine depends on the SDK alone.
`retroflux-test-host` composes the SDK, runtime and headless services for tests.
Neither the runtime nor platform services depend on the SDK.

With the shared ABI pinned, keep these two directions separate:

- `retroflux-libretro` loads existing compiled cores into the runtime.
- `retroflux-libretro-export` adapts SDK cores to standard C exports.
  A thin [cdylib wrapper](cores/pulse-libretro) exports the existing Pulse emulator
  with software video, stereo audio, joypad input, reset and loading with or
  without content. The exporter is independent of the frontend loader.
  Defer advanced export features such as save states and options to phase 7.

## 4. Shared contracts

The runtime needs a session abstraction for loading content, obtaining AV metadata, stepping a frame, resetting, and shutting down. Add memory and serialization operations as their use cases arrive. The libretro adapter translates C callbacks to native Rust operations. Illustrative host interfaces, not frozen signatures:

```rust
pub struct VideoFrame<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub pitch: usize,
    pub format: PixelFormat,
}

pub trait VideoSink {
    fn submit_frame(&mut self, frame: VideoFrame<'_>);
    fn repeat_frame(&mut self);
}

pub trait AudioSink {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize;
}

pub trait InputSource {
    fn poll(&mut self);
    fn state(&self, port: usize, control: Control) -> i16;
}
```

Contract requirements for the first implementation:

- A sink consumes borrowed data synchronously or copies it before returning. Pitch is in bytes. Audio counts are stereo frames, not scalar samples.
- `Control` preserves the device, index and control identity (for example, right stick X versus left stick X) without exposing C constants. Do not reduce all controls to joypad buttons.
- Provide a host notification path for geometry, aspect ratio, frame rate and sample rate changes during a frame. Apply accepted changes in order to presentation, pacing and resampling. Reject changes the host cannot support.
- Advertise `GET_CAN_DUPE` only when the active host can repeat the previous frame. Treat a null software-frame pointer as a duplicate only after negotiating that support.
- A headless host can record frames, capture samples and replay input using the same contracts as the interactive host.

## 5. Libretro integration

### ABI and loading

Generate and check in bindings for the required ABI surface from the pinned public header. Make regeneration and ABI layout verification explicit development tasks so routine builds need no LLVM/libclang. Load native `.dylib`, `.so` or `.dll` libraries for the host target. Resolve required exports, validate the API version, and report missing symbols and incompatible libraries clearly.

### Session lifecycle

1. Acquire the session slot, load the library, resolve exports and check the API version.
2. Install routing before calling `retro_set_environment`: the core can issue requests inside that setter. Register AV and input callbacks before initialization. For playback, register callbacks before querying system metadata as a compatibility precaution. The ABI requires the environment setter before `retro_init`, not before metadata inspection.
3. For playback, initialize and load content by path or from memory according to core requirements. The separate `info` path may query `retro_get_system_info` without initializing or loading content.
4. Query AV information after a successful load and run frames, honoring environment changes and shutdown requests.
5. Unload only successfully loaded content and deinitialize only initialized cores. Keep callback routing and response storage valid throughout teardown. Test partial startup and failed loads explicitly.

Initially retain the library until process exit and use a fresh process for each core run. Do not assume dropping a loader handle stops native threads or unloads a library. Verify the pinned loader's close behavior on each supported target before allowing in-process replacement.

### Phase 2 environment baseline

- Copy legacy option definitions during `SET_VARIABLES`, provide default values through `GET_VARIABLE`, and implement `GET_VARIABLE_UPDATE`. Support this during registration, not just after content loads. Defer option persistence, categories and newer option interfaces to phase 7.
- Start with the default `0RGB1555` software format. Handle `SET_PIXEL_FORMAT`, `GET_CAN_DUPE`, `SET_GEOMETRY` and `SET_SYSTEM_AV_INFO` according to host capabilities.
- Provide stable system and save directory responses. Exercise `SET_SUPPORT_NO_GAME`, `SET_PERFORMANCE_LEVEL`, `SHUTDOWN` and unsupported requests. Only accept content-free execution when negotiated.
- Test fallback when optional logging is unavailable. Add `GET_LOG_INTERFACE` only with an audited C variadic callback boundary; do not make it a scaffold dependency.

This baseline precedes the first real-core playback test. Add further commands based on documented requirements and compatibility evidence.

The adapter owns environment response storage, options, system/content/save paths, memory access and serialization at the ABI boundary. The runtime decides when and where to persist data. Never advertise a capability the host cannot honor. Return the documented unsupported response for unknown commands.

### Callback safety

Libretro callbacks generally lack a user context pointer. Start with **one active session per process** and an explicit owner thread. Reject a second session. Permit callbacks during registration, initialization, loading, frame execution and teardown, but guard against nested session operations. Reject unexpected off-thread callbacks before touching thread-bound state, signal failure safely and stop the session. Defer optional asynchronous interfaces until lifetime and synchronization requirements are covered.

Never hold exclusive Rust references across foreign calls that can reenter the same state. Contain unwinding panics at the FFI boundary. Mark the session failed, return callback-appropriate fallback values, and stop stepping once control returns to Rust. Never unwind through C. Validate sizes and keep core-provided buffers scoped to their valid lifetime. Keep library symbols, host response storage and routing alive for as long as the core may use them.

Cores execute native code in the frontend process. This is **not a sandbox**. Run only trusted cores; process isolation is a possible later feature.

## 6. Platform services and timing

### Video

Support software frames in `XRGB8888`, `RGB565` and `0RGB1555`, including padded rows, duplicate frames, runtime geometry changes and aspect ratio correction. Add integer scaling, windowed and fullscreen presentation. Hardware-rendered cores are a separate milestone: they require explicit graphics context and resource interoperability, not just a `wgpu` display surface.

### Audio

```text
core callback → sample buffer → resampler → bounded ring buffer → device callback
```

Accept single-sample and batch callbacks. Support core-native sample rates, configurable latency, explicit overflow and underrun behavior, and queue-depth feedback. No blocking or allocation in the device callback. Test without hardware using a simulated consumer.

### Input

```text
keyboard / gamepads → mappings → virtual ports and controls → core adapter
```

Separate physical devices from emulated controls. Support rebinding, multiple players and deterministic replay. Make input polling and snapshots testable independently of the native event loop.

### Runtime

The runtime owns the emulation clock. Do not run one emulated frame per window redraw. Coordinate core-reported timing, audio buffer occupancy and display presentation so a 59.94 Hz core can run on a 60, 120 or 144 Hz display. Test pacing with a controllable clock and simulated audio drift.

## 7. Compatibility and oracle testing

For emulator ports, [match the chosen configuration of a pinned upstream build](docs/design.md#match-the-oracle-first).
Record a [reproducible parity baseline](docs/diff.md#establish-port-parity) before
deliberately changing behavior. The RetroArch checks below concern frontend
compatibility, not the correctness of an emulated machine.

The [port verification proposal](docs/port-verification.md) describes how to
prepare a gameplay-based acceptance suite before implementation, starting
with a scripted Pulse run and a Game Boy playtester pilot.

### Phase 2: Native versus exported Pulse

Run the same bounded input script through native Pulse and through its exported `cdylib` loaded by Retroflux. Compare AV configuration, per-frame pixels and ordered stereo samples. Include direction changes, reset and a nonzero starting column. Run these checks headlessly without RetroArch.

Also build a separate diagnostic core as a Rust `cdylib` that depends on neither the SDK nor the exporter. Verify its ABI independently against the public header so shared binding mistakes do not pass unnoticed.

### Phase 3: RetroArch oracle

For each fixture (exported Pulse and the independent diagnostic core), run the **same binary** in RetroArch and Retroflux with identical scripted scenarios and equivalent configuration. Compare input responses, lifecycle ordering and other observations from the core, not RetroArch internals.

```text
                    fixture binary
                    /           \
               RetroArch      Retroflux
                   |              |
             observed trace  observed trace
                    \            /
                  normalized diff
```

Exercise initialization and teardown order, requests during registration, supported and unsupported environment commands, options, directories, content modes, pixel negotiation, duplicate frames, geometry changes, audio sample counts, input polling, serialization, failed loads and cleanup. Generate deterministic patterns and tones without external game content.

Drive a pinned RetroArch release through its public CLI with an isolated configuration and bounded scenarios. Store versioned scenarios, capture metadata, normalization rules and reviewed expected traces.

**Pass/fail rule:** each scenario defines required observable values and ordering, plus explicitly allowed differences. For example, after a successful load, require `retro_unload_game` before `retro_deinit`; after a failed load, require no unload. Permit differing absolute directory prefixes while checking directory roles and stability. An unmet assertion fails the scenario. A normalized trace diff is a review aid, not a byte-for-byte gate. Investigate unexplained differences before accepting a new baseline.

Separate assertions about what the core observes from headless sink tests of actual pixels and samples. Keep oracle capture and real-core demonstrations opt-in; ordinary checks use local fixtures and must run without RetroArch or third-party cores.

### Candidate real-core matrix

Use legally distributable homebrew or test content. Record exact core build, host target, content hash, required firmware, options, tested features and results. These are targets, not claims of support.

| Core | Coverage target |
| --- | --- |
| Nestopia | Basic software-rendered execution |
| Snes9x | Geometry changes and audio timing |
| [Gambatte](docs/compatibility.md#gambatte-game-boy-and-game-boy-color) | First real-core smoke test: metadata in phase 1, then handheld rendering and options |
| mGBA | Save memory and content loading |
| Genesis Plus GX | Multiple systems and controller configurations |
| Beetle PSX | More demanding content and system requirements |
| Hardware-rendered cores | Graphics context negotiation in a later milestone |

## 8. Tooling and developer workflow

Use a pinned stable Rust toolchain, edition 2024, and a Cargo workspace with shared dependency and lint policies. Introduce libraries only when their functionality is implemented.

| Area | Proposed choices |
| --- | --- |
| Loading | `libloading` |
| Graphics and windows | `wgpu`, `winit` |
| Audio and resampling | `cpal`, `rubato` |
| Gamepads | `gilrs` |
| CLI and configuration | `clap`, `serde`, `toml` |
| Diagnostics and errors | `tracing`, `thiserror` for libraries, `anyhow` at the application boundary |
| Benchmarks | `criterion` |

Prefer separate platform components over a mandatory SDL dependency. Keep the libretro dispatch implementation in-house. Revisit individual backend choices if compatibility or measurements warrant it.

Planned mise tasks, introduced as they become useful:

```sh
mise install
mise run build
mise run check
mise run test
mise run demo
mise run run -- --help
mise run lab -- --help
mise run test-core
mise run pulse:check
mise run gambatte:fetch  # opt-in, macOS ARM64
mise run gambatte:check  # verify and inspect the pinned build
mise run oracle:capture
mise run oracle:compare
mise run compatibility
mise run bindings:generate
mise run bindings:check
```

`check` covers formatting, Clippy with warnings denied, workspace compilation and tests. Regular checks must not depend on a graphical session, audio device, controller, external emulator, or ROM. Benchmark performance-sensitive paths as they arrive.

`mise run build` builds both executables. Neither forwards commands to the other.
With `target/debug` on `PATH`:

```sh
retroflux-lab suite bench --help
retroflux info --core target/compatibility/gambatte/gambatte_libretro.dylib
retroflux run --core snes9x_libretro.dylib game.sfc
retroflux run --core snes9x_libretro.dylib --headless --frames 600 game.sfc
```

## 9. Milestones and acceptance criteria

| Phase | Deliverable | Exit criteria |
| --- | --- | --- |
| 0. Scaffold | Workspace, boundaries, mise, docs, checks | Clean build and passing checks; CLI help and version work. |
| 0a. Native SDK | Emulator trait, native session, test host and Pulse | Run deterministic audio, video and input checks without a core library or devices. |
| 1. ABI | Pinned bindings, loader and inspection | Inspect a local fixture, diagnose incompatible libraries and verify Gambatte metadata separately (opt-in, no ROM required). |
| 2. Headless execution and basic export | Lifecycle, callbacks, default options, independent diagnostic core and Pulse `cdylib` | Match native and exported Pulse output in Retroflux and test startup and teardown failures headlessly. |
| 3. Oracle | Capture and compare traces for exported Pulse and the independent diagnostic core | Both fixtures pass scenario assertions against a pinned RetroArch release. |
| 4. Video | Window, software pixel conversion and GPU presentation | Display frames from real software-rendered cores using the phase 2 baseline. |
| 5. Input | Keyboard, gamepads and mappings | Control emulated content interactively. |
| 6. Audio and timing | Playback, resampling and pacing | Demonstrate synchronized real-time execution and bounded queue behavior. |
| 7. Compatibility | Persistent and modern options, save RAM, serialization quirks, states, advanced export features and broader environment support | Publish tested results for representative unmodified cores. |
| 8. Console SDK and diagnostics | Compatibility report, logging, timing, controller negotiation, RTC, dynamic software AV, richer native and exported options | Demonstrate controller and persistence behavior with fixtures and a [generated MBC3 test](docs/compatibility.md#phase-8-gambatte-cartridge-probe). |
| 9. First port | Native Gambatte library and thin exporter | Boot a generated cartridge, verify controller, RTC, RAM, snapshots, pixels and audio natively and through the ABI. |
| 10. Console playback | Runtime controls, configuration and durability | Verify pause, reset, slot hotkeys, remapping and periodic saves under stalls and failure. |
| 11. Extended compatibility | Firmware, additional cartridge peripherals and disc systems | Add each capability to the SDK and frontend with a real test case, not just a successful probe. |

### Phase 7 checklist

- [x] **7a — Save RAM.** Restore before stepping, commit atomically after teardown, and verify preservation across failures.
- [x] **7b — Save states.** Negotiate serialization quirks, verify identity and integrity, and exercise slots across headless and windowed launches.
- [x] **7c — Options.** Accept modern definitions and categories alongside legacy ones, validate overrides, persist per-core choices and test update notifications.
- [x] **7d — SDK parity.** Expose optional save RAM, serialization and options to native Rust cores and the C exporter. Test native and exported behavior against the same inputs.
- [x] **7e — Compatibility.** Expand beyond Gambatte with representative software-rendered cores. Record exact tested builds, capabilities and gaps; implement environment calls based on observed needs.

Keep hardware rendering, measured display synchronization, rewind/run-ahead,
netplay, a graphical library and shaders out of Phase 7.

### Console-first roadmap

1. **Gambatte (GB/GBC) first.** See the [port handoff](docs/gambatte.md).
   Use the port to learn where the SDK helps or gets in the way. Let real
   emulator requirements guide the next SDK changes.
2. **Close gaps from real cartridges.** Rumble needs device routing, strength,
   disconnect and stop behavior. Windowed play now honors fast-forward
   requests; verify timing on more real cores. For firmware and auxiliary files, design a native host
   service plus content overrides, extended game info and VFS lifetimes.
   Don't expose host paths by default or claim an unsupported callback.
   Preserve unknown IDs until the pinned public contract defines them.
3. **Everyday controls.** [Windowed playback](docs/cli.md#windowed-shortcuts)
   supports pause/frame advance, reset, fast-forward, mute, in-session slots,
   [battery checkpoints](docs/autosaves.md) and explicit global or per-game
   [profiles](docs/profiles.md). Follow up with per-core mappings and runtime
   option visibility updates.
4. **SDK and ABI follow-through.** Support port-type changes in native machines,
   richer logging and notifications, state sizes that change during play,
   memory maps, cheats, firmware, disk control, subsystems and multi-file
   content when backed by tests. The current per-load sizes are not arbitrary
   variable serialization. Instrumentation and memory maps alone are not an
   achievements implementation.
5. **Later, not prerequisites.** Hardware rendering, measured display sync,
   rewind/run-ahead, netplay, graphical library, shaders and achievements.
   Defer computer-style raw keyboard/text, mouse, MIDI and other specialty
   peripherals; prioritize controller-based consoles and handhelds.

## 10. Original phase 0 scope (completed)

Scaffold checklist:

- [x] Initialize Git and create the Cargo workspace with eight library crates and one executable.
- [x] Configure mise, the pinned Rust toolchain, root dependency policies, formatting, lints and standard check tasks.
- [x] Establish provisional shared contracts including input query identity and AV change notifications, minimal headless implementations and behavioral tests.
- [x] Create diagnostic core and oracle tooling skeletons, without external core or RetroArch dependencies.
- [x] Add a minimal CLI with working help and version output.
- [x] Document architecture, research provenance and compatibility tracking.
- [x] Run checks, review changes, re-verify any fixes and commit the verified baseline.

Do not implement the production loader, renderer, audio backend or other later milestones as part of scaffolding.
