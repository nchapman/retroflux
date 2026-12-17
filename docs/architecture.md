# Architecture

Each application is a separate composition root. The runtime, libretro adapter
and platform services share only `retroflux-core`. Its contracts contain no
native handles, C pointers, graphics types or external dependencies.

| Workspace path | Responsibility |
| --- | --- |
| [core](../crates/retroflux-core/src/lib.rs) | Session, host, software frames, stereo samples, control queries and AV changes |
| [runtime](../crates/retroflux-runtime/src/lib.rs) | Bounded stepping, AV history, monotonic clock and interruptible pacing |
| [video](../crates/retroflux-video/src/lib.rs) | Capture, software conversion, latest-frame exchange and optional GPU presentation |
| [audio](../crates/retroflux-audio/src/lib.rs) | Stereo capture, streaming resampling, bounded queue and device output |
| [input](../crates/retroflux-input/src/lib.rs) | Physical gamepads, per-player bindings, polled snapshots and replay |
| [window](../crates/retroflux-window/src/lib.rs) | Native desktop window, redraw notifications and window controls |
| [libretro](../crates/retroflux-libretro/src/lib.rs) | Dynamic loading, environment, callback routing and session lifecycle |
| [libretro-sys](../crates/retroflux-libretro-sys/src/lib.rs) | Pinned public header and generated ABI declarations |
| [SDK](../crates/retroflux-sdk/src/lib.rs) | Safe core authoring API and native session adapter |
| [Pulse](../cores/pulse/src/lib.rs) | Deterministic test machine depending only on the SDK |
| [test host](../crates/retroflux-test-host/src/lib.rs) | Composition root for bounded SDK tests and examples |
| [libretro-export](../crates/retroflux-libretro-export/src/lib.rs) | Exports SDK cores through the C ABI without the loader |
| [movie](../crates/retroflux-movie/src/lib.rs) | Shared `.rfm` format, controller `Frame`, recording and replay |
| [trace](../crates/retroflux-trace/src/lib.rs) | SM83 instruction and CPU bus traces, including movie-driven captures |
| [retroflux](../apps/retroflux) | Frontend: `run`, `info`, `audio-devices` and headless or windowed playback |
| [retroflux-lab](../apps/retroflux-lab) | Development tools: `diff`, `suite`, `playtest`, `trace`, `diff-trace` and `inspect-trace` |

Both applications use the [same movie format](movies.md). Neither launches
or forwards commands to the other. The lab starts its own hidden workers for
isolated core runs, including [benchmarks and profiling](suites.md#benchmark-a-frozen-route).

The SDK and libretro adapter both implement the runtime's session contract.
The [SDK guide](../CORE_SDK.md) explains the native path and the thin
[Pulse export wrapper](../cores/pulse-libretro).

## Core inspection

The CLI treats an explicit `--core` path as permission to execute a trusted
native library. This is not a sandbox. The [loader](../crates/retroflux-libretro/src/loader.rs)
requests eager, local binding on Unix (`RTLD_NOW | RTLD_LOCAL`) so missing
imports can fail at load rather than during playback. It resolves all 25 exports,
checks the API version and copies static system info without installing callbacks
or invoking `retro_init`. Validation cannot prove that native signatures or
pointers are sound.

The header asks for statically allocated system info. The loader resets one
static output slot per query and immediately copies the result. Only the owner
thread can query it. The core must fill it synchronously without retaining the
pointer, reentering inspection or unwinding across the C boundary.

The handle stays on its opening thread. Once the OS loads a core, the loader
retains the mapping until process exit, even if validation fails or the handle
is dropped. Use a fresh process for the next core: native hooks may outlive
the handle. Owned metadata can outlive the handle without borrowing core memory.
Keep in-process loader tests in separate integration test binaries, as in the
[lifetime test](../apps/retroflux/tests/loader_lifetime.rs).

## Playback

[`LibretroCore::start`](../crates/retroflux-libretro/src/loader/session.rs)
registers callbacks before querying metadata or initializing the core. It loads
content, obtains the initial AV settings and configures the host. Only a
successful load is paired with unload; every completed init is paired with
deinit, including on failure. Explicit `close` routes callbacks to the host
and reports teardown errors. Drop still services environment requests and
cleans up, but has no borrowed AV or input services.

Each synchronous call installs a [thread-local route](../crates/retroflux-libretro/src/loader/callbacks.rs)
to the current host and environment. A callback removes that route while
borrowing it. Nested or off-thread callbacks get fallback values and signal a
terminal error without touching the host. Unwinding host panics are caught
inside the callback boundary, not after returning through C. The loader does
not support asynchronous playback callbacks or hardware frames. A small
[C11 shim](../crates/retroflux-libretro/src/loader/log.c) implements variadic
logging with a 4,095-byte text limit, without borrowing session state.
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
use it once, then elapsed microseconds. Buffer occupancy is the percentage
of the device queue's capacity, not the latency target. Below one emulation
period while draining, flag a likely underrun. Muted and headless runs signal
an inactive device but still count submitted source samples.

The [environment](../crates/retroflux-libretro/src/loader/environment.rs)
keeps directory and option strings valid through deinit.
Software frames default to 0RGB1555; RGB565 and XRGB8888 are negotiated.
Duplicate frames require explicit negotiation and a host with repeat support.
Geometry and timing changes are applied synchronously to the current host.
`SET_GEOMETRY` cannot increase the existing maximum dimensions. Retroflux
returns false for invalid or rejected changes and retains the old settings.

## Core options

The [adapter](../crates/retroflux-libretro/src/loader/options.rs) copies legacy,
v1 and v2 definitions and returns API version 2. International sets use the
US definitions. The session exposes choices, labels, descriptions, categories
and visibility to other frontends. `set_option` and core `SET_VARIABLE`
requests validate choices. After a change, `GET_VARIABLE_UPDATE` remains true
until `GET_VARIABLE`, not merely until the next poll. Previously returned
strings remain valid even across registration changes.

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
Save states don't capture frontend preferences; use compatible settings when
restoring a slot.

## Content

[Content preparation](../crates/retroflux-libretro/src/content.rs) supplies
owned bytes or a path according to `need_fullpath`. A ZIP is passed unchanged if
the core advertises ZIP support or sets `block_extract`. Otherwise exactly one
file must match a listed extension, ignoring case. Memory cores get the decoded
bytes and a descriptive path. Path-only cores get a temporary file removed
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

The application borrows four independent services into a `Host` and passes it
and an initialized `Session` to `run_steps`. The session can poll input, query a
port and control, change the AV configuration and submit video and audio.
Execution returns on budget exhaustion, shutdown or the first error. Do not
resume after shutdown or failure. This runner has no wall clock or pacing.

Frame data is borrowed only for the call. The recorder owns a copy, including
row spacing. The libretro bridge copies only initialized pixel bytes, zeroing
gaps between rows. Audio counts are stereo frames. The AV history accepts complete,
valid configurations in order; a rejected configuration leaves history intact.
Audio and AV history grow with the run and are intended for bounded tests,
not real-time playback.

## Save RAM

The optional [`SaveRam`](../crates/retroflux-core/src/lib.rs) contract copies
bytes synchronously. The [libretro adapter](../crates/retroflux-libretro/src/loader/session.rs)
queries `RETRO_MEMORY_SAVE_RAM` and the independent `RETRO_MEMORY_RTC`
(via `Rtc`) after loading and reacquires the region for
each copy. Zero size means unsupported. Reject null nonempty regions, sizes
above 16 MiB and length changes. A clean shutdown step still permits a final
read before unload; an operation failure does not. The core must provide
initialized, exclusively accessible bytes until the next call.

[Runtime storage](../crates/retroflux-runtime/src/save.rs) uses raw, exact-size
`.srm` and `.rtc` files in the save directory. The filename is the lowercase BLAKE3 digest
of the UTF-8 core name length (u64 little-endian), core name and selected
content bytes, plus the region extension. This excludes core version, paths and any ZIP wrapper
decoded by the frontend. Full-path games require a streaming read per identity at startup.
The CLI prints each path. A sibling `.srm.lock` or `.rtc.lock` file stays on disk; the OS lock
is held only during the run. Use a trusted local directory and don't move or
edit saves or lock files during play.

Both CLI modes restore before stepping, capture before unloading and commit
the final copies only after successful emulation and teardown. Once the worker completes a step,
a presentation error alone does not discard its progress. The CLI still reports
the display error and any save errors. Unchanged saves aren't rewritten.
For updates, sync a temporary file in the same directory, recheck the old bytes
for external changes, then atomically replace the destination. A missing save
leaves initialization to the core. A mismatched length stops startup rather
than truncating or padding. Raw saves have no checksum: same-size corruption
cannot be detected. Each file is atomic, not the pair. Cores own RTC format
and clock behavior. Optional [autosaves](autosaves.md) update the conflict baseline
between steps while retaining the locks. No-content and zero-step
runs skip both regions. `--no-save-ram` skips
frontend management, not writes a core makes itself using the save directory.

## Save states

The [CLI](../apps/retroflux/src/persistence.rs) restores a trusted slot **after**
save RAM and RTC and **before** the first step, window, playback deadline or audio
stream. This starts a fresh timeline: no previous upload, samples or drift
correction survive. The adapter refreshes AV configuration after a successful
restore. A failed restore ends the run without stepping or saving. Windowed [slot commands](cli.md#windowed-shortcuts) use the same files.
The owner thread handles them between steps, even during pause. A successful
load flushes audio and resets pacing; the next core frame replaces the image.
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

The [application](../apps/retroflux/src/windowed.rs) separates three clocks:

```text
main thread: winit + GPU   ← latest RGBA + geometry ←  core owner thread
                           → keyboard + focus      →  libretro, input, clock
audio device callback      ← bounded stereo queue   ←  and resampling
```

The worker opens the library, starts the session and waits for the display to
initialize. The main thread creates the window and GPU only for a successful
nonzero run. Once started, the worker never waits for a redraw or a free
drawable. Window close or presentation failure interrupts its deadline wait;
a running core call finishes normally. The worker drops the stream and closes
the session with the live host on the opening thread, including on startup
errors. The main thread joins it before returning. Worker completion wakes
the event loop for a final draw even if no further redraw is scheduled.
Headless runs remain synchronous and unpaced, without a window or device.

The [runtime clock](../crates/retroflux-runtime/src/clock.rs) retains just the
latest AV mode and schedules steps from the core's frame rate. Late wakeups do
not accumulate timing error; a rate change or stall longer than three periods
starts a new timeline. A redraw can reuse the last texture without stepping.
If presentation lags, only the latest image is kept. `Frames` counts steps,
`Video` counts core submissions including repeats, and `Display` counts window
presents with an image, not physical display refreshes.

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
run. Hardware-rendered cores remain unsupported.

## Audio and clock drift

The core models the sound hardware and produces samples at its declared rate.
The frontend handles device-rate conversion, buffering and output. Following
[our design principles](design.md#make-the-engineering-decisions), we choose
one frontend resampler. A [core option](#core-options) that selects a resampler
inside a libretro core doesn't change the frontend converter.

The [windowed host](../apps/retroflux/src/sound.rs) applies accepted sample-rate
changes in callback order, including between writes within one step. Single and
batch writes fill the same preallocated ~3 ms stereo block. On the emulation
thread, a [streaming sinc converter](../crates/retroflux-audio/src/resample.rs)
maps signed 16-bit samples to the device rate (8–192 kHz supported at each end).
A source-rate change discards the partial input block and filter state, not
already converted audio. Geometry changes do neither.

The [SPSC queue](../crates/retroflux-audio/src/queue.rs) stores stereo frames.
Capacity is three times the requested latency or 125 ms, whichever is larger.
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
cannot leave a key held. The worker samples `gilrs` before each emulation
step, never from inside an ABI callback.
Gamepad setup failure leaves keyboard control available. Headless playback
uses `ScriptedInput` and does not initialize the device backend.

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
  See the [callback safety plan](../PLAN.md#callback-safety).
