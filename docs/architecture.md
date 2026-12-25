# Architecture

[Desktop playback](../apps/retroflux/src/main.rs), [Android](android.md) and [Retroflux Handheld](handheld.md)
run one Rust application with different window and playback adapters. [Lab](../apps/retroflux-lab/src/main.rs) runs independently to compare
runs and analyze traces.
The native SDK is a library path into the same session contract, not a second
plugin ABI. See the [roadmap](../PLAN.md) for planned work and the
[Mesen research note](mesen.md) for open SDK and Lab design questions.

For public API examples and host responsibilities, see [Build your own frontend](frontends.md).

## Workspace boundaries

The [Cargo workspace](../Cargo.toml) uses Rust 2024, shared dependencies and
lint policy, and a checked-in lockfile. The table lists the shared libraries;
applications, SDK cores, fixtures and tools are described below.

| Library | Responsibility |
| --- | --- |
| [retroflux-core](../crates/retroflux-core/src/lib.rs) | Dependency-free session, host, AV, control and optional persistence contracts |
| [retroflux-runtime](../crates/retroflux-runtime/src/lib.rs) | Bounded stepping, AV history, pacing, drift control, save files, slots and option storage |
| [retroflux-player](../crates/retroflux-player/src/lib.rs) | Caller-driven real-time session stepping, pause, frame advance, deadlines, timing and publication |
| [retroflux-libretro-sys](../crates/retroflux-libretro-sys/src/lib.rs) | Pinned public header and checked-in ABI declarations |
| [retroflux-libretro](../crates/retroflux-libretro/src/lib.rs) | Dynamic loading, content preparation, environment, callback routing and `LibretroSession` |
| [retroflux-state](state-codecs.md) | Optional fixed-width state codecs |
| [retroflux-time](time.md) | Clock conversion and external inputs |
| [retroflux-signal](signal.md) | Emulator-side level integration |
| [retroflux-dsp](dsp.md) | Fixed-point audio arithmetic, Q16 low-pass filtering and bounded stereo staging |
| [retroflux-sdk](../crates/retroflux-sdk/src/lib.rs) | Safe `Emulator` API and `NativeSession` |
| [retroflux-graphics](../crates/retroflux-graphics/src/lib.rs) | Optional GL Core, GLES and Vulkan context and frame bindings for [direct renderers](sdk-video.md) |
| [retroflux-libretro-export](../crates/retroflux-libretro-export/src/lib.rs) | SDK-to-C bridge and `export_core!` macro, independent of the loader |
| [retroflux-test-host](../crates/retroflux-test-host/src/lib.rs) | Bounded native SDK harness with scripted input and capture |
| [retroflux-video](../crates/retroflux-video/src/lib.rs) | Capture, software conversion, latest-frame exchange and optional GPU presentation |
| [retroflux-audio](../crates/retroflux-audio/src/lib.rs) | Stereo capture, streaming resampling, bounded queue and device output |
| [retroflux-input](../crates/retroflux-input/src/lib.rs) | Physical gamepads, bindings, polled snapshots and scripted input |
| [retroflux-library](library.md) | Read-only, on-demand folder discovery, emulator hints and game labels; no UI or player dependency |
| [retroflux-browser](../crates/retroflux-browser/src/lib.rs) | Asynchronous library navigation, local history, favorites and artwork without a UI or player |
| [retroflux-ui](ui.md) | Scalable controller-first elements, virtual lists, activation and optional GPU drawing; no window or core dependency |
| [retroflux-frontend](../crates/retroflux-frontend/src/lib.rs) | Application, library, in-game UI, input policy, settings and GPU drawing |
| [retroflux-native](../crates/retroflux-native/src/lib.rs) | Playback backend for compiled-in SDK cores, including native option metadata, audio and save handling |
| [retroflux-window](../crates/retroflux-window/src/lib.rs) | `winit` event loop, native window, redraw notifications and controls; no core dependency |
| [retroflux-recording](../crates/retroflux-recording/src/lib.rs) | Shared [`.rfr` format](recordings.md), controller `Frame`, recording and replay |
| [retroflux-trace](../crates/retroflux-trace/src/lib.rs) | [Ordered hardware, mapping and coverage events](timelines.md) and [SM83 instruction and CPU bus traces](traces.md) |
| [retroflux-compare](../crates/retroflux-compare/src/lib.rs) | [Native differential tests](native-comparison.md) and shared Lab output normalization |
| [retroflux-seek](../crates/retroflux-seek/src/lib.rs) | [Verified diagnostic seeks](seeking.md) in a native recording |

`retroflux_core::Session` describes an **already initialized** machine. Its
only operation is `step(&mut Host)`. Loading, reset and teardown are adapter
operations. `SaveRam`, `Rtc` and `SaveState` are separate capabilities. A
`Host` borrows four services for a synchronous call: video, audio, input and
AV configuration. They don't expose C pointers, native handles or GPU types.
The runtime can drive either session without knowing the adapter or devices.

## Graphical application

The [desktop](../apps/retroflux/src/launcher/host.rs),
[Android](../apps/retroflux-android/src/activity.rs) and
[handheld](../apps/retroflux-handheld/src/lib.rs) wrappers host
[`Application<B>`](../crates/retroflux-frontend/src/application.rs).
Wrappers translate OS events, supply storage and a playback backend, own the
window and presenter, and schedule draws. They don't build widgets or choose
which screens to draw. Put new screens, menu actions and settings in
`retroflux-frontend`. Pass `Platform` at startup for intentional differences
such as shortcut help. Derive available core options and disc controls from
the session snapshot, not from the OS.

Screens pass layouts, video and effects to a host-owned
[`Presentation`](../crates/retroflux-frontend/src/ui/graphics.rs). Desktop
and Android use `WgpuDisplay`; Handheld uses [GLES 2](../apps/retroflux-handheld/src/display.rs)
or [software RGB565](../apps/retroflux-handheld/src/miyoo/display.rs).
All three renderers consume the same [prepared quads and glyph atlases](../crates/retroflux-ui/src/render.rs).

A launch hands the selected library entry to the backend. When connected,
the backend exposes [`GameScreen`](../crates/retroflux-frontend/src/game.rs)
and implements `Control` to exchange commands and owned status snapshots with
its worker. Standalone desktop playback uses that same screen without the
library. Only the worker touches the live session. The frontend keeps the
last frame while paused and restores software pixels if a replacement GPU
surface has no cached image. No emulator step is needed to redraw the menu.
On completion, the application joins the backend and clears the old image
before returning to the same library selection.

## Applications and workers

- **`retroflux`** owns `ui`, `info`, `audio-devices` and `run`, including headless
  and windowed playback, profiles, persistence and input recording/replay.
  The [launcher](library.md#launch-games) keeps its navigation state, window,
  GPU surface and controller backend. Each game gets a new
  [windowed worker](#windowed-playback) thread in the same process.
  Native Pulse and the SDK are test
  dependencies, not built-in playback choices.
- **`retroflux-android`** hosts the [Android app](android.md). NativeActivity
  owns the window and event loop. A worker drives the selected native SDK core (Pulse or Retroflux GB),
  samples the latest pad state and wakes the activity on frame publication.
- **`retroflux-handheld`** runs on [Linux handhelds](handheld.md), directly or
  as a LessUI Tool on the Brick or Miyoo Mini. On the Brick and RG40XX V,
  SDL2 supplies the
  event loop, joystick events and GLES context. It shares Android’s native SDK
  worker. An [opt-in Libretro path](handheld.md#trusted-libretro-core) runs on that
  same playback loop with a separate EGL context. The window owns the shared
  textures; the frame channel leases the newest complete image through redraws.
  The [Mini host](miyoo-mini.md) uses SDL 1.2 keyboard events, a software
  surface and an audio callback with the same native worker. The `handheld`
  and `miyoo` features keep both SDL versions out of ordinary workspace builds.
- **`retroflux-lab`** owns [diff](diff.md), [suite](suites.md),
  [playtest](playtest.md), `trace`, `diff-trace`, `inspect-trace`, `investigate`,
  [timeline](timelines.md), [coverage](execution-coverage.md) and [minimize](minimize.md). It
  uses the recording and trace libraries without the desktop runtime, window,
  gamepad or audio stack. On Unix it also uses the loader, core contracts
  and software video via the shared comparison crate.

For core comparisons, Lab starts **its own executable** as a hidden
[`diff-worker`](../apps/retroflux-lab/src/diff/peer.rs) per core, even when
both sides use the same library. Suite comparisons and playtest use this path
as well. Playtest keeps preview checkpoints out of the live run and verifies
recordings independently from power-on. [Benchmark and profiling trials](suites.md#benchmark-a-frozen-route)
use a separate [`bench-worker`](../apps/retroflux-lab/src/diff/suite/bench/worker.rs)
so timing can be measured inside the worker. Both protocols use Unix socket
pairs. This isolates native globals and loader lifetimes, **not** permissions.

`trace` instead runs a trusted external adapter executable. `diff-trace`,
`inspect-trace` and [investigate](traces.md#investigate-a-divergence) read files offline. [Case investigation](investigate.md) can instead replay a
frozen case and call explicitly trusted capture adapters. Neither normal playback nor an exported
core needs an instruction tracing hook.

## Native Rust cores

See [authoring patterns](authoring-patterns.md) for independent building blocks,
conformance checks, component discovery and a runnable native example.

[InspectMemory](../crates/retroflux-sdk/src/memory.rs) is an optional native
capability, not a requirement of `Emulator` or a libretro extension.
`NativeSession` forwards it for machines that implement it. From a logical
address (space, byte address), `resolve` identifies a `Location` (region,
physical byte offset); `peek` inspects that storage without a bus transaction.
Re-resolve after a bank change. Existing `system_ram` and `video_ram` exports
remain independent. Use the [GB probe](../tools/gb-inspect/main.rs) as a small
example of resolving aliases and refusing unknown addresses.

[Pulse](../cores/pulse/src/lib.rs) depends only on the SDK in production.
The same `Emulator` implementation takes two paths:

- **Native:** `NativeSession<E>` adapts the machine to `Session`. The
  [test host](../crates/retroflux-test-host/src/lib.rs), a dev-dependency of
  Pulse, wires it to the runtime and headless video, audio and input services.
  `mise run demo` takes this path without loading a library.
- **Export:** the [Pulse wrapper](../cores/pulse-libretro/src/lib.rs) is a
  dedicated `cdylib`. One `export_core!(retroflux_pulse::Pulse, Rgb565)`
  invocation supplies all 25 C symbols. The exporter uses the SDK, core
  contracts and raw ABI, not the loader or runtime. Any compatible frontend
  can load the result, including Retroflux through `retroflux-libretro`.

The [SDK](../CORE_SDK.md) accepts bytes or explicitly supported no-content
loads. It polls once per frame and lends the machine a `FrameContext` for
input, video, stereo audio and AV changes. Native and exported cores
can opt into options, battery RAM, RTC, snapshots and system/video RAM views.
For [hardware video](sdk-video.md) the host owns the graphics device and
a renderer instance per generation. A core records direct GL Core, GLES or Vulkan
commands; the SDK manages selection and frame publication, not drawing.
The offscreen provider reuses the loader's device code without loading a C core.
Storage sizes are fixed for a load. The exporter exposes stable battery and
RTC buffers until unload, but refreshes copies of the observation views on
data queries. Those views are not saves. The host chooses persistence policy.

## Feature selection and platforms

- The [video crate](../crates/retroflux-video/Cargo.toml) defaults to `gpu`
  (`wgpu`, `pollster` and [frame transport](../crates/retroflux-gpu/src/lib.rs)). The workspace dependency disables defaults;
  [playback](../apps/retroflux/Cargo.toml) explicitly enables `gpu`.
  [Lab](../apps/retroflux-lab/Cargo.toml) and the test host need only software
  video. Build them separately to omit GPU dependencies: Cargo can unify
  features across packages in a workspace build. `--headless` selects a run
  mode, not a different frontend build. Headless tests don't open devices,
  but the desktop binary still compiles both backends.
- The workspace disables default features on audio and input. The application
  enables `retroflux-audio/device` (CPAL) and `retroflux-input/gamepads`
  (gilrs). Audio `simulation` provides playback against a simulated clock even
  without CPAL. Building the test host alone requires neither device backend.
- The [Pulse wrapper's `oracle` feature](../cores/pulse-libretro/Cargo.toml)
  forwards to the exporter to record ABI events for paired frontend tests.
  It is off by default and unrelated to instruction tracing.
- **Tested scope:** the [pinned real-core and RetroArch results](compatibility.md)
  are for macOS ARM64. [Linux x86-64 playback checks](compatibility.md#linux-x86-64-playback)
  use local fixtures, not those third-party cores. Windows remains a
  portability target. Libraries must match
  the host ABI (`.dylib`, `.so` or `.dll`). See [build prerequisites](../README.md#quick-start).
- **Unix only:** `diff`, `suite` (including benchmarks), `playtest` and both
  hidden workers are compiled under `cfg(unix)`. The three trace commands
  aren't Unix-gated; actual capture also needs an adapter for the host.
  The documented [Gambatte adapter build](traces.md#capture-a-reference) is
  for macOS. The pinned core fetches and RetroArch capture target macOS ARM64.

## Fixtures and tools

[Development tasks](../mise.toml) separate offline checks from optional
hardware, third-party and provenance work:

- `mise run check` runs offline documentation checks, formatting, Clippy
  with warnings denied, locked
  workspace build and tests, and the exporter test with `oracle` enabled.
  No RetroArch, commercial content or live devices are required. `pulse:check`
  compares native and loaded Pulse AV settings, pixels and ordered samples
  under the same input, including reset. Equality checks the bridge, not
  the correctness of a shared machine implementation.
- To run the [coverage gate](../.github/workflows/coverage.yml) locally,
  install `llvm-tools-preview` for the pinned
  toolchain (`rustup component add llvm-tools-preview`) and `cargo-llvm-cov`
  (tested with 0.9.1). Run `mise run coverage` for routine tests or
  `mise run coverage:devices` to run them and then add GPU, window and audio
  checks. Both require **90% routine production line coverage** across the
  workspace before any device runs. The gate uses exact counts, not rounded
  percentages or individual package scores. CI runs on macOS ARM64; other
  targets can compile different platform-specific paths.
  Don't run the tasks concurrently: each clears workspace coverage
  artifacts first. Neither runs external cores, benchmarks or RetroArch.
  [The runner](../tools/coverage.py) writes `html/index.html` and `coverage.lcov`
  under `target/coverage/routine/` and, with devices, `target/coverage/combined/`.
  The terminal summary counts instrumented Rust lines under package `src/`
  directories, excluding generated bindings, fixtures and conventional inline
  test modules. Raw LLVM reports can include inline tests. Line hits don't
  measure branch coverage or prove correctness.
- The [diagnostic `cdylib`](../tests/test-core) uses handwritten ABI declarations,
  **not** the SDK, exporter or generated bindings. A [C11 host](../tests/test-core/smoke.c)
  checks it against the pinned header. [Local scenarios](compatibility.md#phase-2-local-checks)
  cover registration, failure, callback safety and teardown in fresh processes.
- [Binding tools](../tools/bindings.sh) regenerate declarations and check drift
  and C layout (`bindings:generate`, `bindings:check`). Follow the [provenance log](clean-room.md);
  routine builds need no bindgen or libclang. The loader still builds a C11 log shim.
- [Oracle tools](../tools/oracle) run each fixture binary unchanged under both
  Retroflux and pinned RetroArch (`oracle:capture`, `oracle:compare`). The
  [versioned scenarios](../tests/compatibility/README.md) check each frontend
  against required observations and ordering, allowing reviewed differences
  such as absolute directory prefixes. An unmet assertion fails even if both
  sides agree. Raw trace equality isn't the gate. Review unexplained differences
  before updating baselines; test actual pixels and samples separately.
- [Core fetches](../tools/fetch-core.sh) support opt-in `gambatte:check` and
  `compatibility` probes. [Gambatte trace tools](../tools/gambatte-trace)
  build a separate local adapter from pinned sibling source (`gambatte:trace`).
  `video:check` and `audio:check` need real devices; `video:bench` and
  `audio:bench` exercise software paths without them.

## Core inspection

The CLI treats an explicit `--core` path as permission to execute a trusted
native library. For `ui`, `--emulators DIR` explicitly trusts native cores in
that directory, not paths from the ROM tree. This is not a sandbox. The [loader](../crates/retroflux-libretro/src/loader.rs)
requests eager, local binding on Unix (`RTLD_NOW | RTLD_LOCAL`) so missing
imports can fail at load rather than during playback. It resolves all 25 exports,
checks the API version and copies static system info without installing callbacks
or invoking `retro_init`. Validation cannot prove that native signatures or
pointers are sound.

The header asks for statically allocated system info. The loader resets one
static output slot per query and immediately copies the result. Only the owner
thread can query it. The core must fill it synchronously without retaining the
pointer, reentering inspection or unwinding across the C boundary.

The handle stays on its opening thread. Only one handle can be live in the
process. An OS load failure releases the slot. A successful OS load retains
the mapping until exit, even if validation fails: native hooks may outlive the
handle. Owned metadata doesn't borrow core memory.

`LibretroCore::open` reserves the process for a single load. The launcher
opts into `open_reusable` instead. It reuses one mapping per canonical path
and allows sequential sessions, never concurrent ones. The modes cannot be
mixed. Reusable cores must coexist, tolerate initialization on successive
threads and release session resources at deinit, including after a failed
load. The loader cannot reclaim a core's leaked allocations or isolate a
native crash. The [reuse test](../apps/retroflux/tests/reusable.rs) checks
switching, teardown and clean state across repeated loads.
Keep in-process loader tests in separate integration test binaries, as in the
[lifetime test](../apps/retroflux/tests/loader_lifetime.rs).

## Playback

[`LibretroCore::start`](../crates/retroflux-libretro/src/loader/session.rs)
installs routing before `retro_set_environment`, which can itself issue
requests. Playback queries metadata first, registers the environment, calls
`retro_init`, then installs video, audio and input callbacks before loading
content. This accommodates cores that allocate callback storage during init.
An absent library version displays as `unknown`; invalid UTF-8 is still an
error. After loading, the host receives initial AV settings. Only a successful load is paired with unload; every completed init is paired with
deinit, including on failure. Explicit `close` routes callbacks to the host
and reports teardown errors. Drop still services environment requests and
cleans up, but has no borrowed AV or input services.

Each synchronous call installs a [thread-local route](../crates/retroflux-libretro/src/loader/callbacks.rs)
to the current host and environment. A callback removes that route while
borrowing it. Nested or off-thread calls through this route get fallback values and signal a
terminal error without touching the host. Unwinding host panics are caught
inside the callback boundary, not after returning through C. The loader does
not support asynchronous playback callbacks. A small
[C11 shim](../crates/retroflux-libretro/src/loader/log.c) implements variadic
logging with a 4,095-byte text limit, without borrowing session state.
Unless `RETROFLUX_CORE_DEBUG=1` is set when the core requests its log
callback, debug logs are discarded before formatting.
Legacy and extended messages also use stderr, not a timed graphical overlay.
Output from trusted cores can contain paths, game names or other private text.

`--compatibility-report` enables [per-session counters](../crates/retroflux-libretro/src/loader/report.rs)
through teardown, even after a rejected load. It records both outcomes for at
most 256 distinct command IDs, preserving experimental bits and counting excess
requests. It doesn't issue extra probes, include payloads or infer support
from false returns. A size appears only if queried. Failures before session
creation (e.g. a missing library) have no callback report.

When registered, buffer status and frame time run on the owner thread before
each step. Headless runs use the supplied reference interval; realtime runs
use it on the first frame, on manual steps and after resuming or leaving
fast-forward. Otherwise they report elapsed microseconds. Buffer occupancy is the percentage
of the device queue's capacity, not the latency target. Below one emulation
period while draining, flag a likely underrun. Muted and headless runs signal
an inactive device but still count submitted source samples. A zero sample
rate denotes video-only output. The windowed adapter skips conversion during
silent intervals and can resume when a positive rate is negotiated.

A null video update during a step before the first image is skipped, not
counted as a presentation. Reset and state restore start a new image history.
Repeating a submitted image still requires negotiation and a capable sink.

The [environment](../crates/retroflux-libretro/src/loader/environment.rs)
keeps directory and option strings valid through deinit.
Software frames default to 0RGB1555; RGB565 and XRGB8888 are negotiated.
Software duplicate frames require explicit negotiation and host repeat support.

The [offscreen GL loader](../crates/retroflux-libretro/src/loader/hardware.rs)
handles desktop OpenGL Core requests during content load. Linux uses EGL 1.5
with Mesa's surfaceless platform and a GL 3.3 or newer context.
[macOS](../crates/retroflux-libretro/src/loader/hardware/macos.rs) uses an
offscreen CGL 4.1 Core context with no window or AppKit dependency. Each core
call binds the session context on the owner thread and releases it on return.
On macOS this restores any previously current context. After AV configuration the frontend allocates a framebuffer at the
maximum geometry and clears its attachments before calling the core's context
reset. Larger maxima require a new session. Context destruction precedes unload.
Desktop readback temporarily overrides core pixel packing, including Apple byte
strides and Mesa row inversion when available. Only one of the driver and the
host reverses rows for bottom-left sources.

On Linux the [GLES worker](../crates/retroflux-libretro/src/loader/hardware/gles.rs)
uses a pbuffer. Desktop and Lab read the active rectangle as RGBA bytes
and convert it to native XRGB8888. The handheld instead shares four texture
slots with the window. A frame lease pins a slot until the last user lets go;
producer and consumer finish GPU work before handoff. A paused native save
reads the retained texture, not the composited window. See the
[GLES contract and upstream references](sdk-gles-plan.md).

The [Vulkan backend](../crates/retroflux-libretro/src/loader/vulkan.rs)
supports v1/v2 device negotiation and render interface v5 on Linux and macOS.
On macOS the host negotiates portability extensions for MoltenVK and uses
the synchronous readback path, not Linux external FDs or Wayland surfaces. The core and
display have separate logical devices. The frontend owns the negotiated
instance and device; the interface and worker handle stay stable through
cleanup. A queue lock serializes core and frontend submits. GPU output rotates
three command pools and fences. Before publishing the next sync index, the
frontend waits for any previous submission at **that index**, including on
duplicates. Reset, restore, target replacement and teardown drain outstanding
transfers. CPU readback still waits for the current submission. If a fence
wait fails, the backend checks for device loss or queue completion before
returning an error. If even the fallback queue wait and fence status cannot
establish safe retirement, the process aborts rather than freeing live GPU
resources. Only supported 8-bit color views on the same queue family are
accepted. Legacy device dispatch adds requested Linux FD extensions or the mandatory
Vulkan portability subset during creation if a v1 core omits those names.

Hardware negotiation enables repeats on capable sinks, since Flycast sends
null frames without asking `GET_CAN_DUPE` first. Headless hosts and unsupported
sharing configurations use native XRGB8888 readback, flipping bottom-left
images. Worker rumble uses [atomic per-motor slots](../crates/retroflux-libretro/src/loader/rumble.rs),
not the owner thread's borrowed callback route. Workers return false because
delivery cannot be confirmed synchronously. The owner drains the latest values;
[Performance callbacks](../crates/retroflux-libretro/src/loader/perf.rs)
use only process-wide clocks, CPU features and caller-owned counters.
They need no host route. Ordinary off-thread callbacks remain errors.

Geometry and timing changes are applied synchronously to the current host.
`SET_GEOMETRY` cannot increase the existing maximum dimensions. Retroflux
returns false for invalid or rejected changes and retains the old settings.

## Core options

The [adapter](../crates/retroflux-libretro/src/loader/options.rs) copies legacy,
v1 and v2 definitions and returns API version 2. International sets use the
US definitions. The session exposes choices, labels, descriptions, categories
and visibility to other frontends. `set_option` and core `SET_VARIABLE`
requests validate choices. After a change, `GET_VARIABLE_UPDATE` remains true
until `GET_VARIABLE`, not merely until the next poll. Replacing or clearing
definitions (including a null registration) resets pending notifications,
not stored preferences or previously returned strings. Changes queue a
visibility refresh after the next successful `retro_run` returns. Menu edits
can request it immediately without stepping. If the visibility callback
changes another option, the next frame handles it instead of recursing.
Reads inside that callback do not consume the game's update.
Only owned snapshots of the settings cross to the display.

The [CLI](../apps/retroflux/src/options.rs) loads preferences before callback
registration. Precedence is explicit `--set-option`, saved choice, then declared
default. Stale saved choices fall back to defaults; invalid explicit choices
stop the run before stepping. `--list-options` loads content to include any
game-specific definitions, then closes without opening devices or updating
persistence. It shows all keys, including hidden ones.

[OptionFile](../crates/retroflux-runtime/src/options.rs) stores UTF-8 string
pairs in a TOML file under `--save-dir`. Its filename hashes the canonical
library path, available before registration without a second metadata call.
Moving the library starts a fresh profile. Updates use sibling locking,
conflict detection and atomic replacement. Untouched defaults aren't pinned.

[Game menu preferences](../crates/retroflux-frontend/src/settings/preferences.rs) use a separate
sibling file per emulator. Game overrides are keyed by the absolute content
path, without another ROM read. One atomic save covers both scopes. Menu
options layer over the CLI preference file before registration; explicit
`--set-option` wins. Restoring menu defaults returns to that CLI baseline.
Ordinary runs without `--game-menu` ignore the menu file.
Save states don't capture frontend preferences; use compatible settings when
restoring a slot.

## Content

[Content preparation](../crates/retroflux-libretro/src/content.rs) supplies
owned bytes or a path according to `need_fullpath`. During `retro_set_environment`,
`SET_CONTENT_INFO_OVERRIDE` can override this choice and request persistent
bytes per advertised extension. The first match wins, ignoring ASCII case.
During `retro_load_game`, `GET_GAME_INFO_EXT` exposes the selected file's
directory, stem, lowercase extension and buffer lifetime. A full-path core that
advertises `game` may use an empty `.game` file to locate adjacent assets.
This exception does not apply to in-memory loads or ZIP members.
A ZIP is passed unchanged if
the core advertises ZIP support or sets `block_extract`. Otherwise exactly one
file must match a listed extension, ignoring case. Memory cores get the decoded
bytes and an `archive#member` path. The extended descriptor also identifies
the archive and member separately and uses the archive stem as the name.
Path-only cores get a temporary file removed
after teardown. The temporary name preserves the extension, not the basename.
This is single-file loading: no companion files, disc sets or persistent files
beside the extracted content. Unsafe paths, symlinks and ambiguous matches are
rejected. Omitting content requires `SET_SUPPORT_NO_GAME`.

Files read into memory, archives opened for extraction and decoded members
are limited to 256 MiB each. Direct path-only files are not subject to the
memory limit. Use trusted local files that remain unchanged during loading.
Before the ZIP library builds its index, Retroflux checks the directory layout,
counts physical entries (up to 4,096), and limits the encoded central directory
to 8 MiB. These are input limits, not a process memory quota. Extraction requires
a single-disk ZIP32 directory ending at its footer. Ordinary archive comments
and ZIP64 member sizes within the limits work; ZIP64 directory footers, trailing
garbage and ambiguous end signatures in comments are unsupported.

## One headless run

The [frontend](../apps/retroflux/src/main.rs) steps `LibretroSession` directly.
It counts video submissions and stereo frames, keeps AV history and supplies
neutral scripted input or a recording frame for each step. Recording runs use isolated
persistence. The [SDK test host](../crates/retroflux-test-host/src/lib.rs) uses
`run_steps` with recorders instead of counters. Both paths run without pacing
and stop at the budget, shutdown or first error. Never resume stepping after
shutdown or failure.

Frame data is borrowed only for the call. The recorder owns a copy, including
row spacing (pitch is in bytes). The libretro bridge copies only initialized
pixel bytes, zeroing gaps between rows. Audio counts are stereo frames. AV
history accepts complete, valid configurations in order; rejection leaves it intact.
Audio and AV history grow with the run and are intended for bounded tests,
not real-time playback.

## Save RAM

The optional [`SaveRam`](../crates/retroflux-core/src/lib.rs) contract copies
bytes synchronously. The [libretro adapter](../crates/retroflux-libretro/src/loader/session.rs)
queries `RETRO_MEMORY_SAVE_RAM` and the independent `RETRO_MEMORY_RTC`
(via `Rtc`) after loading and reacquires the region for
each copy. Zero size means unsupported. Reject null nonempty regions, sizes
above 16 MiB and mismatched transfer lengths. A clean shutdown step still permits a final
read before unload; an operation failure does not. The core must provide
initialized, exclusively accessible bytes until the next call.

The frontend normally requires a constant region size. [mGBA can detect a
smaller save device during boot](compatibility.md#phase-7a-save-ram). When
that core starts with 128 KiB of RAM, the frontend keeps a copy after restoring
the battery file. At each checkpoint and exit it updates only the currently
exposed prefix (512 bytes or 8, 32, 64 or 128 KiB), preserving the rest of
the image for the next startup. Each core transfer still matches the live
region exactly. If detection finds no RAM, skip that battery write.

Genesis Plus GX reports 64 KiB at startup but can omit trailing erased
bytes after boot. Restore the omitted suffix as `0xff` for the next startup.
An entirely erased image replaces an existing save but doesn't create a new
one. Neither exception applies to RTC or other cores.

[Runtime storage](../crates/retroflux-runtime/src/save.rs) uses raw, exact-size
`.srm` and `.rtc` files in the save directory. The filename is the lowercase BLAKE3 digest
of the UTF-8 core name length (u64 little-endian), core name and selected
content bytes, plus the region extension. This excludes core version, paths and any ZIP wrapper
decoded by the frontend. Full-path games require a streaming read per identity at startup.
For M3U launches the frontend scopes RAM, RTC and all state slots to a
[playlist-specific subdirectory](library.md#recover-multi-disc-progress)
of the save directory. The directory name hashes the canonical parent plus
the supplied filename. The content-only filenames and state headers stay
unchanged. Core-managed files, profiles and recordings are not redirected.

The CLI prints each path. A sibling `.srm.lock` or `.rtc.lock` file stays on disk; the OS lock
is held only during the run. Use a trusted local directory and don't move or
edit saves or lock files during play.

In ordinary playback, both frontend modes restore before stepping, capture
before unloading and commit
the final copies only after successful emulation and teardown. Once the worker completes a step,
a presentation error alone does not discard its progress. The CLI still reports
the display error and any save errors. Unchanged saves aren't rewritten.
For updates, sync a temporary file in the same directory, recheck the old bytes
for external changes, then atomically replace the destination. The same lock
and publication protocol protect one [previous generation](autosaves.md#recovery-at-launch)
per region, synced before replacing a full image. Its trailer is the BLAKE3
digest of the primary filename followed by the image bytes. Raw primaries
remain unchanged in format: same-size corruption cannot be detected.

[RetroArch 1.22.2 at 69a4f0e](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/save.c#L344-L390)
copies no bytes for an empty file but permits partial loads and truncation.
Its [RAM and RTC paths](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/save.c#L512-L543)
are separate. These are source observations, not libretro requirements.
[Retroflux](../crates/retroflux-runtime/src/save/tests.rs) leaves missing
regions to the core and recovers only confirmed zero-byte regular files.
A nonempty mismatch stops startup. During publication, empty, missing and
full images remain distinct conflict baselines, including during recovery.
Each file is atomic, not the pair. Cores own RTC format
and clock behavior. Optional [autosaves](autosaves.md) update the conflict baseline
between steps while retaining the locks. No-content and zero-step
runs skip both regions. `--no-save-ram` skips
frontend management, not writes a core makes itself using the save directory.

## Save states

The [CLI](../apps/retroflux/src/persistence.rs) restores a trusted slot **after**
save RAM and RTC and **before** the first step, playback deadline or audio
submission. This starts a fresh timeline: no previous upload, samples or drift
correction survive. The adapter refreshes AV configuration after a successful
restore. A failed restore ends the run without stepping or saving. Windowed [slot commands](cli.md#windowed-shortcuts) use the same files.
The owner thread handles them between steps, even during pause. A successful
load flushes audio and resets pacing. Reset and successful load invalidate
the retained game image for both redraw and save previews. Until the next
fresh picture, the display can still draw controls and notifications over
black without advancing the machine.
State operations require a
nonzero frame budget or an unbounded run. Closing a ready window before the
first step still captures an explicitly requested slot, but not battery RAM.

On exit, copy RAM, RTC and then state before unloading. Commit only after successful
teardown. Unsupported state capture reports an error but doesn't discard an
already captured battery save. A failed RAM or RTC read blocks further core reads,
including snapshot capture. Neither capture failure discards valid frontend
preferences. A failed step or teardown prevents exit publication, not
earlier explicit saves or checkpoints. Cores may embed
battery data in their state. Loading an older slot can roll back the battery
save; use `--no-save-ram` to keep the two timelines separate.

[StateSlots](../crates/retroflux-runtime/src/state.rs) names slots by core name,
content presence and selected bytes, including a distinct no-content identity.
Each `.stateN` has a versioned header and a BLAKE3 checksum over the header
fields and payload. Reject mismatched core name or version, content, OS,
architecture, endianness or pointer width. Neither a checksum nor matching
metadata guarantees safety or that different builds with the same version are
compatible. Only use trusted cores and files.

Manual saves with the game menu enabled can include a thumbnail of the
last published frame. These use v2: after the magic, compatibility digest
and state checksum come a little-endian u32 preview length, BLAKE3 preview
checksum, up to 256 KiB of preview bytes, then the state payload. The preview
checksum binds both digests and lengths to the image so browsing doesn't
read the state payload. The frontend stores little-endian u32 width and
height followed by RGBA8 pixels, at most 256×224. Saves without a preview
still use v1. [Automatic resume](library.md#launch-games) is a launcher policy,
not part of the container or the core API.

The [adapter](../crates/retroflux-libretro/src/loader/session.rs) queries size
for each operation and accepts 1 byte through 64 MiB. It supports ordinary
incomplete states and negotiated variable lengths, but rejects single-session
or unknown restrictions for disk persistence. A fresh core's capture size is
not an exact restore length. The [public header](../crates/retroflux-libretro-sys/libretro.h#L10017)
permits the size to decrease after load. Pass a shorter state at its actual
length, without padding; require negotiated variable sizes to exceed the
current capture size. The core must honor the length and validate the format. Cores needing initialization
can decline an early restore; the host doesn't run hidden warm-up steps.
States are not a promise of deterministic replay.

## Windowed playback

CLI profiles and the graphical launcher both produce a typed
[launch configuration](../apps/retroflux/src/config.rs). The launcher resolves
the trusted emulator directly; it doesn't parse flags. The application keeps
the trust decision, controls, settings, resume policy and threading. It uses
[Player](../crates/retroflux-player/src/lib.rs) to schedule and execute steps
with the same public interface as an independent host.

The [application](../apps/retroflux/src/windowed.rs) separates three clocks.
For a window with a separate wgpu presenter:

```text
main thread: winit + GPU   ← latest RGBA + geometry ←  core owner thread
                           → keyboard + focus      →  libretro, input, clock
audio device callback      ← bounded stereo queue   ←  and resampling
```

The worker opens the library and connects to the display before stepping.
Software playback can finish loading before opening a window. Standalone
[Wayland hardware playback](#hardware-transfer-and-effects) can request the
window during load and present on the owner thread. The [embedded player](../apps/retroflux/src/windowed/embedded.rs)
connects to the existing presenter and borrows the launcher's controllers
until playback ends. With a separate presenter the worker doesn't wait for
redraws or a free drawable. Same-device presentation can stall the owner
thread. Window close or presentation failure interrupts its deadline wait;
a running core call finishes normally. The worker drops the stream and closes
the session with the live host on the opening thread, including on startup
errors. Worker completion wakes the event loop even if no redraw is scheduled.
The launcher waits for save publication and joins the worker before returning
to the library or allowing another launch.
Headless runs remain synchronous and unpaced, without a window or device.

The [runtime clock](../crates/retroflux-runtime/src/clock.rs) retains just the
latest AV mode and schedules steps from the core's frame rate. Late wakeups do
not accumulate timing error; a rate change or stall longer than three periods
starts a new timeline. A redraw can reuse the last texture without stepping.
If presentation lags, only the latest image is kept. `Frames` counts steps,
`Video` counts core submissions including repeats, and `Display` counts window
presents with an image, not physical display refreshes.

[Owner timing](../apps/retroflux/src/windowed/timing.rs) compares work from
input sampling through frame publication with the frame period at step start.
It counts over-budget steps across the session and records the last affected
step. A fixed window of the latest 600 normal-speed steps retains work and
start lateness separately; nearest-rank percentiles are computed only on exit.
Manual advances, fast-forward and wakes that only check audio pressure do not
enter this window. These are neither GPU timings nor display intervals.

The desktop player uses `publish_sampled` to attach a sequence number and
sampling and publication timestamps to each [frame slot](../crates/retroflux-video/src/software/channel.rs).
The presenter acquires a drawable **before** selecting the newest slot:
a vsync wait can span multiple core steps. `FrameReceiver::timing()` reads
the selected slot without advancing it, even if another frame arrives
during rendering. The [presentation report](cli.md#video-output) measures
distinct submissions, not surface redraws or physical display refreshes.

Wayland's frame callbacks already throttle redraws. On Wayland surfaces
that advertise mailbox presentation we keep vsync but allow replacement
of a queued frame rather than waiting behind a second FIFO. Other surfaces
use automatic vsync. This is independent of the core's graphics API and
the external-memory transfer between the core and display devices.

### Using another display

Use `retroflux-video` with `default-features = false` for software frames
without wgpu or a window system. Pass the publisher from
[`frame_channel()`](../crates/retroflux-video/src/software/channel.rs) as
`Host.video` and call `publish(current_geometry)` after **every** step.
The receiver's `latest()` pairs pixels and geometry. Its `take_upload()`
returns tightly packed RGBA8 once per publication; retain the previous image
for redraws. A geometry change can republish an image even without fresh
pixels. Three reusable buffers let the producer replace an unread frame
without overwriting one held by the display. No frame acknowledgement,
unbounded queue or presentation lock is involved.

Use [`playback_loop()`](../crates/retroflux-runtime/src/pacing.rs) on the
session owner with deadlines from `PlaybackClock`. A display can poll at
its own cadence or receive a nonblocking notification on publication. The
desktop adapter coalesces these notifications through a `winit` event
proxy. Other backends need neither that proxy nor the window crate.
Dropping the stop handle also cancels a waiting loop.

The [software sink](../crates/retroflux-video/src/software.rs) converts visible
native-endian pixels to opaque RGBA8 before returning from the callback. Converted
frames are limited to 256 MiB and textures to the device's dimension limit.
The [presenter](../crates/retroflux-video/src/presenter.rs) uploads only fresh
images, recreating the source texture when dimensions change. It uses nearest
sampling and centers the declared aspect (otherwise base width / height) inside
the current physical window. Integer mode uses whole multiples of the submitted
frame height with aspect-corrected width, falling back to fractional fit if
necessary. Empty or occluded surfaces can skip a draw. A lost surface ends the
run.

### Hardware transfer and effects

Standalone playback has one [window loop](../apps/retroflux/src/windowed.rs)
and one [GameScreen](../crates/retroflux-frontend/src/game.rs). During
`SET_HW_RENDER` on Linux the session can request a dedicated window before
device creation. If Wayland is available the session thread presents on
the core device. If headless GL is unavailable, a hardware preference query
can request the window early to probe Wayland GL. The probe releases its
temporary surface, and negotiation reuses the window. Cores that never
query or request hardware still load without a surface.
The launcher already owns a renderer and doesn't lend its surface.
If Wayland GL setup fails, or frontend-owned Vulkan setup fails before
reset, use offscreen rendering. Never replay a core's device negotiation
hooks to recover from failure. Surface loss after startup is terminal.

The [native display adapter](../apps/retroflux/src/windowed/native.rs)
sends only changes to scale, WGSL effects and a premultiplied UI layer.
The event thread handles input, layout, notifications and menu rasterization.
The session keeps one unfiltered, top-down RGBA8 image on the device.
This extra GPU pass is deliberate: redrawing while paused, changing effects,
resizing and taking a save preview must work even after the core overwrites
or destroys its source. Only an explicit capture reads pixels back. Redraws
wake the owner without running a core step or advancing a sync index.
The final viewport pass precedes overlays. Driver stalls during presentation
can delay the next step; there is no separate display submission thread.

- [Desktop GL](../crates/retroflux-libretro/src/loader/hardware/native.rs)
  shares the core color renderbuffer with an isolated compositor context.
  GPU fences order reuse. Swap interval zero avoids a second playback clock.
- [Vulkan](../crates/retroflux-libretro/src/loader/vulkan/native.rs) negotiates
  one graphics/compute/present queue. The same submission runs the core's
  commands, samples its view into retained storage and composes the output. Acquire semaphores,
  command buffers, descriptors and fences rotate by libretro sync index;
  present wait semaphores belong to swapchain images. Retire the next slot
  before exposing its index, including on duplicates. A bounded acquire can
  skip a draw but must still submit the core's work. Prefer mailbox over FIFO.
  Drain before replacing the swapchain or returning resources to the core
  on reset, restore or shutdown.

The wgpu window renderer hands its device, queue and source format to the loaded session
before the first step. On matching Linux Vulkan and GL/Vulkan drivers,
[a dedicated image](../crates/retroflux-gpu/src/bridge.rs) and two binary
semaphores cross the API/device boundary using opaque FDs. Verify device and
driver UUIDs, wait for ownership, transfer the frame, then signal completion.
The display transitions the shared image to `GENERAL` before the initial
release. Both devices keep that layout for ownership transfers, blits and
copies. GL blits to linear storage because matching UUIDs didn't guarantee
matching optimal tiling. Vulkan uses optimal tiling on both sides and copies
stored bytes without decoding sRGB. Top-down images need one region;
bottom-up images use one private UNORM scratch copy and a nearest Y-flip blit. The core view's
format and red/blue mapping select an RGBA or BGRA display texture with the
same transfer function as a software upload. Copy into that pooled,
independently leased texture before returning ownership. This is GPU-resident, **not**
zero-copy. The extra copy decouples core reuse from a skipped or held display
frame. The publisher, receiver and presenter retain leases, not raw core
handles. Explicit preview capture maps unfiltered pixels once per lease.
A failed import can fall back before consuming a frame; a submitted Vulkan
frame must never be consumed twice.

In wgpu, software uploads and imported hardware textures enter the same
[effect chain](../crates/retroflux-video/src/presenter/shader.rs).
`Presenter::set_shader_passes` accepts stateless WGSL effects at source size
followed by viewport size. Each stage reuses at most two intermediate images
and skips unchanged intermediates on repeats. The final viewport effect draws
directly to the output. An empty chain uses just the normal scaling draw.
Effects and notifications share one submission; application overlays remain
outside the chain. See [video output](cli.md#video-output).

## Audio and clock drift

The core models the sound hardware and produces samples at its declared rate.
The frontend handles device-rate conversion, buffering and output. Following
[our design principles](design.md#make-the-engineering-decisions), we choose
one frontend resampler. A [core option](#core-options) that selects a resampler
inside a libretro core doesn't change the frontend converter.

When a game is selected in a playable library, the launcher prepares one
default output in the background. Unless claimed it expires after five
seconds. No ROM or core is opened speculatively. The launcher proceeds
muted if device setup hasn't completed within 200 ms of the display handshake.
If the device is slow to start, the first frames still publish immediately.
When the queue fills, the owner can wait interruptibly between steps, up to
500 ms for initial playback or one queue capacity plus queued reserve later.
The owner estimates drain time from frames above target, leaving one device
request of margin. It checks again in 2–16 ms or at timeout, whichever comes
first. A timeout disables waiting until playback progresses. If the queue is
flushed in the meantime, protect the new audio from trimming immediately,
but wait for a new device callback before gating the producer again. This
callback may return silence while priming. Fast-forward bypasses the gate.
Neither the core audio callback nor the device callback waits.

The [audio adapter](../crates/retroflux-audio/src/sound.rs) applies accepted sample-rate
changes in callback order, including between writes within one step.
While the device is priming, the host counts but does not enqueue wholly
silent opening steps. It defers exact stereo zeros by count until the first
nonzero sample, restoring the lead-in from that step at the same source rate.
An all-zero step or a change of source rate ends the deferred span. After
the first signal, even long silences go through the converter normally.
A successful soft reset starts a new opening; pause and state load do not.
Single and batch writes fill the same preallocated ~3 ms stereo block. On the emulation
thread, a [streaming sinc converter](../crates/retroflux-audio/src/resample.rs)
maps signed 16-bit samples to the device rate (8–192 kHz supported at each end).
A source-rate change discards the partial input block and filter state, not
already converted audio. Geometry changes do neither.

The [SPSC queue](../crates/retroflux-audio/src/queue.rs) stores stereo frames.
Normal capacity is three times the requested latency or 125 ms, whichever is
larger. A 250 ms reserve absorbs bursts within a paced step without increasing
the normal target.
The target allows for a core period plus the largest observed device request,
up to half capacity. On return from a device stall the reader trims excess
backlog to the target if it exceeds the target by more than two core periods,
two device requests and 40 ms. Overflow rejects new output and marks the
pre-gap queue for discard and re-priming. Neither path blocks the core.
The drop count includes rejected and trimmed frames, not explicit flushes.
The device callback waits for priming **by returning silence**, then consumes
available frames, applies gain and clips to the output format. Mono gets the
channel average; extra channels get silence. A short read zero-fills the rest
and returns to priming. The callback never allocates, locks, logs or calls
the core. CPAL automatic reroutes, denied priority boosts and device xruns
leave playback active. Requests above half capacity and terminal stream errors
disable output for the rest of the run; we don't reopen lost streams. For devices
with very large callbacks, restart with a larger latency setting. On exit we
stop rather than wait for queued audio to drain.

Before each step the [runtime controller](../crates/retroflux-runtime/src/drift.rs)
estimates mean depth from the pre-step trough plus half a frame. A filtered PI
controller adjusts the output/input ratio (more output if low), limited to
±0.5% and 0.2 percentage points per second during normal tracking. This can
slightly shift pitch; it never changes the emulation rate. Reset feedback on
discontinuities. On a clock resync, discard stale queued frames by sequence
number and reset filter history. This compensates for oscillator drift, not
sustained overload, display refresh mismatch or constant hardware latency.
A blocked drawable can delay window input and painting, not the worker's
next deadline or audio production.

## Physical input and replay

The [adapter](../crates/retroflux-libretro/src/loader/input.rs) copies control
labels and controller choices synchronously. `--list-controllers` inspects the
loaded definitions. `--controller PLAYER=ID` sends the full advertised ID
(including subclass bits) or 0 to disconnect a listed port before restoring
saves. It doesn't create a physical peripheral. Without selection the core
keeps its defaults. Controller selection and rebinding are independent.
A joypad mask reads all 16 buttons from one poll, preserving the high bit
across the signed ABI. Live sessions advertise joypads and analog axes;
scripted input can also supply explicit values for other device classes.

`winit` sends physical key codes, press/release events and focus changes to the
application. It reserves Esc and ignores auto-repeat and synthetic key
presses. After applying game bindings for all players, the application uses
unclaimed [frontend hotkeys](cli.md#windowed-shortcuts), including P
(pause/resume), K (advance and stay paused) and F (fullscreen). Commands interrupt deadline waits; paused
playback blocks on the command channel without polling. The worker flushes
queued audio on pause, counts but discards single-step audio and starts a
new pacing deadline on resume. [Desktop bindings](../apps/retroflux/src/controls.rs) translate the
[CLI names](cli.md#controls) before any core is loaded. Windowed playback
sends complete keyboard/focus snapshots to the worker so a skipped update
cannot leave a key held. For live play the worker samples `gilrs` before each emulation step, never
from inside an ABI callback. Gamepad setup failure leaves keyboard control
available. Headless playback and recording replay skip gamepad initialization.
[Recording replay](recordings.md) supplies one controller frame per emulation step
rather than consuming a new input for every poll.

[LiveInput](../crates/retroflux-input/src/live.rs) combines keyboard and pad
buttons per player. Focus loss clears held keys and pad samples; after refocus,
pads are sampled again and keys require new presses. Each core poll freezes a
snapshot keyed by port, device, index and ID. Repeated queries see the same
values until the next poll. Analog sticks are independent of digital directions;
analog button queries return full pressure for a held digital button. Cloning
`snapshot()` after each poll supplies the sequence for `ScriptedInput::push`.
This is joypad emulation, not raw keyboard, mouse or text input to a core.

## Dependency rules

- Keep the runtime independent of both concrete platform crates and the loader.
- Only the libretro loader and exporter depend on the raw ABI. Translate to the
  shared contracts rather than expose header types to platform services.
- Connect window events and display surfaces at the application boundary.
- The workspace forbids unsafe code by default. Exceptions are limited to
  trusted loading, FFI adapters and symbols, and ABI tests and fixtures.
  Never hold an exclusive reference across a foreign call that could reenter
  the same state. Validate sizes, scope borrowed buffers to the call and
  contain unwinding panics before crossing C. See [callback safety](../PLAN.md#callback-safety).
