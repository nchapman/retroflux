# Compatibility status

**Headless execution verified on macOS ARM64** with exported Pulse, an independent
diagnostic core and pinned binaries of Gambatte, Nestopia, Mesen2 and Snes9x. The [candidate matrix](../PLAN.md#candidate-real-core-matrix)
is a list of targets, not a support claim.

## Host, SDK and export coverage

A feature in the **host** lets Retroflux use it with a third-party core. For
our own cores, the **SDK** must expose it to Rust emulators, and the **exporter**
must translate it for libretro frontends such as RetroArch. A host check
alone proves neither. This is a code inventory, not a conformance audit or
an assertion that every frontend offers the same controls.

| Capability | [Libretro host](../crates/retroflux-libretro/src/loader/session.rs) | [Native SDK](../crates/retroflux-sdk/src/lib.rs) | [Libretro export](../crates/retroflux-libretro-export/src/lib.rs) |
|---|---|---|---|
| Content and firmware | Memory and full-path loading, system directory | Content, path and firmware hooks | Loads content and resolves declared firmware |
| Options and input | Legacy, v1/v2 options and controller choices | Option metadata, input descriptors and joypad subclasses | Negotiates option version and publishes controller metadata |
| Runtime AV changes, frame repeats and rumble | Routes to capable sinks | [Frame hooks](../crates/retroflux-sdk/src/frame.rs) | [Frontend callbacks](../crates/retroflux-libretro-export/src/ffi/callbacks.rs) |
| Save RAM, RTC and states | Persistence and restore | Memory and serialization hooks | Memory and state entry points |
| Messages and logging | Console messages and logging | Frame messages | Basic messages; firmware diagnostics use frontend logging or stderr |
| Disc switching and metadata | Legacy and extended control, optional labels and paths | No shared drive API | Neither callback table registered |
| Performance interface, performance level and achievement declaration | Provides callbacks and records hints | No shared hooks | Not exposed |
| Throttle, execution phase and target sample rate | Answers from host state when available | No shared queries | Not queried |
| Subsystem loading | Unsupported | No shared hook | `retro_load_game_special` returns false |
| Cheats | No host controls | No shared hook | Entry points are no-ops |

For the next SDK/export audit, check the [pinned ABI](clean-room.md#libretro-api-1),
compare native and exported behavior on the same fixture, then record which
cases also ran against RetroArch. [Pulse parity](#phase-7d-sdk-and-export-parity)
only covers the paths it exercises. Prioritize gaps with a core that needs them.

### Standard disk control for PSX

**Open SDK/export gap.** The PSX port already handles M3U playlists, disc
changes and drive state across saves. Its `retroflux_psx_disc` option sends
commands; the last command is not the current drive state. RetroArch's disk
menu cannot use that option as a callback table. Our host's [disc support](../crates/retroflux-libretro/src/loader/disc.rs)
works in the opposite direction.

- [ ] Add an optional SDK drive API for image count, selected index and tray
  state. Keep eject, select and close separate so a game can run with the
  tray open. Distinguish an open tray from a closed, empty one. Use the
  [ABI's zero-based indices and no-image convention](../crates/retroflux-libretro-sys/libretro.h#L7281-L7342),
  not the PSX option's one-based numbering.
- [ ] In `retro_init`, [query the interface version](../crates/retroflux-libretro-sys/libretro.h#L2050-L2082).
  Register `SET_DISK_CONTROL_EXT_INTERFACE` for v1 or later, otherwise
  `SET_DISK_CONTROL_INTERFACE`. Supply the [five switching callbacks](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L124-L144)
  and optional labels and paths. Defer playlist editing and initial-image restore.
- [ ] Exercise a synthetic two-disc core natively, through our loader and in
  RetroArch. Check an open-tray frame, selection while ejected, rejection
  while closed, empty close, disc 2 and state restore. Test legacy fallback
  separately: [RetroArch 1.22.2 reports v1](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2194-L2224).
- [ ] Update the PSX dependency pin and wire the port to the shared API.
  Verify a swap through the standard menu without using the command option.
  [Native menu wiring](../crates/retroflux-native/src/playback/transport.rs)
  is a separate step; exporting callbacks doesn't enable it.

## Optional libretro features by decision difficulty

For the **host**, the question is how confidently we can choose behavior,
not how small the patch would be. Protect user data and memory safety first,
then follow the pinned ABI, observed RetroArch behavior, upstream source and
finally local preferences. A successful query need not mean a device, path
or service exists. See [known differences from RetroArch](retroarch-differences.md)
for reasons and when to revisit them, and [source evidence](clean-room.md#optional-host-queries)
for the pinned comparisons.

### 1. Answerable from the ABI and existing state — implemented

| Capability | What a core or host can rely on |
|---|---|
| Core assets, playlist and file browser start directories | Queries with a valid output slot succeed with a null path. No new directories are created; the core chooses a fallback. |
| Performance | Monotonic timers, detected CPU features on x86 and AArch64, core-owned counters and a quiet log hook. The session exposes the core's advisory performance level. |
| Throttle and execution phase | Report applied pacing: normal, paused/stepping, capped or unlimited fast-forward, or unblocked. Runs are retained, not speculative or rollback corrections. |
| Target sample rate | Live playback reports the last negotiated device rate across mute, fast-forward and manual steps. No target before setup, in headless runs or during desktop input recording/replay. Never substitute the core's source rate. |
| Extended disc metadata | Hosts can request an existing image's optional label or path without switching discs or opening the path. |
| Achievement declaration | Record the core's explicit yes/no separately from no declaration. This does not enable an achievements service. |

### 2. Clear intent, missing integration or policy

- **Rotation, keyboard events and on-screen messages:** coordinate display
  orientation with pointer mapping, key transitions with shortcuts and focus,
  and message priority and duration with the existing menu. Keyboard polling
  and console messages are already separate capabilities.
- **Refresh rate, audio latency and device power:** obtain the actual display
  target, negotiate queue changes and read device status. A game's FPS is
  not a monitor measurement. Unknown values should stay unavailable.
- **Disc editing and initial selection, subsystem loading, localization and
  more archive formats:** decide how to persist selections, identify multi-file
  saves, select language fallbacks and handle ambiguous content.
- **Software framebuffer and memory maps:** specify buffer ownership, access
  flags, invalidation and address translation before exposing borrowed memory.

### 3. Requires a trust, lifecycle or product decision

- **VFS and writable paths:** decide which locations, writes, renames and
  deletes are permitted. A path returned by a core is not authorization.
- **JIT, shared hardware contexts and asynchronous audio:** verify platform
  privileges, thread ownership and teardown before advertising support.
- **Sensors, microphone, camera, MIDI, location and LEDs:** choose device
  backends, permissions and recording behavior.
- **Achievements, networking, rollback and runahead:** decide service and
  identity boundaries, replay guarantees and how to isolate speculative
  state and side effects.

## Linux x86-64 playback

On CachyOS (Linux 7.3.9, GNOME Wayland, Intel Lunar Lake graphics, Mesa
26.3.2, PipeWire 1.6.12), `mise run check`, `mise run pulse:check` and
`mise run saves:check` passed. Both window backends passed GPU readback,
windowed Pulse and diagnostic runs, recording/replay, battery and state
round trips, and [zero-gain audio output](#phase-6-audio-and-timing).
To check each backend on a desktop offering both:

```sh
# Native Wayland
env -u DISPLAY mise run video:check
env -u DISPLAY mise run audio:check
# X11 via XWayland
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET mise run video:check
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET mise run audio:check
```

The two GPU readback tests now run serially. Running them concurrently in
one process repeatedly crashed inside `vkEnumerateInstanceExtensionProperties`
with Vulkan loader 1.4.370. The player opens a single instance.

### OpenGL Core on macOS

The desktop player and Lab can host libretro OpenGL Core requests through
4.1 on Macs with a compatible CGL renderer. Frames use CPU readback, even
in a window. This does not add Vulkan, GLES or legacy OpenGL support.
The [synthetic core](../tests/test-core/src/hardware.rs) exercises headless
readback, orientation, repeats, context teardown, comparison in two Lab
workers and rejection of 4.3. The [buildbot survey](#macos-arm64-buildbot-survey)
predates this backend. It is not a current Flycast compatibility result.

## Flycast on Linux

The signed Linux x86-64 Flycast build `fbe185a` loaded Crazy Taxi 2 (USA)
from CHD using its built-in REIOS, without an external Dreamcast BIOS.
On Intel Mesa 26.3.2 it used OpenGL 4.6 Core and reported 640×480 at
59.83 Hz with 44.1 kHz audio. In a virtual Mutter/XWayland session the
game showed a controller and a new VMU with 200 free blocks in A1.
Quitting, reopening and switching to Gambatte worked in the same window.
A Vulkan 1.4 run also showed the A1 screen. See
[provenance](clean-room.md#linux-hardware-playback).

Flycast sent a burst of digital silence before several roughly 100 ms
steps with no new image or sound. With the bounded reserve alone, 420-step
runs had two queue underruns on GL and one on Vulkan. After leaving silent
opening steps out of the queue, two 420-step runs per API had zero underruns,
drops or device xruns at the same 32 ms target. Pressure waits took 0–2 ms
total. The slow loading steps remain: removing the audio waits exposed more
clock resyncs (nine rather than six or seven).

In separate 3,600-step runs with the scanline shader and zero gain, both
APIs had zero queue underruns, drops, device xruns and frame readbacks.
Ten steps exceeded the native ~16.7 ms budget in each run, the last at
step 11 on GL and 10 on Vulkan. In the last 600 steps the p99 owner work
time was 4.63 ms on GL and 4.55 ms on Vulkan; p99 start lateness was under
0.24 ms on both. These are local observations with neutral input, not
measurements of GPU time or tests of gameplay, physical input or in-game saves.

The offscreen [Linux GL path](architecture.md) requires EGL 1.5 with
`EGL_MESA_platform_surfaceless` and desktop GL 3.3 or newer, even headless.
Linux and macOS support libretro Vulkan with a graphics/compute queue.
On macOS, [MoltenVK](cli.md#video-output) runs the core's GPU work on Metal;
the frontend reads the finished frames back into its ordinary display path.
Linux desktop and Lab also accept GLES 2.0, 3.0, 3.1 and 3.2 with
surfaceless Mesa EGL and a GLES pbuffer. These frames use CPU readback,
not the Wayland or external-FD fast paths. Desktop GL compatibility
profiles and GLES on macOS aren't supported. The
[handheld host](handheld.md#trusted-libretro-core) requires a working
share group for GLES. Automatic selection on Linux prefers desktop GL Core,
then Vulkan, then the highest verified GLES tag.
For Linux [GPU transfer](architecture.md#hardware-transfer-and-effects)
the display must use Vulkan 1.1+ with external memory and semaphore FD
extensions on the same device and driver as the core. GL also requires the
corresponding EXT memory object and semaphore extensions, including FD import,
and a renderable linear RGBA8 image. Otherwise offscreen rendering uses CPU readback.
Standalone Wayland playback first tries [same-device composition](cli.md#video-output).
Native GL needs desktop EGL 1.5, Wayland EGL and an opaque RGB8 window
config supporting interval zero. Native Vulkan needs a single
graphics/compute/presentation queue, KHR swapchain and sampled 2D RGBA8
or BGRA8 UNORM/sRGB views. Neither direct path needs external FDs.

To check context lifetime, colors, orientation and repeats without a game,
run the GPU tests **serially**. The second command requires sharing support
on the default device and a Wayland desktop for the native lifecycle test;
see also the [benchmark](hardware-bench.md).

```sh
mise exec -- cargo test --locked -p retroflux --test diagnostic -- --ignored --exact offscreen_gl
mise exec -- cargo test --locked -p retroflux-libretro --features gpu -- --ignored --test-threads=1
```

### Release observations

Frontend and exported Pulse at `9a62457`, no content or firmware, default
options, zero gain, 48 kHz output and a 32 ms queue target. Pulse `.so`
SHA-256: `7339d598c247ea0147cdee11e53cb37bdef40e5055dfcea1669bb68c8e046541`.

- Three windowed runs per backend each produced 600 core frames and 480,000
  stereo frames with zero timing resyncs, queue underruns or device xruns.
  Display counts ranged from 67 to 599. Window visibility wasn't controlled;
  the [latest-frame handoff](#display-independent-playback) can skip pictures.
  These counts don't establish smooth presentation.
- After a 30-step warm-up, 600-step fullscreen runs reported 598 display
  presents on Wayland and 602 on XWayland, with no audio drops, underruns,
  device xruns or timing resyncs. Redraws can present a frame more than once.
- **Cold audio startup:** two of the six windowed runs reported 5,086 dropped stereo
  frames each. In separate 30-step probes with all PipeWire sinks initially
  suspended, the player reported 3,502 drops on Wayland and 4,366 on XWayland.
  Immediate repeats reported zero. The device check verifies callback activity,
  not gap-free startup. No listening or end-to-end latency test was performed.
- In a separate virtual Mutter session, targeted X11 key events exercised
  pause, resume, step, slot selection, reset confirmation, mute and exit.
  Window title and geometry changes confirmed feedback, resizing and fullscreen
  transitions. This didn't test a physical keyboard, controller, standalone
  Xorg session or third-party Linux core.

To repeat the fullscreen run, use the same `env` prefix as above to select a
backend. For the startup probe, omit `--fullscreen --integer-scale` and use
`--frames 30` first with the output suspended, then immediately again.

```sh
mise exec -- cargo build --locked --release -p retroflux -p retroflux-pulse-libretro
target/release/retroflux run --core target/release/libretroflux_pulse_libretro.so \
  --volume 0 --frames 600 --fullscreen --integer-scale
```

## macOS ARM64 buildbot survey

The [per-attempt results](libretro-macos-arm64.csv) cover all 250 core
archives in a December 2026 snapshot of the [official nightly directory](https://buildbot.libretro.com/nightly/apple/osx/arm64/latest/),
including game engines, utilities and multiple variants of some emulators.
The directory changes; identify binaries by the extracted dylib SHA-256, not
just the core name. This is a measurement, **not a trust list**.

| Best observed result per core | Cores |
|---|---:|
| 120 headless steps with content and video, default save handling | 80 |
| Same, only with `--no-save-ram` | 7 |
| 120 steps with video only on a content-free launch | 41 |
| Needs content; no suitable sample tested | 55 |
| Load rejected, including missing assets or firmware | 24 |
| Hardware renderer request rejected during unsuccessful load | 8 |
| Terminated by signal | 14 |
| Core requested shutdown | 2 |
| Timeout | 1 |
| Unnegotiated repeat after a real frame (DOSBox) | 1 |
| Missing linked dependency | 4 |
| Signature verification failed; not executed | 13 |

These buckets count each core once. A successful run takes precedence;
otherwise the sample attempt supersedes the no-content attempt. The CSV keeps
both, including failures. `video` and `no-save` require exit 0, 120 completed
steps and at least one video presentation. No-content screens, synthetic
loops and error screens can produce frames. This is **not** a test of gameplay,
correct pixels or sound, persistence across launches, or interactive rendering.

### Method and limitations

- macOS 27.0.1, ARM64 release build. Downloaded the `*_libretro.dylib.zip`
  entries over HTTPS, extracted only the named dylib, checked architecture
  and ran `codesign --verify --strict`. These checks do not prove provenance.
  `armsx2`, `cemu`, `citra` and `rpcs3` referenced absent build-machine
  libraries. The other 233 verified binaries returned metadata.
- Each command ran in a fresh restricted process with private temporary
  storage, no network access, a 12-second timeout and bounded file writes.
  Sandbox restrictions can affect results. A signal is an observed process
  exit, not attribution to a particular implementation. Retroflux itself
  does **not** isolate native code.
- With a trusted binary, the equivalent CLI commands are `retroflux info
  --core CORE` and `retroflux run --core CORE --headless --frames 120
  --compatibility-report [CONTENT]`. Most runs used defaults. `no-save`
  retries disabled persistence after an oversized or changing memory region.
  Don't use that flag if you need to retain progress.
- Inputs included authorized local GB, GBA, NES and SNES files, small original
  hardware probes and [buildbot samples](https://buildbot.libretro.com/assets/cores/).
  `demo` hashes identify the downloaded asset or package before extraction.
  Other content hashes identify the raw file. No sample files are distributed.
- The survey exposed startup ordering issues in Mesen, Mesen-S and RustyNES,
  zero audio rates in 2048, Galaksija and The Powder Toy, and empty startup
  video updates in MAME, HBMAME and PCEE2. These now complete 120 steps.
  `superbroswar` also starts using its empty `.game` marker. See the
  [playback contract](architecture.md#playback) for the general fixes.

## Gambatte (Game Boy and Game Boy Color)

Gambatte is the first real-core target for the phase 1 `info` command. On macOS
ARM64, run `mise run gambatte:fetch` to download the [official nightly](https://buildbot.libretro.com/nightly/apple/osx/arm64/latest/gambatte_libretro.dylib.zip)
to `target/compatibility/gambatte/gambatte_libretro.dylib`. The task reuses a
matching local copy and caches it under `.retroflux/cores/<sha256>/` outside
Cargo’s build tree. Run the fetch task once **before** cleaning `target/` to
preserve an existing build. After a clean it restores the cached core before
trying the network. Both cached copies and downloads must pass the same SHA-256,
architecture and signature checks. The task never executes the core. `mise run check`
tests the installer with local text fixtures, not native libraries.

The original standalone probe using the [public header](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro.h)
queried `retro_api_version` and `retro_get_system_info` without initialization
or content. Retroflux's `info` command matched all of these observations
on that build. The current `info` test checks the December 19 build below.
To repeat the check, run `mise run gambatte:check`. It
runs the fetch and hash check first, then executes native code in a fresh
CLI process. No ROM or firmware is needed.

| Field | Observed value |
| --- | --- |
| Buildbot nightly | 2026-12-19, macOS ARM64 |
| Extracted dylib SHA-256 | `fd398a8f88e35a5bc6a0e1067c4650e69dfbeeb0baf7a7b08ae0de07bb14cdb1` |
| Name and version | `Gambatte` / `v0.5.0-netlink c0d68b5` |
| API version | `1` |
| Extensions | `gb\|gbc\|dmg` |
| `need_fullpath` / `block_extract` | `false` / `false` |

The [upstream revision](https://github.com/libretro/gambatte-libretro/commit/c0d68b5558324305da54bd5d1a31af66c4b0bf5a)
updates translations since `c29be25`. The historical compatibility survey
and separately built trace adapter still identify their original builds.

The nightly URL moves. If the hash changes, the task fails without replacing
the local file. To recover the pinned build, place a trusted backup of the
extracted `.dylib` in the cache directory printed by the task and rerun it.
Do not change a gameplay pin to accommodate a newer download.
To adopt a new build, review the artifact from the official
server separately, verify its provenance and metadata, then update both the
[fetch script](../tools/fetch-core.sh) pin and this table. The signature is ad hoc, not proof of publisher
identity. Gameplay testing requires a separate, legally distributable test ROM.

### Headless smoke test

In Phase 2, Retroflux 0.1.0 ran the pinned build with four local single-game
Game Boy ZIPs, default legacy options, no firmware and neutral inputs. Each
fresh process completed 600 steps and 600 video presentations at 160×144,
about 59.73 fps and 32,768 Hz, receiving over 329,000 stereo frames. Rumble
was unavailable. These were execution checks, not pixel-accuracy comparisons
or tests of save persistence. No content is included. To repeat with your own
lawful test file, run `mise run gambatte:check` and follow the [CLI example](cli.md#inspect-a-core).

### Windowed smoke test

On macOS ARM64 the same pinned build completed 300 windowed steps with one
local Game Boy ZIP, `--integer-scale`, neutral inputs and no firmware. It
submitted 300 frames at 160×144 and 164,757 stereo frames. This checks the
windowed path, not game controls, audio playback or game-specific pixel accuracy.

## Phase 2: Local checks

- `mise run pulse:check` builds the [Pulse cdylib](../cores/pulse-libretro) and
  [compares](../apps/retroflux/tests/pulse.rs) AV settings, every frame and ordered
  stereo samples with native Pulse, including direction changes and a reset.
- `mise exec -- cargo test --locked -p retroflux --test diagnostic` builds the
  [independent Rust core](../tests/test-core) with handwritten ABI declarations,
  no SDK, exporter or generated bindings. A [C host](../tests/test-core/smoke.c)
  checks the exports against the pinned header. The [scenarios](../apps/retroflux/tests/diagnostic.rs)
  run in fresh processes and check callback results, startup failures, shutdown,
  malformed buffers, callback thread and panic handling, and teardown order.

- `mise exec -- cargo test --locked -p retroflux --test observations` checks
  [diagnostic traces](../apps/retroflux/tests/observations.rs) across fresh
  CLI processes, including ZIP content in memory and full-path modes.

These run during `mise run check` without external downloads or RetroArch once
Cargo dependencies are available. The C host requires a C11 compiler (`CC`,
default `cc` or `cl` in an MSVC developer shell). It also acts as a limited
frontend: early metadata inspection, missing or relocated directory strings,
unsupported options, partial audio consumption, and declined AV changes and
shutdown. It checks that reset and state restoration affect subsequent output.

### Diagnostic scenarios and traces

Use **only** the following `RETROFLUX_SCENARIO` values with an external frontend.
Each selects the [observation code](../tests/test-core/src/observe.rs) in the
same diagnostic binary. Use one synchronous session per process.

| Scenario | Content | Expected load |
| --- | --- | --- |
| `observe` (default) | None | Accept if the frontend supports no-content execution |
| `observe-memory` | Nonempty `.diag` file | Accept memory buffer |
| `observe-path` | Same `.diag` file | Accept full path |
| `observe-reject` | None | Return false; no unload |

All other scenarios are **Retroflux-only**. This includes assertion-based
regressions like `play`, `memory`, `path` and `xrgb`, startup and teardown
probes, and deliberate faults such as malformed pitches, off-thread calls,
unnegotiated repeats and host panics. They may abort the process. The strict
fixtures also write local directory names when tracing is enabled.

Example local capture on macOS (use the platform library suffix elsewhere):

```sh
mise run build
out=$(mktemp -d target/diagnostic.XXXXXX)
RETROFLUX_SCENARIO=observe RETROFLUX_TRACE="$PWD/$out/events" \
  target/debug/retroflux run --headless --frames 4 \
  --core target/debug/libretroflux_test_core.dylib \
  --system-dir "$out/system" --save-dir "$out/save"
```

Use a fresh, writable trace path for each process. Version 1 appends one UTF-8
line per event: an event name followed by zero or more space-separated
`key=value` fields. Line order is significant; registration and metadata
queries can precede the `scenario` event. Directory values are `null` or
zero-based IDs assigned to distinct byte strings in order of first appearance,
not paths or pointer addresses. Compare role, availability and stability
within a run, not numeric IDs across frontends. An `accepted` field records
the callback return; ignore output fields on rejection. Audio counts are
stereo frames, video pitch is in bytes, and input coordinates are ABI numbers.

The fixture requests RGB565 (fallback 0RGB1555), polls once per frame, queries
analog and joypad input and submits two stereo frames. Frame 1 attempts a
negotiated duplicate; frame 2 requests geometry and AV changes, then shutdown.
Always impose a separate frame budget: shutdown may be declined. In these
scenarios the loaded core can save and restore a four-byte little-endian
frame counter (0–3). Restoring forces a fresh video submission. The C host
exercises these exports independently of Retroflux's save-state slots.

## Phase 3: RetroArch oracle

All [six v1 scenarios](../tests/compatibility/README.md) passed on macOS ARM64.
This is an opt-in check of two fixtures against one release, **not** a general
compatibility claim. No RetroArch installation, source or instrumentation is used.

```sh
mise run oracle:capture  # downloads and executes the pinned release
mise run oracle:compare  # checks the latest complete capture, without launching it
```

`mise run oracle:fetch` alone stages the [official universal Metal DMG](https://buildbot.libretro.com/stable/1.22.2/apple/osx/universal/RetroArch_Metal.dmg)
(about 222 MiB) under `target/oracle`. The [fetch script](../tools/oracle/fetch.sh)
checks the image before mounting it read-only, copies the app locally and
verifies its executable hash, architecture and code signature. A cached bundle
must pass verification too. A pin mismatch fails without replacing the app.

| Reference | Verified value |
| --- | --- |
| `--version` | `1.22.2 (Git 69a4f0ea) Nov 20 2025` |
| Signing identity | Developer ID Application: Daniel De Matteis (`UK699V5ZS8`) |
| DMG SHA-256 | `81b79121ba26d539064ae13b4d0419a120c3d165afbe656cf5f5412b15fdb434` |
| Universal executable SHA-256 | `ed90b54434a2899de0ddbfed59f335255fb462c8691bd970a1a761ebb5656d65` |

The [runner](../tools/oracle/src/main.rs) builds the diagnostic and exported
Pulse once in a separate target directory. Pulse tracing is compiled only with
its `oracle` feature. Both frontends use the same copies for every scenario.
Each process gets an empty inherited environment, private home, config, temp,
system, save and state directories and a 20-second deadline. The reference
uses public `--config`, `-L` and `--max-frames` options with a [null-driver
configuration](../tests/compatibility/retroarch.cfg); Retroflux uses `run
--headless --frames`. This isolates settings, not native code or OS services.

The capture ID in `target/oracle/latest` is updated only after all runs finish.
Each `target/oracle/<id>/` contains a manifest, copies of the local builds,
versions, per-run config, generated inputs, exit codes, logs and fixture events.
Comparison verifies these builds, inputs, settings, statuses and event hashes
before evaluating the [scenario rules and reviewed differences](../tests/compatibility/README.md).
Keep those local directories private. Delete old captures to reclaim space.
`mise exec -- cargo test --locked -p retroflux-oracle` tests the checker and
watchdog offline. Use `mise run pulse:check` separately for pixel and sample parity.

### Paired core playback

On macOS ARM64, use an original conformance cartridge and a trusted release
library with save states. This runs native code and opens four windows with
muted audio. Leave the keyboard alone during the check. For example, from
this checkout, after building a sibling NES port:

```sh
mkdir -p target/fixtures
cargo run --manifest-path ../retroflux-nes/Cargo.toml --locked --release \
  --example conformance -- "$PWD/target/fixtures/probe.nes"
mise run oracle:playback -- ../retroflux-nes/target/release/libretroflux_nes_libretro.dylib \
  target/fixtures/probe.nes
```

The [runner](../tools/oracle/src/playback.rs) uses the same library and
fixture in both hosts. Each saves, exits, then loads its own state in a new
process. It requests 120 frames per run. Retroflux reports an exact frame
count. RetroArch's limit isn't proof of an equal number of core calls:
the runner checks its Metal and CoreAudio startup, nonzero reported runtime,
auto-state file, save/load messages, errors and early shutdown instead.
This is a smoke test, not pixel, sample or input parity. Inspect audio queue
statistics separately; the NES probe intentionally produces silence.

The printed capture directory under `target/oracle` contains hashes and
`playback/{retroflux,retroarch}/{save,load}.{stdout,stderr}`. It does not
replace the latest v1 capture. Keep the directory private.

**On a failure**, inspect both logs even if only one host failed. Compare
the same core, settings and fixture, then run the independent diagnostic
and SDK Pulse controls with `oracle:capture` and `oracle:compare`. Check
callback order, negotiated geometry and timing before blaming either host.
For example, a viewport change via a full AV reset can prompt nested
frontend registrations in RetroArch that Retroflux doesn't issue. Conversely,
long runs with null drivers have stalled even with the independent diagnostic
on macOS; keep those controls separate from windowed verification.

## Phase 4: Windowed video

`mise run video:check` requires a desktop session and GPU. It reads back a
known pattern from linear and sRGB render targets to check channel values,
orientation, nearest scaling and black bars. Then it opens local Pulse and
diagnostic windows in separate processes. Pulse stops at the step budget;
the diagnostic changes geometry and timing, repeats a frame, then requests
shutdown. No external content or RetroArch is needed. Ordinary `mise run check`
tests conversion, viewport calculations and pacing without opening a window.

## Phase 5: Controls

The offline [input tests](../crates/retroflux-input/src/live.rs) check port and
axis identity, polling, focus changes, release and replay. The [desktop binding
tests](../apps/retroflux/src/controls/tests.rs) check defaults and CLI overrides.
An [integration test](../apps/retroflux/tests/physical.rs) sends mapped keys and
simulated pad samples through the exported Pulse core and checks the returned pixels.
To check a physical device, run [Pulse in a window](cli.md#controls).
Hold Z or the bottom face button to reverse the bar, then release, switch focus
or unplug the pad. Check that the bar resumes moving right when no other source
holds B. Use the D-pad for Game Boy directions.

Two local 900-step runs of the pinned Gambatte build on macOS ARM64 used the
same Game Boy ZIP. Both produced matching frame hashes at step 600. Injecting a
mapped Enter press (Start) for steps 601–610 changed the frame by step 606;
the neutral run's frame stayed unchanged at steps 606, 661 and 900. This
exercises the mapping and real core callbacks, not OS key delivery or a physical
controller. No third-party content or captured frames are included.

## Phase 6: Audio and timing

`mise run check` includes [stereo signal and alias rejection tests](../crates/retroflux-audio/src/resample.rs),
[simulated output](../crates/retroflux-audio/src/device/tests.rs) and an
[hour of simulated time](../crates/retroflux-runtime/src/drift.rs) per core
cadence (59.7275, 59.94 and 50 Hz). The long runs model frame counts, scheduling
jitter, variable callback sizes and device drift without doing DSP. They verify
bounded occupancy, mean correction and native step deadlines. The short tests
exercise actual conversion, clipping, mode changes, overflow and re-priming.
A [closed-loop simulation](../crates/retroflux-audio/src/sound/tests.rs) drives the
same host, converter and callback as windowed playback, with a fast device
clock, an in-step sample-rate change, a stall and eventual device loss.
`mise run audio:bench` measures release-mode stereo throughput without a device.

`mise run audio:check` opens a window and plays 180 steps of exported Pulse
at zero gain. It checks the source budget and that a real device callback
consumed converted frames. It does not verify analog output or measure
end-to-end latency. For a listening check, run Pulse at low volume with
stereo speakers or headphones. Expect a steady 480 Hz square wave. The
channels have opposite polarity, so Pulse cancels on a mono downmix.

On macOS ARM64 a 44.1 kHz output played both Pulse (48 kHz, 600 steps,
25% gain, 64 ms target) and the pinned Gambatte core (32,768 Hz, 900 steps,
20% gain, 32 ms target). Both were audible and reported zero queue underruns,
drops and device xruns. Three 1,800-step release Gambatte runs at 32, 48 and
64 ms also had zero underruns. An earlier 3,600-step debug run at 32 ms saw
four queue underruns and two clock resyncs, with 68 ms worst lateness.
These are local observations, not a latency guarantee.

## Display-independent playback

The [blocked-display test](../apps/retroflux/src/windowed/tests.rs) holds the
first Pulse upload while the playback worker consumes a focus change and
completes the remaining steps and audio submissions. The
[handoff tests](../crates/retroflux-video/src/software/channel/tests.rs)
also cover skipped frames, geometry-only updates and pixel storage reuse.
Run `cargo test --locked -p retroflux-video --no-default-features` to test
without a GPU backend and `mise run video:bench` for conversion and handoff
throughput. `mise run video:check` exercises real window completion and an
error on the first core step, including teardown.

A separate macOS ARM64 probe held the first frame inside the native draw
handler until the worker finished 180 native Pulse steps. During the 2.995 s
blocked draw, Pulse produced 144,000 source stereo frames. The 44.1 kHz device
at zero gain consumed 130,560 converted frames with zero underruns, drops or
device xruns. A release run of the pinned Gambatte build completed 1,800 steps
and 1,796 presents with no resyncs or audio underruns. Neither measurement
implies that a blocked UI can process keyboard events during a draw.

## Phase 7a: Save RAM

The [CLI tests](../apps/retroflux/tests/saves.rs) use a diagnostic four-byte
region and separate processes to verify load before the first step, saving
on budget completion or shutdown, ZIP identity, opt-out, and preservation
after step, size and teardown failures. `mise run video:check` also repeats
the round trip through the windowed host. The [storage tests](../crates/retroflux-runtime/src/save/tests.rs)
exercise competing writers, external edits and invalid destinations.

On macOS ARM64, the pinned Gambatte build exposed 8,192 bytes of save RAM
for one local game. Two 300-step release runs in a temporary save directory
left byte-identical saves. In a separate probe, a marker inserted into a
disposable save survived one step in a fresh process. This checks transfer,
not the game's own save menu, RTC or long-term progress.

On Linux x86-64, the signed Arch `libretro-mgba` package
`20261208.102528.g0756cfb071bf-1` reported `mGBA` / `0.11-makepkg-10130-0756cfb07`
(core SHA-256 `f43e06979efb8e6fca2caf62cd950efca95079ec7d57fc862cc242051ba5689c`).
With default options, empty system directory and eight local GBA ZIPs, every
run started with a 128 KiB save region. After 240 steps with neutral input,
`--compatibility-report` showed 512, 8192, 32768, 65536 or 131072 bytes.
The [frontend](architecture.md#save-ram) wrote 128 KiB files and a fresh
process restored them and reported the same detected sizes. Two of the eight
files changed on the second boot. These are startup and transfer probes, not
verification of in-game progress. The diagnostic regression test separately
checks preservation of previously saved bytes outside the detected region.

## Phase 7b: Save states

[Slot integration tests](../apps/retroflux/tests/states.rs) resume the diagnostic
frame counter across processes, branch to another slot, and check the resulting
shutdown step and audio count. They also cover rejected transfers, size changes,
and single-session restrictions. Only the `observe*` scenarios are for the
external oracle. `mise run video:check` checks cross-mode restoration.

On macOS ARM64 with the pinned Gambatte build, one local game, neutral input
and `--no-save-ram`, the state after 300 steps, a fresh process restore and
300 further steps was byte-identical to the state after 600 uninterrupted steps.
Each file was 18,814 bytes including the header. The two runs differed by one
source stereo frame in aggregate; the state comparison does not imply identical
audio across restarts or general determinism.

## Phase 7c: Core options

The [CLI tests](../apps/retroflux/tests/options.rs) trace legacy, v1 and v2
selections at registration, initialization and playback. They check persistent
overrides, reset, malformed settings, core-driven changes and notification
consumption. The `options-*` fixtures are Retroflux-only.

With the pinned Gambatte library and a local game on macOS ARM64,
`--set-option gambatte_audio_resampler=cc` changed the core-reported source
rate from 32,768 to 65,536 Hz. A fresh process retained 65,536 Hz and
`--reset-options` restored 32,768 Hz. All four 60-step runs reported the same
native frame rate. This tests a core setting, not a change to the output device.

## Phase 7d: SDK and export parity

`mise run pulse:check` compares native and exported Pulse with the same input
script, including a stride change between frames, capture, restore, and battery
counter wraparound. A separate CLI test starts three fresh processes with a
one-byte content file: stride 2 produces a snapshot at column 11, and restoring
it advances to 13 while the battery records all six frames across sessions.
The independent diagnostic library and C ABI checks remain separate.

## Phase 7e: Nestopia and Snes9x

Run `mise run compatibility` on macOS ARM64. This **downloads and executes
native code**. It checks Gambatte metadata, then runs the [counter tests](../apps/retroflux/tests/compatibility.rs)
in fresh Retroflux CLI processes. No user content, firmware, window or audio
device is needed. Normal workspace tests skip external binaries.

The [fetch script](../tools/fetch-core.sh) checks the extracted SHA-256,
architecture and ad hoc signature even for cached copies. These unmodified
[official nightlies](https://buildbot.libretro.com/nightly/apple/osx/arm64/latest/)
were dated 2026-12-15. If a nightly changes, follow the review procedure above;
do not simply accept the new digest.

| API 1 build | Extracted dylib SHA-256 | Generated content SHA-256 |
| --- | --- | --- |
| Nestopia `2.0.0 d071ee0` | `337260e23ec6b19485e3a0ba9d1f4d502a37b76ce29b0b3f7ca79a18707a9342` | `d2a89b06156fd9a1e6a304123ed10bd5b9d87da8eb1cc169f9b952017c2a6385` |
| Snes9x `1.63 af870e0` | `f8176c8eb3df1a3bf7a537413e16f13d812227af4bfc8107f7868e427330293a` | `ae0e22e6bdec2bdceb52e336bbf33c1412d9752ed8fd299919bb56753ebc7e40` |

Retroflux 0.1.0, headless with neutral input. The original iNES and LoROM
programs increment a boot byte in battery RAM and copy a volatile vblank
counter into the next byte. Each test selects one option, saves slot 0 after
40 steps, verifies the persisted choice, boots again for 10 steps without
a state, then restores slot 0 for 60 more steps. Both cores produced one
presentation per step at about 60.099 fps and exposed 8 KiB of save RAM.

| Selection (other defaults unchanged) | Reported geometry | Source audio (stereo frames per run) | First two save bytes, decimal |
| --- | --- | --- | --- |
| `nestopia_blargg_ntsc_filter=disabled` | 256×224 | 48,000 Hz (31,883 / 7,922 / 47,921) | 1,39 → 2,9 → 1,99 |
| `snes9x_overscan=auto` | 256×224 → 256×239 | 32,040 Hz (21,249 / 5,256 / 31,485) | 97,39 → 98,9 → 97,99 |

Both snapshots restored the older battery contents, not just CPU state.
Snes9x started with byte 96 and reported the taller mode after the program
enabled overscan at vblank 64. Nestopia's default composite filter instead
reported 602×224. With default options Nestopia wrote a 21,822-byte snapshot
while a fresh launch reported 21,831 bytes. The [header](../crates/retroflux-libretro-sys/libretro.h#L10017)
allows shrinking capture sizes; the [regression test](../apps/retroflux/tests/states.rs)
checks restoration at the saved length without a per-core exception.

These probes check execution and the frontend's AV and storage contracts, not
pixel accuracy, audible output, controller behavior, arbitrary cartridges or
deterministic replay. No additional environment calls were required for these
programs. The other candidate cores remain unverified.

### Additional local ZIP smoke test

With the same pinned cores on macOS ARM64, a release build ran 15 private ZIPs
per system (five each labeled USA, Japan and Europe). Each used defaults,
neutral input, no firmware and temporary storage. All 45 completed 300 steps,
restored in a new process for another 300 and separately ran 600 uninterrupted
steps from clean storage. Every run produced audio and video. Two Snes9x cases
presented 601 frames in 600 steps: presentation count is not a step clock.

Comparing final state files in that pass, 15/15 Gambatte, 0/15 Nestopia and
14/15 Snes9x pairs matched byte for byte. The differing Snes9x case matched on
retest and also varied between two uninterrupted runs. These are opaque byte
comparisons, not evidence of correct or incorrect gameplay. This is supplemental
coverage, not a reproducible fixture: only the generated programs above have
published content hashes.

## Phase 8: Gambatte cartridge probe

`mise run compatibility` also runs the [generated Game Boy program](../apps/retroflux/tests/compatibility.rs)
against the [pinned Gambatte build](#gambatte-game-boy-and-game-boy-color).
The original 32 KiB MBC3 cartridge has a blank logo area and requires no boot
ROM. SHA-256: `092c82823a255268a492c4228e25afaada4b8adcec44cb2d48871b491715e912`.
This tests the unmodified library, not a native emulator port.

Retroflux 0.1.0, macOS ARM64, headless, neutral input, default options,
isolated save directory. The first four RAM bytes are the boot counter,
vblank counter, RTC marker read at boot and neutral button bits (decimal).

| Fresh process | Stereo frames | RAM bytes |
| --- | ---: | --- |
| 40 steps, save slot 0 | 21,910 | 0, 39, 0, 15 |
| 10 steps, battery files only | 5,452 | 1, 9, 128, 15 |
| 60 steps from slot 0 | 32,918 | 0, 99, 0, 15 |

The second boot reads a marker from the emulated clock registers. Removing
only the RTC file in a control run changed that marker from 128 to 0. This
doesn't assert exact wall-clock bytes or long-term timekeeping. The first run's
`--compatibility-report` showed 8,192 bytes of RAM, 8 RTC bytes, 26,934 bytes
of state, 160×144 RGB565 at ~59.7275 fps, 32,768 Hz, 40 polls and 40 joypad
masks. The core registered 32 options and 12 control labels, but no alternate
controller types.

In that 0.1.0 run, requests returning false included rumble, VFS, memory maps,
achievements (the [declaration](#optional-libretro-features-by-decision-difficulty) is now accepted),
fast-forward override and an unknown experimental command (`0x1006d` in this
build). These didn't prevent the test from completing. Don't infer the
unknown command's meaning from its number. The [roadmap](../PLAN.md#console-first-roadmap)
tracks the remaining work.

## MesenCE (NES)

`mise run compatibility` verifies the official Apple Silicon `mesen2` nightly
(SHA-256 `8bab1981853e9049b128414949a847158744ccfda609406f45b421c0fedfa60f`)
and runs the [same synthetic NROM cartridge](../apps/retroflux/tests/compatibility.rs)
as Nestopia. With `mesen_region=NTSC`, it produced 256×239 video and
44,100 Hz stereo. Battery bytes progressed from `1,39` after 40 steps to
`2,9` on a fresh boot, then `1,99` after restoring the snapshot and stepping
60 times. This covers headless playback and persistence, not other systems
or the legacy `mesen` core.

The [libretro wrapper](https://github.com/libretro/MesenCE/blob/10c91ddd0785f371f36c6e287a95ce8563ad6670/Libretro/libretro.cpp#L3285-L3313)
reports `Mesen2 2.0.0` even in the MesenCE 2.2.1 source tree. It exports an
NES work RAM pointer but returns zero for its length and registers an empty
memory map. Lab correctly blocks `--compare system` on the stock nightly.
Never infer a buffer length from the console name.

For strict NES RAM comparisons only, review the [local wrapper patch](../tools/mesen2-nes-ram.patch)
and build a separate core from the Retroflux root (macOS ARM64, Apple Clang):

```sh
src=target/mesen-probe/MesenCE
git clone https://github.com/libretro/MesenCE.git "$src"
git -C "$src" checkout --detach 10c91ddd0785f371f36c6e287a95ce8563ad6670
git -C "$src" apply "$PWD/tools/mesen2-nes-ram.patch"
make -C "$src" -f Makefile.libretro -j8
core="$PWD/$src/mesen2_libretro.dylib"
shasum -a 256 "$core"
```

The patch returns the registered size only when the exported pointer matches
that allocation. Pass this trusted build explicitly, not in place of the
pinned nightly. On the synthetic cartridge, two processes using the patched
build matched for 1,200 steps on `video,audio,av,system,save`. Stock versus
patched matched for 1,200 steps on `video,audio,av,save` only; that comparison
cannot establish work RAM parity. Neither result tests an independent NES port.

## Recording a result

Include host OS and architecture, frontend version and configuration, core build
and hash, scenario or lawful content hash, required firmware, options, frame
budget, expected assertions, deviations and observed result. Keep raw local
artifacts under `target/`. Never commit proprietary ROMs, firmware, or personal
paths. Run only trusted native binaries; the frontend is not a sandbox.
