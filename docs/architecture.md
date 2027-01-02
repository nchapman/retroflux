# Architecture

[Desktop playback](../apps/retroflux/src/main.rs), [Android](android.md) and [Retroflux Handheld](handheld.md)
run one Rust application with different OS adapters. The [roadmap](../PLAN.md)
tracks player work. The separate [Retroflux SDK](https://github.com/nchapman/retroflux-sdk)
provides shared contracts, core development tools and Retroflux Lab.

For public API examples and host responsibilities, see [Build your own frontend](frontends.md).

## Where application behavior belongs

**Platform → frontend → composable packages.** The interactive application is
`retroflux-frontend`. Each platform hosts it; each supporting package provides
one capability. Lab, SDK consumers and explicit CLI tools can use the packages
independently. They don't define a second set of interactive launch rules.
The [completed consolidation checklist](frontend-plan.md) records the audit and verification evidence.
When adding an interactive app, register it in [the boundary check](../tools/check_frontend.py).
New hosts and cross-host actions must extend the
[application matrix](../crates/retroflux-frontend/src/application/tests.rs) and
[selection tests](../crates/retroflux-frontend/src/emulators/resolver/tests.rs)
where applicable. Exercise behavior, including unsupported capabilities,
rather than testing that two wrappers happen to call the same helper.

All interactive hosts use the same [resolver](../crates/retroflux-frontend/src/emulators/resolver.rs).
Locations supply file naming, authorization and storage layout. One candidate
loop handles the chooser, saved IDs and launch without opening native code.
Only trusted mappings can override format hints. Missing firmware can change
automatic launch order, never the authority of a saved choice. The
selection supplies playback paths and a checked opener. Keep the opener on
the worker; a host may attach a surface but must not retry or rerank cores.

- **Platform hosts** translate OS events, present frames and supply facilities
  such as windows, audio devices, trusted installation locations, permissions
  and storage handles. An adapter can use a platform binding directly. It
  shouldn't select an emulator or interpret a system folder.
- **The frontend composes the parts.** It owns navigation, application layout,
  launch and emulator selection policy, preferences, playback coordination,
  save timing and user-visible error handling. Put shared behavior in a
  frontend module, not a new crate for the hosts that happen to use it.
- **Packages provide mechanisms.** The library interprets ROM paths, systems,
  formats, gamelists and media. Libretro loads an authorized library and reports
  its capabilities. Runtime supplies storage operations. None decides which
  installed emulator should play a library entry. An extension recognized by
  the library need not work with every emulator for that system.

For example, when choosing a library, the [frontend](../crates/retroflux-frontend/src/setup.rs)
decides **when and why** to request a folder or file access. An installed app
describes itself once with `Installation`: its data directory, trusted cores,
usual folder and current access. `Application::input` returns a `Request`
when the frontend needs something from the system. Android opens its document
picker or access settings; macOS shows a native panel. The host answers with an
`Event`: a selection, cancellation or error. The frontend decides
whether to open the selection, keep the current library or show an error.
Neither the library nor the frontend needs Android or macOS picker APIs.

Before extracting a crate, name the independent capability another application
could use without adopting Retroflux policy. A second platform needing the same
behavior is a reason to share frontend code, not to push policy down a layer.

## Workspace boundaries

The [Cargo workspace](../Cargo.toml) uses Rust 2024, shared dependencies and
lint policy, and a checked-in lockfile. The table lists player libraries.
The [SDK workspace](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/architecture.md#workspace-boundaries)
owns the [session contract](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-core/src/lib.rs),
[libretro loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/lib.rs), archive handling,
[frame conversion and transport](https://github.com/nchapman/retroflux-sdk/tree/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-frame), GPU transport
and the [recording format](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-recording/src/lib.rs).

| Library | Responsibility |
| --- | --- |
| [retroflux-runtime](../crates/retroflux-runtime/src/lib.rs) | Pacing, drift control, save files, slots and option storage |
| [retroflux-player](../crates/retroflux-player/src/lib.rs) | Caller-driven real-time session stepping, pause, frame advance, deadlines, timing and publication |
| [retroflux-video](../crates/retroflux-video/src/lib.rs) | RGB565 scaling, video presentation and optional GPU effects |
| [retroflux-audio](../crates/retroflux-audio/src/lib.rs) | Streaming resampling, bounded queue and device output |
| [retroflux-input](../crates/retroflux-input/src/lib.rs) | Physical gamepads, bindings and polled snapshots |
| [retroflux-library](library.md) | ES-DE system registry, on-demand discovery, shared metadata edits, collections and media; no UI or player dependency |
| [retroflux-metadata](metadata-service.md) | Session scheduling, durable system and library jobs, Retroflux DB requests and artwork acquisition |
| [retroflux-browser](../crates/retroflux-browser/src/lib.rs) | Asynchronous library navigation, shared play history, favorites and artwork without a UI or player |
| [retroflux-theme](emulationstation-themes.md) | Compile ES-DE themes into typed views |
| [retroflux-ui](ui.md) | Scalable controller-first elements, virtual lists, activation and optional GPU drawing; no window or core dependency |
| [retroflux-frontend](../crates/retroflux-frontend/src/lib.rs) | Application composition, library browsing, emulator selection, playback, input policy, settings and presentation |
| [retroflux-window](../crates/retroflux-window/src/lib.rs) | `winit` event loop, native window, redraw notifications and controls; no core dependency |

`retroflux-library` owns the [SQLite catalog](catalog-schema.md), import,
reconciliation and portable export. SQLite is bundled in every build;
ES-DE gamelists are interchange files, not a second backend. `retroflux-browser` owns
selection and requests revisioned windows on workers. Clean and themed layouts
supply the visible range, not separate queries or visibility rules. Hosts
supply trusted roots and lifecycle facts. The [working catalog](library-catalog.md)
is the player default on Windows and Unix. Large lists share [one window
protocol](library-catalog.md#browse-the-index-in-either-menu), including
search results, physical directories and custom collections. Only the
library-wide views use SQL ranks.

`retroflux_core::Session` describes an **already initialized** machine. Its
only operation is `step(&mut Host)`. Loading, reset and teardown are adapter
operations. `SaveRam`, `Rtc` and `SaveState` are separate capabilities. A
`Host` borrows four services for a synchronous call: video, audio, input and
AV configuration. They don't expose C pointers, native handles or GPU types.
The runtime can drive a session without knowing the adapter or devices.

## Graphical application

The [desktop](../apps/retroflux/src/launcher/host.rs),
[Android](../apps/retroflux-android/src/activity.rs) and
[handheld](../apps/retroflux-handheld/src/lib.rs) wrappers host
[`Application<B>`](../crates/retroflux-frontend/src/application.rs).
Wrappers translate OS events, supply storage locations and authorized core
loaders, own the window and presenter, and schedule draws. They don't build widgets or choose
which screens to draw. Put new screens, menu actions and settings in
`retroflux-frontend`. Pass `Platform` at startup for intentional differences
such as shortcut help. Derive available core options and disc controls from
the session snapshot, not from the OS.

Within the frontend, [environment](../crates/retroflux-frontend/src/environment.rs)
interprets the supplied locations, [emulators](../crates/retroflux-frontend/src/emulators.rs)
resolves a game to a trusted candidate, and [playback](../crates/retroflux-frontend/src/playback.rs)
owns the single interactive worker used by every host. The `playback`
feature accepts a host audio callback; `device-audio` adds the standard
output. Neither `gles` nor `gpu` selects device audio. Theme sounds and game
playback use the same device negotiation but own different callbacks.
A platform can supply a battery reader, but the frontend schedules
polls and decides how to present the result.

### Application tasks and wakes

Each browser session starts one lazy [Tokio coordinator](../crates/retroflux-browser/src/tasks.rs).
The coordinator schedules catalog open, list requests, ordered edits,
publication and history. It owns no window. Filesystem and SQLite operations
use at most four blocking threads. Each list has one active request and
one replaceable successor. Managed library-wide queries can reconcile the
whole catalog, so they retire separately from folder discovery. After Back,
a slow scan needn't block opening an unrelated folder. Each lane waits for
its own previous worker to release its view; a shared catalog lock can still
delay both. The session keeps its lock until the last user releases it.
A timeout is a failed handoff, not cancellation of a write.
Metadata acquisition, media decoders and sound retain their bounded workers.
Emulation, audio callbacks, input sampling and presentation don't run on Tokio.

The browser's [rxRust query graph](../crates/retroflux-browser/src/indexed/demand.rs)
owns demand for the active order. Entering a location, changing a sort or
search, and structural commits reopen the order. [Description updates](library-catalog.md)
can change cards without moving rows. Retrying a stale read keeps
the physical anchor. A pending title jump waits for the replacement order;
a direct move cancels the jump. Selection and the latest layout determine
which gaps to fill. A new layout needn't wait for an old fill or resubmit
its rows when that fill completes.

Hosts register one nonblocking `Application::set_waker` callback. It posts to
winit, the Android looper, SDL2 or the Mini's bounded wake channel. As in [RetroArch 4e43908's task queue](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/libretro-common/queues/task_queue.c#L1276-L1314),
workers publish results before the owner applies them. A wake means **update**,
not **draw**. Rearm before draining so a concurrent completion schedules another
turn. The menu drains up to eight ready browser events per turn, inspecting
each event's metadata paths and physical target before the next event can
replace them. A full batch schedules a continuation; a shorter one doesn't.
Single-event `Browser::poll` callers get a continuation after each event.

Install the host callback before obtaining `playback_waker`: it captures
the current callback and records a frame or status change before posting.
Call `take_playback_notice` before checking worker status, even when the
surface is hidden. This rearms playback notifications and preserves the
distinction between a library wake and a new frame when the OS combines
them. A library completion alone doesn't repaint gameplay.

[Application](../crates/retroflux-frontend/src/application/activity.rs) combines
input repeat, animation, playback and retry deadlines with the host's activity
and controller facts. Hosts honor `next_wake` in native wait units. A poll-only
embedder can follow `Menu::deadline` without installing a callback or running
its own executor.

Clean and themed menus share a [per-library rxRust graph](../crates/retroflux-frontend/src/menu/signals.rs).
Input, activity, surface changes, worker replies and layout all enter the same
presentation state. An ignored action, such as Back at the root, leaves hit
targets and viewport demand intact and plays no sound. A move publishes
focus immediately without the old rows.
Layout then commits the actual viewport. Idle turns, paint-only ticks and
unchanged layouts skip publication. A batch that changes the listing, fills
a gap or updates visible metadata publishes the final demand once. New data
at an existing offset can renew artwork or metadata without resubmitting
the viewport. Launch, setup and suspension withdraw hidden demand even if
the host borrows a library frame for a transition.

The same ownership rule applies outside the library:

- [Setup](../crates/retroflux-frontend/src/setup.rs) derives the available
  choices and cursor from the current page. It checks for a previous installation
  on entry to the welcome page, return from the picker, storage notifications
  and resume, never during layout. Picker requests and directory creation are
  explicit actions.
- The browser owns library zoom, including a choice made before history
  opens. The size picker freezes its opening value until confirmation or
  cancellation. Gameplay and Pause use the resulting display scale.
- [Worker settings](../crates/retroflux-frontend/src/playback/worker/settings.rs)
  decide when to replace the shared snapshot. Saving preferences or repeating
  an unchanged frontend edit can reuse it without suppressing a reply.
  Reapplying a core option can change visibility or geometry, so it still
  refreshes the snapshot.
- [Pause](../crates/retroflux-frontend/src/pause/signals.rs) reconciles the
  root, settings tab and optional category against one worker snapshot, then
  checks picker bounds and preview demand against the resulting focus. Save
  and Load share one preview. Paused taps and arrows use absolute
  `Command::SelectSlot` destinations; a backend echoes the request in
  `Status::menu_slot`, even on refusal. A late thumbnail for the same number
  can't acknowledge a newer selection. Gameplay shortcuts remain relative.
- [Overlays](../crates/retroflux-frontend/src/game/overlay.rs) derive separate
  game and pause labels and the final committed video scale. Repeating a
  notice can extend its deadline without rebuilding the toast. Replacing
  the surface invalidates the cached display list and reapplies scaling
  even when both values are unchanged.
- Saves, load/reset acknowledgements, resume and quit stay ordered. The
  [transition clock](../crates/retroflux-frontend/src/game/portal.rs) starts
  with a real frame and delivers a pending quit once, even on interruption.

Only the owner publishes into each graph. The [rxRust subjects](https://github.com/rxRust/rxRust/blob/0079e2ce711a90b4f3f8fe9389fd268c574d3afe/src/subject/subject_core.rs)
lend the menu or browser synchronously to subscribers; no observer retains
it or publishes recursively. Replacing the menu drops the graph. Workers return
completions through the host wake path, not through a second event loop.
Window fills and media repaint without replacing hit targets. Order changes
invalidate them, and Actions closes if its physical target no longer matches.

- [Browser commits](../crates/retroflux-browser/src/commits.rs) project activity
  and descriptions onto resident games before updating shortcuts, search
  membership and indexed views. Metadata reports changed paths first; only
  a listing change can move the selection.
- [Covers](../crates/retroflux-browser/src/artwork.rs) follow selection and
  travel direction. A decode may finish after replacement; only the slot
  that requested it can accept its result.
- [Metadata](../crates/retroflux-browser/src/metadata.rs) ranks authorized
  physical games, not row numbers. The service measures its single scroll
  delay from submission. Replacing foreground interest doesn't cancel jobs.
- [Theme assets](../crates/retroflux-frontend/src/menu/theme/assets.rs) and
  [preview tracks](../crates/retroflux-frontend/src/menu/theme/media.rs)
  follow the visible scene. A placeholder can request compilation without
  starting media. Hidden scenes release demand, not cached pixels; borrowed
  transition frames cannot replace the visible scene cache.
- [History](../crates/retroflux-browser/src/history.rs) filters repeated
  navigation and zoom values before starting independent 500 ms quiet
  periods. Suspension and shutdown flush both through the same writer.
  A failed write rearms an identical retry independently of when the
  warning is displayed. This policy does not apply to durable game activity.

### Presentation

Screens pass layouts, video and [scaling preferences](frontend-scaling.md) to a host-owned
[`Presentation`](../crates/retroflux-frontend/src/ui/graphics.rs). Desktop
and Android use `WgpuDisplay`, with [native Wayland presentation](#hardware-transfer-and-effects)
for eligible desktop games. Handheld uses the same compositor with a
[host-owned Vulkan swapchain](../apps/retroflux-handheld/src/vulkan.rs),
[GLES 2](../apps/retroflux-handheld/src/display.rs) or
[software RGB565](../crates/retroflux-frontend/src/ui/software.rs).
All three renderers consume the same [prepared quads and glyph atlases](../crates/retroflux-ui/src/render.rs).

A presenter that consumes packed RGB565 can request it on the
[launch plan](../crates/retroflux-frontend/src/playback/plan.rs) before
the worker starts. This changes how the frame channel retains RGB565,
not which formats a core can submit. Other inputs still become RGBA.
GPU transfers and the core's video contract are unchanged.

With the frontend's `software` feature, `SoftwareDisplay` composes gameplay
and UI. A host implements `SoftwareOutput` to acquire and release surfaces,
submit the scene and handle synchronization. It can draw directly into
RGB565 (including a hardware blitter's source), or prepare a 180° XRGB8888
[scanout](../crates/retroflux-video/src/rgb565/scanout.rs). Plain gameplay
can stream directly to that display. Neither the panel orientation nor
the scanout format changes game geometry or save previews.

A launch hands the selected library entry to the backend. When connected,
the backend exposes [`GameScreen`](../crates/retroflux-frontend/src/game.rs)
and implements `Control` to exchange commands and owned status snapshots with
its worker. Only the worker touches the live session. The frontend keeps the
last frame while paused and restores software pixels if a replacement GPU
surface has no cached image. No emulator step is needed to redraw the menu.
On completion, the application joins the backend and clears the old image
before drawing the returning library. Losing an input stream cancels gestures
and releases gameplay controls. It is not a controller sample and cannot
clear the return-to-library release barrier.

[Clean](ui.md#compose-a-clean-screen) supplies the default stock and pause
components. During a library handoff, the frontend keeps a fixed menu display
list and composites it over video. The [portal](../crates/retroflux-frontend/src/game/portal.rs)
doesn't run the core. Launch takes new publications. **Quit Game** keeps the
session paused until the transition ends or is interrupted, so it cannot
advance battery RAM just to animate the return.

To measure the event-thread overhead separately from the core and renderer,
run the [gameplay UI probe](../crates/retroflux-frontend/src/application/tests.rs)
on both revisions with the same release build settings. The probe first
appeared in `efc2840`. For an earlier baseline, use `2fdd356` or later and
copy the `gameplay_ui_cost` test, including its attributes, into that
revision’s `application/tests.rs`. Older revisions only expose `next_wake`
on the playback backend, not on the probe’s recorder.

```sh
cargo test --locked --release -p retroflux-frontend --features playback,artwork-bench \
  --lib gameplay_ui_cost -- --ignored --nocapture
```

Check that **one test ran** and printed four `ns/turn` measurements:
game idle, active publication, paused redraw and paused selection. Cargo
also succeeds when the filter matches no tests. Active publication includes
a synthetic frame and draw; paused selection includes a Down/Up pair with
two layouts. The presenter records calls without rasterizing. These are
not frame times or input-to-display latency.

## Applications and workers

- **`retroflux`** hosts the desktop [library](library.md#launch-games) in a
  single window. The host supplies the GPU context, input and a wake callback.
  The frontend resolves [known IDs](../crates/retroflux-frontend/src/emulators/bundled.rs)
  without loading candidates. The separate CLI operations inspect a trusted
  core or run a bounded headless job. They never open another player.
- **`retroflux-android`** hosts the [Android app](android.md). A NativeActivity subclass
  owns the window and event loop and opens system screens. A worker drives a packaged libretro core,
  samples the latest pad state and wakes the activity on frame publication.
- **`retroflux-handheld`** runs on [Linux handhelds](handheld.md), directly or
  as a LessUI Tool. Boot supplies the [panel and raw controller layout](handheld.md#launch-directly-on-linux)
  for new devices. The host validates the profile; the shared application
  sees handheld input, not a model or firmware. The host uses SDL2 for the event loop,
  joystick events and window creation. With Vulkan the host can also
  present without an SDL window via `VK_KHR_display`. The library and software games
  use the preferred available API. The [session driver](../apps/retroflux-handheld/src/drivers.rs)
  switches to shared GLES textures or the negotiated Vulkan device for a
  hardware core. Both retain the last image for redraws. The [Mini host](miyoo-mini.md) uses SDL 1.2
  keyboard events, a software surface and an audio callback with the same
  libretro worker. The `handheld` and `miyoo` features keep both SDL versions
  out of ordinary workspace builds.

## Feature selection and platforms

- The [video crate](../crates/retroflux-video/Cargo.toml) defaults to `gpu`
  (`wgpu`, `pollster` and [frame transport](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-gpu/src/lib.rs)). The workspace dependency disables defaults;
  [playback](../apps/retroflux/Cargo.toml) explicitly enables `gpu`.
  `--headless` selects a run mode, not a different frontend build. Headless
  hardware cores can still require GPU drivers, even without a window or
  audio output.
- The workspace disables default features on audio and input. The application
  enables `retroflux-audio/device` (CPAL) and `retroflux-input/gamepads`
  (gilrs). Audio `simulation` provides playback against a simulated clock even
  without CPAL.
- The [Pulse wrapper's `oracle` feature](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/cores/pulse-libretro/Cargo.toml)
  forwards to the exporter to record ABI events for paired frontend tests.
  It is off by default and unrelated to instruction tracing.
- **Tested scope:** the [pinned real-core and RetroArch results](compatibility.md)
  include macOS ARM64. Separate [Linux x86-64 checks](compatibility.md#linux-x86-64-playback)
  cover local fixtures and a [Flycast probe](compatibility.md#flycast-on-linux). Windows remains a
  portability target. Libraries must match
  the host ABI (`.dylib`, `.so` or `.dll`). See [build prerequisites](../README.md#quick-start).

## Fixtures and tools

[Development tasks](../mise.toml) separate offline checks from optional
hardware, third-party and provenance work:

- `mise run check` runs offline documentation checks, formatting, Clippy
  with warnings denied, locked workspace build and tests.
  Fixture builds (`tools/sdk_cargo.py`) run in the SDK revision selected by
  Cargo, with outputs under the player’s `target/`. No RetroArch, commercial
  content or live devices are required.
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
- The [diagnostic `cdylib`](https://github.com/nchapman/retroflux-sdk/tree/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core) uses handwritten ABI declarations,
  **not** the SDK, exporter or generated bindings. A [C11 host](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core/smoke.c)
  checks it against the pinned header. [Local scenarios](compatibility.md#phase-2-local-checks)
  cover registration, failure, callback safety and teardown in fresh processes.
- The SDK maintains the [bindings](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tools/bindings.sh) and C11 log shim.
  See the [provenance log](clean-room.md) for the header and generation process.
- [Oracle tools](../tools/oracle) run each fixture binary unchanged under both
  Retroflux and pinned RetroArch (`oracle:capture`, `oracle:compare`). The
  [versioned scenarios](../tests/compatibility/README.md) check each frontend
  against required observations and ordering, allowing reviewed differences
  such as absolute directory prefixes. An unmet assertion fails even if both
  sides agree. Raw trace equality isn't the gate. Review unexplained differences
  before updating baselines; test actual pixels and samples separately.
- [Core fetches](../tools/fetch-core.sh) support opt-in `gambatte:check` and
  `compatibility` probes.
  `video:check` needs a GPU and display; `video:bench` and
  `audio:bench` exercise software paths without them.

## Core inspection

The CLI treats an explicit `--core` path as permission to execute a trusted
native library. For `ui ROOT`, the [launcher](library.md#launch-games)
trusts `ROOT/Cores`, the executable’s `Cores` directory and
`ROOT/retroflux.toml`, never paths from the ROM tree
or gamelist. Use `--browse-only` to skip that trust decision. This is not a sandbox. The [loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader.rs)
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

[`LibretroCore::start`](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs)
installs routing before `retro_set_environment`, which can itself issue
requests. Playback queries metadata first, registers the environment, calls
`retro_init`, then installs video, audio and input callbacks before loading
content. This accommodates cores that allocate callback storage during init.
An absent library version displays as `unknown`; invalid UTF-8 is still an
error. After loading, the host receives initial AV settings. Only a successful load is paired with unload; every completed init is paired with
deinit, including on failure. Explicit `close` routes callbacks to the host
and reports teardown errors. Drop still services environment requests and
cleans up, but has no borrowed AV or input services.

Each synchronous call installs a [thread-local route](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/callbacks.rs)
to the current host and environment. A callback removes that route while
borrowing it. Nested or off-thread calls through this route get fallback values and signal a
terminal error without touching the host. Unwinding host panics are caught
inside the callback boundary, not after returning through C. The loader does
not support asynchronous playback callbacks. A small
[C11 shim](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/log.c) implements variadic
logging with a 4,095-byte text limit, without borrowing session state.
Unless `RETROFLUX_CORE_DEBUG=1` is set when the core requests its log
callback, debug logs are discarded before formatting.
Legacy and extended messages also use stderr, not a timed graphical overlay.
Output from trusted cores can contain paths, game names or other private text.

`--compatibility-report` enables [per-session counters](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/report.rs)
through teardown, even after a rejected load. It records both outcomes for at
most 256 distinct command IDs, preserving experimental bits and counting excess
requests. It doesn't issue extra probes, include payloads or infer support
from false returns. A size appears only if queried. Failures before session
creation (e.g. a missing library) have no callback report.

When registered, buffer status and frame time run on the owner thread before
each step. Headless runs use the supplied reference interval; realtime runs
use it on the first frame, during fast-forward, for manual steps and after a
pause or frame-time reset. Otherwise they report elapsed microseconds. Buffer occupancy is the percentage
of the device queue's capacity, not the latency target. Below one emulation
period while draining, flag a likely underrun. Muted and headless runs signal
an inactive device but still count submitted source samples. A zero sample
rate denotes video-only output. The windowed adapter skips conversion during
silent intervals and can resume when a positive rate is negotiated.

A null video update during a step before the first image is skipped, not
counted as a presentation. Reset and state restore start a new image history.
Repeating a submitted image still requires negotiation and a capable sink.

The [environment](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/environment.rs)
keeps directory and option strings valid through deinit.
Software frames default to 0RGB1555; RGB565 and XRGB8888 are negotiated.
Software duplicate frames require explicit negotiation and host repeat support.

The [offscreen GL loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware.rs)
handles desktop OpenGL Core requests during content load. Linux uses EGL 1.5
with Mesa's surfaceless platform and a GL 3.3 or newer context.
[macOS](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/macos.rs) uses an
offscreen CGL 4.1 Core context with no window or AppKit dependency. Each core
call binds the session context on the owner thread and releases it on return.
On macOS this restores any previously current context. After AV configuration the frontend allocates a framebuffer at the
maximum geometry and clears its attachments before calling the core's context
reset. Larger maxima require a new session. Context destruction precedes unload.
Desktop readback temporarily overrides core pixel packing, including Apple byte
strides and Mesa row inversion when available. Only one of the driver and the
host reverses rows for bottom-left sources.

On Linux the [GLES worker](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/gles.rs)
uses a pbuffer. Desktop and Lab read the active rectangle as RGBA bytes
and convert it to native XRGB8888. Handheld GLES instead shares five texture
slots with the window. A frame lease pins a slot until the last user lets go;
each frame carries an EGL fence that the window waits for before it samples, so
the core can start its next frame meanwhile. The worker waits for the frame
before that, and finishes GPU work itself on drivers without fences. The window
keeps a slot until a fence of its own says that the drawing has ended. A paused handheld save
reads the retained texture, not the composited window. See the
[GLES contract and upstream references](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/sdk-gles-plan.md).

The [Vulkan backend](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan.rs)
supports v1/v2 device negotiation and render interface v5 on Linux and macOS.
On macOS the host negotiates portability extensions for MoltenVK. When
available, [VK_EXT_metal_objects](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/metal.rs)
exports a frontend-owned transfer image, never the core's image. A Vulkan
fence covers the copy and layout restoration. The [CGL path](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/metal.rs)
instead blits to an IOSurface and finishes GL work. Both paths use a
[Metal copy](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-gpu/src/metal.rs) into a separate display
texture so a paused frame or preview can outlive the mailbox. Before
overwriting or releasing the mailbox, the producer waits for that copy,
not for the window to present. These are GPU copies, not zero-copy rendering.

Offscreen rendering uses separate core and display devices, unlike
[native Wayland presentation](#hardware-transfer-and-effects).
The frontend owns the negotiated
instance and device; the interface and worker handle stay stable through
cleanup. A queue lock serializes core and frontend submits. Linux GPU output rotates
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
null frames without asking `GET_CAN_DUPE` first. Headless pixel consumers and unsupported
sharing configurations use native XRGB8888 readback, flipping bottom-left
images. Worker rumble uses [atomic per-motor slots](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/rumble.rs),
not the owner thread's borrowed callback route. Workers return false because
delivery cannot be confirmed synchronously. The owner drains the latest values;
[Performance callbacks](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/perf.rs)
use only process-wide clocks, CPU features and caller-owned counters.
They need no host route. Ordinary off-thread callbacks remain errors.

Geometry and timing changes are applied synchronously to the current host.
`SET_GEOMETRY` cannot increase the existing maximum dimensions. Retroflux
returns false for invalid or rejected changes and retains the old settings.

## Core options

The [adapter](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/options.rs) copies legacy,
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
file per emulator. In a library both live in `.retroflux/settings/`. Game overrides are keyed by the absolute content
path, without another ROM read. One atomic save covers both scopes. Menu
options on desktop layer over saved CLI defaults. Headless runs ignore
the menu file. Managed installations retain per-core directories instead of
keying preferences by a package's installation path.
Save states don't capture frontend preferences; use compatible settings when
restoring a slot.

## Content

[Content preparation](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/content.rs) supplies
owned bytes or a path according to `need_fullpath`. During `retro_set_environment`,
`SET_CONTENT_INFO_OVERRIDE` can override this choice and request persistent
bytes per advertised extension. The first match wins, ignoring ASCII case.
During `retro_load_game`, `GET_GAME_INFO_EXT` exposes the selected file's
directory, stem, lowercase extension and buffer lifetime. A full-path core that
advertises `game` may use an empty `.game` file to locate adjacent assets.
This exception does not apply to in-memory loads or archive members.
ZIP, 7z and `.zst` files are passed unchanged only if the core sets
`block_extract`, as in RetroArch. Listing an archive extension is not enough.
Otherwise the core gets the first file, by path and
ignoring case, that matches a listed extension, or the first of any kind if
the core lists none. Memory cores get the decoded
bytes and an `archive#member` path. The extended descriptor also identifies
the archive and member separately and uses the archive stem as the name.
A [`.zst` file](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-archive/src/zstandard.rs) holds one
unnamed file, so its member is the filename without `.zst`: `Game.nes.zst`
contains `Game.nes`. Keep the original extension. The archive stem, and so the
descriptor's name for a memory core, is `Game.nes`.
SDK sessions don't unpack archives. Native tools can use the same
[archive reader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/native-workloads.md) as the libretro loader, or supply the
intact archive when that is the core's content format.

One frontend adaptation happens before the SDK sees the game.
[ParaLLEl N64 2202200d](https://github.com/libretro/parallel-n64/blob/2202200d9f33a79f0975a9bbf4e0483d269efaad/libretro/libretro.c#L1818-L1828)
asks for intact ZIP and 7z files but reads a loose cartridge as raw bytes.
When it blocks extraction and doesn't advertise Zstandard, the interactive
worker decodes a single `.z64.zst`, `.v64.zst` or `.n64.zst` cartridge (up to
64 MiB) to a temporary file for the session. The browser and save paths
still refer to the original game. ZIP, 7z and disk images are unchanged.

Path-only cores get a temporary file removed
after teardown. It keeps the member's filename in a private directory of its own,
so cores that identify games by filename see the original name.
This is single-file loading: no companion files, disc sets or persistent files
beside the extracted content. Entries with unsafe paths, links and
the metadata that macOS adds to ZIP files are skipped.
If the game's own name is repeated, the archive is rejected. Omitting content requires `SET_SUPPORT_NO_GAME`.

Content has no fixed size limit. A game loaded into [memory](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-archive/src/memory.rs)
must fit in what is available, along with its decoder's dictionary or window.
Linux and Android check this first.
Extraction to a file streams, stops at the size that the archive states and
needs that much space in the system's temporary directory. On some handhelds
that directory is itself in memory. Use trusted local files that remain
unchanged during loading.
The [7z reader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-archive/src/seven_zip.rs) supports
unencrypted archives using LZMA, LZMA2, PPMd, bzip2, Deflate or stored data. It limits
metadata to 64 MiB, the index to 65,536 entries and each decoder dictionary to
1 GiB or the memory left by the game. Loading a game decodes its entire solid block,
to check the block checksum, so a small game in a large block can be slow.
A `.zst` must be a single Zstandard frame that states its decoded size, with a
window that fits in memory, up to 2 GiB (1 GiB on 32-bit systems). The `zstd` tool writes the size when compressing a
file, but not from a pipe.

Before the ZIP library builds its index, Retroflux checks the directory layout,
counts physical entries (up to 65,536), and limits the encoded central directory
to 16 MiB. These are input limits, not a process memory quota. Extraction requires
a single-disk ZIP32 or ZIP64 directory ending at its footer. Ordinary archive comments
and ZIP64 member sizes work. Members can use Deflate, Deflate64, bzip2, LZMA or
Zstandard, or be stored; trailing
garbage and ambiguous end signatures in comments are unsupported.

## One headless run

The [frontend](../apps/retroflux/src/main.rs) steps `LibretroSession` directly.
It counts video submissions and stereo frames, keeps AV history and supplies
neutral scripted input or a recording frame for each step. Recording runs use isolated
persistence. The [SDK test host](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-test-host/src/lib.rs) uses
`run_steps` with recorders instead of counters. Both paths run without pacing
and stop at the budget, shutdown or first error. Never resume stepping after
shutdown or failure.

Libretro's `retro_run` has no return value. If a run fails, including a
caught panic, a rejected live option hook or a pending context failure,
the Retroflux exporter sends a private, payload-free
[`STEP_FAILED` marker](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/src/lib.rs) before
requesting standard shutdown. The Retroflux loader reports a failed step
rather than finalizing a recording. Other frontends may ignore the marker;
ordinary shutdown alone still means a clean stop.

Frame data is borrowed only for the call. The recorder owns a copy, including
row spacing (pitch is in bytes). The libretro bridge copies only initialized
pixel bytes, zeroing gaps between rows. Audio counts are stereo frames. AV
history accepts complete, valid configurations in order; rejection leaves it intact.
Audio and AV history grow with the run and are intended for bounded tests,
not real-time playback.

## Save RAM

The optional [`SaveRam`](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-core/src/lib.rs) contract copies
bytes synchronously. The [libretro adapter](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs)
queries `RETRO_MEMORY_SAVE_RAM` and the independent `RETRO_MEMORY_RTC`
(via `Rtc`) after loading and reacquires the region for
each copy. Zero size means unsupported, and so does a nonzero size with a null
pointer when queried. Reject null pointers in transfers, sizes above 16 MiB and
mismatched lengths. A clean shutdown step still permits a final
read before unload; an operation failure does not. The core must provide
initialized, exclusively accessible bytes until the next call.

The frontend normally requires a constant region size. [mGBA can detect a
smaller save device during boot](compatibility.md#phase-7a-save-ram). When
that core starts with 128 KiB of RAM, the frontend keeps a copy after restoring
the battery file. At each checkpoint and exit it updates only the currently
exposed prefix (512 bytes or 8, 32, 64 or 128 KiB), preserving the rest of
the image for the next startup. Each core transfer still matches the live
region exactly.

Genesis Plus GX reports 64 KiB at startup but can omit trailing erased
bytes after boot. Restore the omitted suffix as `0xff` for the next startup.
An entirely erased image replaces an existing save but doesn't create a new
one. Both cores also accept [shorter files](autosaves.md#recovery-at-launch) from
RetroArch, padded with `0xff`. These exceptions don't apply to RTC or other cores.

Any core can report no RAM later, as PicoDrive does until a game uses it. Skip
that write and keep the file. Another size change is an error, but it doesn't end
the game or prevent the clock and state from being saved.

[Runtime storage](../crates/retroflux-runtime/src/save.rs) uses raw, exact-size
`.srm` and `.rtc` files. [SaveFolders](../crates/retroflux-runtime/src/files.rs)
is the one place that [names them](library.md#find-and-move-saves): by system
and by the game's path within it. States add the emulator ID. Paths outside
the system folder and names over 239 bytes, which leave no room for the
suffixes, are rejected.

Names aren't unique, so `.retroflux/saves/<system>/<name>.game` records a
BLAKE3 ID of the selected content, or its absence. For CHD v5 the frontend
reads the 124-byte header and uses its nonzero combined data and metadata
SHA-1. For other content, including CHDs without that digest, it hashes every
byte through 32 MiB, otherwise the size and 64 evenly spaced samples of 64 KiB.
This excludes paths and any ZIP wrapper decoded by the frontend. Playlists and
disc sheets all share one ID, because players edit them without changing the
game. A different game can't open
existing files until the player agrees; the headless CLI refuses. Files without a
record go to the first game that opens them. The new owner is recorded only
after its battery files load. A lock covers the name from
that check until the last save, so two sessions can't use one name at once.

Older named saves can have a whole-image or sampled ID. When necessary,
Retroflux checks the samples and then reads only the gaps to verify the old
owner. States copied without a record can also require one full read. After a
successful launch the record keeps the verified IDs alongside the new one for
loading old states. New states use the new ID. Recordings still identify all of
the content. Headless runs skip the ID without a battery region or state slot.

RetroArch [`b4a1c92`](https://github.com/libretro/RetroArch/tree/b4a1c9234125fae38564970fd95ea5381c91c4cb)
can sort both saves and states into folders by core name. Retroflux groups
battery saves by system so that changing emulator doesn't hide progress.

The CLI prints each path. Lock files stay under `.retroflux/`, mirroring the
names of the files they protect; the OS lock is held only during the run. Use a
trusted local directory and don't move or edit saves during play.

Library play and headless execution restore before stepping, capture before
unloading and commit final copies only after successful emulation and teardown.
A pause or focus loss during play also checkpoints battery and clock data;
these earlier checkpoints are independent of the final commit. Unchanged
saves aren't rewritten.
For updates, sync a temporary file in the same directory, recheck the old bytes
for external changes, then atomically replace the destination. The same lock
and publication protocol protect one [previous generation](autosaves.md#recovery-at-launch)
per region, synced before replacing a full image. Its trailer is the BLAKE3
digest of the region extension followed by the image bytes, so a save and its
previous generation can be renamed together. Raw primaries
remain unchanged in format: same-size corruption cannot be detected.

[RetroArch 1.22.2 at 69a4f0e](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/save.c#L344-L390)
copies no bytes for an empty file but permits partial loads and truncation.
Its [RAM and RTC paths](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/save.c#L512-L543)
are separate. These are source observations, not libretro requirements.
[Retroflux](../crates/retroflux-runtime/src/save/tests.rs) leaves missing
regions to the core and recovers only confirmed zero-byte regular files.
Except for the shorter files above, a nonempty mismatch stops startup. During publication, empty, missing and
full images remain distinct conflict baselines, including during recovery.
Each file is atomic, not the pair. Cores own RTC format
and clock behavior. [Checkpoints](autosaves.md) update the conflict baseline
between steps while retaining the locks. No-content and zero-step
runs skip both regions. `--no-save-ram` skips
frontend management, not writes a core makes itself using the save directory.

## Save states

The [CLI](../apps/retroflux/src/persistence.rs) restores a trusted slot **after**
save RAM and RTC and **before** the first step, playback deadline or audio
submission. This starts a fresh timeline: no previous upload, samples or drift
correction survive. The adapter refreshes AV configuration after a successful
restore. A failed restore ends a headless run without stepping or saving. Windowed [slot commands](cli.md#windowed-shortcuts) use the same files.
The owner thread handles them between steps, even during pause. It captures the
running game before a load. If the core refuses the new state, it restores that
capture and play continues. The same capture, or the slot's previous contents,
serves one level of undo. A failed capture leaves the slot and the game alone.
A successful
load flushes audio and resets pacing. Reset and successful load invalidate
the retained game image for both redraw and save previews. Until the next
fresh picture, the display can still draw controls and notifications over
black without advancing the machine.
Headless state operations require a nonzero step budget.

On exit, copy RAM, RTC and then state before unloading. Commit only after successful
teardown. Unsupported state capture reports an error but doesn't discard an
already captured battery save. A failed RAM or RTC read blocks further core reads,
including snapshot capture. Neither capture failure discards valid frontend
preferences. A failed step or teardown prevents exit publication, not
earlier explicit saves or checkpoints. Cores may embed
battery data in their state. Loading an older slot can roll back the battery
save; use `--no-save-ram` to keep the two timelines separate.

[StateSlots](../crates/retroflux-runtime/src/state.rs) names slot 0 `.state`, slots
1–9 `.state1` to `.state9` and the resume point `.state.auto`. Each file has a versioned header and a BLAKE3 checksum over the header
fields and payload. Reject mismatched core name, content, OS,
architecture, endianness or pointer width. Like RetroArch, leave other versions
of the core for the core to accept or refuse. Neither a checksum nor matching
metadata guarantees safety or that different builds are compatible. Only use trusted cores and files.

Interactive saves can include a thumbnail of the last unfiltered game
frame, without effects or menu overlays. After the magic come the compatibility
digest, a battery digest (zero except for the resume state), a little-endian u32
preview length (zero for none), the BLAKE3 preview and state checksums, up to
256 KiB of preview bytes, then the state payload. Each checksum covers the fields
before it, so browsing doesn't read the state payload. The frontend stores little-endian u32 width and
height followed by RGBA8 pixels, at most 256×224. [Automatic resume](library.md#launch-games) is a launcher policy,
not part of the container or the core API.

The [adapter](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs) queries size
for each operation and accepts 1 byte through 256 MiB. It supports ordinary
incomplete states and negotiated variable lengths, but rejects single-session
or unknown restrictions for disk persistence. A fresh core's capture size is
not an exact restore length. The [public header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L10017)
permits the size to decrease after load. Pass the bounded state at its actual
length without padding or truncation, even if a new session reports a smaller
capture size. The core must honor the length and validate the format. Cores needing initialization
can decline an early restore. Automatic resume runs one hidden step first, as
[RetroArch does](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L4364) by queuing its load; the headless CLI doesn't.
States are not a promise of deterministic replay.

## Windowed playback

Every interactive launch starts in the library. [Application](../crates/retroflux-frontend/src/application.rs)
emits a selected game and the choice of Play or Start Fresh. The host
supplies the installation, authorized libretro loader and display services.
Desktop, Android and handheld hosts all use
[`retroflux_frontend::playback::Game`](../crates/retroflux-frontend/src/playback.rs)
with separately packaged libretro libraries, including for Pulse.
The [frontend worker](../crates/retroflux-frontend/src/playback/worker/libretro.rs)
opens the selected core, applies preferences, restores battery and optional
resume state, then uses [Player](../crates/retroflux-player/src/lib.rs) to
schedule steps. Adding another platform must not create another worker or
route a launch through CLI parsing.

RetroArch [`69a4f0e`](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1935-L1981)
answers the libretro system and save directory queries separately and can
fall back to the content directory for system files. Retroflux always provides
`ROOT/BIOS` and `ROOT/Saves/<system>` respectively in the desktop launcher. It never
uses the ROM directory as a firmware fallback.

The [worker](../crates/retroflux-frontend/src/playback/worker.rs) starts
suspended. Focus, pause and quit travel through the same command queue as
settings and save actions. The event thread publishes complete controller
samples, not a growing queue of input changes. The worker publishes frames
or presents directly on Wayland, updates status and wakes the host. Its
final wake follows teardown. The host joins it before another launch and
keeps the library selection intact.

The [transport](../crates/retroflux-frontend/src/playback/worker/transport.rs)
handles shortcuts and menu actions alike. Like [RetroArch 69a4f0e](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L6711-L6727),
we respect a core's fast-forward inhibition for both hold and toggle.

### Using another display

`retroflux-video` re-exports the SDK’s `retroflux-frame` API. Use it with `default-features = false` for software frames
without wgpu or a window system. Pass the publisher from
[`frame_channel()`](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-frame/src/software/channel.rs) as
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

The [software sink](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-frame/src/software.rs) converts visible
native-endian pixels to opaque RGBA8 before returning from the callback. Converted
frames are limited to 256 MiB and textures to the device's dimension limit.
The [presenter](../crates/retroflux-video/src/presenter.rs) uploads only fresh
images, recreating the source texture when dimensions change. The default
[layout](frontend-scaling.md) fits the core's intended aspect inside the window.
Native and Integer use the submitted pixel grid. Stock GPU draws use nearest
for exact multiples and area coverage for fractional enlargement. Native GL
and Vulkan share wgpu's coverage shader; handheld GLES uses the same weights
with a [coordinate cache](frontend-scaling.md#implementation-and-verification) on GLES 3.
Custom shaders keep their original inputs and sampling. Empty or occluded surfaces can skip a draw. A lost surface ends the
run.

### Hardware transfer and effects

The [desktop launcher](../apps/retroflux/src/launcher/host.rs) supplies the
window for automatic hardware negotiation. On Linux Wayland, eligible GL
Core and Vulkan sessions present on the core device on the existing worker.
The [desktop adapter](../apps/retroflux/src/launcher/wayland.rs) owns the
winit window. A host can supply a Vulkan surface without enabling GLES.
This changes the presenter, not the launch path, input handling or
[game screen](../crates/retroflux-frontend/src/game.rs). Software and
Linux desktop GLES use the regular wgpu presenter. Offscreen GL Core or
Vulkan can also use it when direct presentation is unavailable. Fallback
must not replay a core's device negotiation hooks or a guest step.
If offscreen GL is unavailable, the [preference probe](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/gles.rs)
can test Wayland GL before negotiation. It releases its temporary surface
before the real device is created.

The [native display adapter](../crates/retroflux-frontend/src/playback/worker/native.rs)
passes the host's shader chain, scale and premultiplied Clean overlay to the
worker. Input, layout and menu rasterization stay on the event thread.
The session keeps one unfiltered, top-down RGBA8 image on the device.
This extra GPU pass is deliberate: redrawing while paused,
resizing and taking a save preview must work even after the core overwrites
or destroys its source. Only an explicit capture reads pixels back. Redraws
wake the owner without running a core step or advancing a sync index.
The [frame shader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-frame/src/frame_shader.rs) defines
the effect input. A rejected optional chain falls back to the stock pipeline
and reports the failure to the frontend. Device errors remain fatal.
The final viewport pass precedes overlays. Driver stalls during presentation
can delay the next step; there is no separate display submission thread.

- [Desktop GL](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/native.rs)
  shares the core color renderbuffer with an isolated compositor context.
  GPU fences order reuse. Swap interval zero avoids a second playback clock.
- [Vulkan](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/native.rs) negotiates
  one graphics/compute/present queue. The same submission runs the core's
  commands, samples its view into retained storage and composes the output. Acquire semaphores,
  command buffers, descriptors and fences rotate by libretro sync index;
  present wait semaphores belong to swapchain images. Retire the next slot
  before exposing its index, including on duplicates. A bounded acquire can
  skip a draw but must still submit the core's work. Prefer mailbox over FIFO.
  Drain before replacing the swapchain or returning resources to the core
  on reset, restore or shutdown.

For offscreen GPU transfer, the wgpu presenter supplies its device, queue
and source format before the first step. On matching Linux Vulkan and GL/Vulkan drivers,
[a dedicated image](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-gpu/src/bridge.rs) and two binary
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
The optional [Slang and GLSL runtime](shaders.md) replaces the WGSL chain for a loaded preset.
`Presenter::set_shader_passes` accepts stateless WGSL effects at source size
followed by viewport size. Each stage reuses at most two intermediate images
and skips unchanged intermediates on repeats. The final viewport effect draws
directly to the output. An empty chain uses just the normal scaling draw.
Low-level video effects and bitmap notifications share one submission.
The frontend uses [Clean toasts](ui.md#compose-a-clean-screen) instead:
they composite after effects, like other application overlays. See [video output](cli.md#video-output).

## Audio and clock drift

The core models the sound hardware and produces samples at its declared rate.
The frontend handles device-rate conversion, buffering and output. Following
[our design principles](design.md#make-the-engineering-decisions), we choose
one frontend resampler. A [core option](#core-options) that selects a resampler
inside a libretro core doesn't change the frontend converter.

The worker opens output when playback becomes active. Missing audio
doesn't prevent video playback. Pausing in the menu retains a healthy stream;
losing focus releases it. Resume starts a new pacing deadline.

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
leave playback active. An isolated callback above half capacity can consume
primed audio without raising the target. Two consecutive oversized callbacks
or a terminal stream error disable the affected output. On exit we stop
rather than wait for queued audio to drain.

Before each step the [runtime controller](../crates/retroflux-runtime/src/drift.rs)
estimates mean depth from the pre-step trough plus half a frame. A filtered PI
controller adjusts the output/input ratio (more output if low), limited to
±0.5% and 0.2 percentage points per second during normal tracking. This can
slightly shift pitch; it never changes the emulation rate. Reset feedback on
discontinuities. When a deadline slips by more than three frame periods,
rebase the schedule without flushing audio. Only count this as a stall and
discard queued frames and filter history if the gap between steps also
exceeds three periods. This compensates for oscillator drift, not
sustained overload, display refresh mismatch or constant hardware latency.
With a separate presenter, a blocked drawable delays painting, not core
steps. A stall in same-device presentation can delay both the next step
and audio production.

## Physical input and replay

The [adapter](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/input.rs) copies control
labels and controller choices synchronously. `--list-controllers` inspects the
loaded definitions. `--controller PLAYER=ID` sends the full advertised ID
(including subclass bits) or 0 to disconnect a listed port before restoring
saves. It doesn't create a physical peripheral. Without selection the core
keeps its defaults. Controller selection and rebinding are independent.
A joypad mask reads all 16 buttons from one poll, preserving the high bit
across the signed ABI. Live sessions advertise joypads and analog axes;
scripted input can also supply explicit values for other device classes.

`winit` supplies physical keys and focus changes. The [desktop host](../apps/retroflux/src/launcher/host.rs)
ignores repeated and synthetic key presses, combines keyboard and gamepad
samples and sends [shortcuts](cli.md#windowed-shortcuts) to the frontend.
Headless runs never initialize gamepads.
[Recording replay](recordings.md) supplies one controller frame per emulation step
rather than consuming a new input for every poll.

[LiveInput](../crates/retroflux-input/src/live.rs) combines keyboard and pad
buttons per player. Focus loss clears held keys and pad samples; after refocus,
pads are sampled again and keys require new presses. Each core poll freezes a
snapshot keyed by port, device, index and ID. Repeated queries see the same
values until the next poll. Analog sticks are independent of digital directions;
analog button queries preserve physical trigger travel even below the digital
threshold, with full pressure for digital-only presses. Cloning
`snapshot()` after each poll supplies the sequence for the SDK test host’s
`ScriptedInput::push`.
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
