# Writing a native Rust core

Porting an existing emulator? [Record reference gameplay first](docs/port-verification.md).
You don't need a working Rust core to prepare acceptance tests.

[Pulse](cores/pulse/src/lib.rs) is the smallest working example. It is an original
test machine, not an emulator for existing hardware. Run it without a ROM, display,
audio device or libretro installation:

```sh
mise run demo
mise exec -- cargo test --locked -p retroflux-pulse
```

The demo runs 60 frames through the normal runtime. Pulse draws a 16×8 RGB565
scan bar and generates a 480 Hz square wave at 48 kHz with opposite channels.
Port 0's `REVERSE` control changes the bar from green to red, reverses movement
and inverts the tone. A one-byte `.pulse` file can specify a starting column
(0–15); no content starts at zero. The [tests](cores/pulse/tests/headless.rs)
check pixels, samples, polling, reset and invalid content, not just frame counts.

**Need hardware rendering?** Register direct GL Core, GLES or Vulkan renderers
alongside the machine. Use `frame.render` for display, and optionally
`frame.with_renderer` for GPU work the guest needs before presentation.
See [hardware video](docs/sdk-video.md) for Pulse's
renderer lifecycle, optional software fallback, native host and export.
Run `mise run sdk:graphics` on macOS or Linux with matching devices.

## Add a core

1. Add a Rust library under `cores/` (already a workspace glob). Start with
   [Pulse's manifest](cores/pulse/Cargo.toml), changing the package name. Depend
   on `retroflux-sdk` normally and `retroflux-test-host` only for tests/examples.
2. Implement [`Emulator`](crates/retroflux-sdk/src/lib.rs) on the machine state.
   Describe it in `INFO`. Implement `fn load(content: LoadContent<'_>,
   config: LoadConfig<'_>) -> Result<Self, CoreError>`. Match on
   `LoadContent::Bytes(image)`, `LoadContent::None` or an open
   [file](#full-path-content-and-firmware). Empty bytes are not no content.
   Copy any borrowed data needed after construction. Use `config.option(key)`
   and `config.firmware(name)` before choosing hardware and memory sizes.
3. Report geometry and timing in `av_info`. For fixed-format software output,
   declare `const VIDEO: Video = Video::software(PixelFormat::Rgb565);`.
   Advance one frame in `run_frame`. Query `frame.input(port, control)`,
   submit packed native-endian rows via `frame.present(Pixels::Rgb565(&rows))?`
   and send stereo frames with `frame.write_audio(&samples)?`. `Xrgb1555`
   also takes `u16` words; `Xrgb8888` takes `u32`. Dimensions and pitch
   come from the array type.
4. Implement `fn reset(&mut self) -> Result<(), CoreError>` to reset the
   same content. Report failures immediately: the SDK ends the session.
   The exporter requests shutdown because
   [libretro reset has no return value](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/runloop.c#L12954-L12980).
   Test with
   a bounded number of frames. Run `mise exec -- cargo test -p <package>` once
   to update the lockfile after adding a package, then `mise run check`.

Example headless test:

```rust
use retroflux_pulse::{Pulse, REVERSE};
use retroflux_sdk::{Content, Step};
use retroflux_test_host::TestHost;

#[test]
fn reverse_inverts_the_tone() {
    let mut host = TestHost::<Pulse>::load(Content::None).unwrap();
    host.input.push([((0, REVERSE), 1)].into());
    assert_eq!(host.run_frames(1).unwrap(), Step::Continue);
    assert_eq!(host.audio.samples()[0].left, -2048);
}
```

## First handheld port: Gambatte

The [port handoff](docs/gambatte.md) links to the generated cartridge and
observations from the existing binary. [Match upstream behavior first](docs/design.md#match-the-oracle-first);
agreement between the native and exported paths alone cannot catch a shared
emulation bug. Here's an example of the SDK calls a handheld core might make
inside `run_frame`:

```rust
use retroflux_sdk::Button;

let pad = frame.joypad(0);
let a = pad.pressed(Button::A);
let start = pad.pressed(Button::Start);
// Feed the emulated controller, then advance the machine.
frame.present_rgb565(&pixels, 160, 144, stride_in_pixels)?;
frame.write_audio(&samples)?;
```

Push `[((0, Button::A.control()), 1)].into()` into `host.input` to test
a press; the next empty poll releases it. The same button identifiers work
for `INPUT_DESCRIPTORS` and scripted input. For example, declare
`InputDescriptor::button(0, Button::A, "Jump")` or
`InputDescriptor::analog(0, AnalogStick::Right, AnalogAxis::X, "Aim")`.
Query the latter with `Control::analog(AnalogStick::Right, AnalogAxis::X)`.

For a checked instruction map, use the [CPU toolkit](crates/retroflux-cpu/src/lib.rs).
It re-exports `#[decoder]`; [optional row counters](docs/profiling.md#profile-a-cpu-decoder)
measure selections, not elapsed cycles.

For instruction-level debugging of a Game Boy port, the optional
[trace writer](docs/traces.md#emit-a-native-rust-trace) works as a dev-dependency.
It adds no hooks or dependencies to the SDK or the exported core.

## Lifecycle and boundaries

A [`Load`](crates/retroflux-sdk/src/load.rs) describes a boot, not a running
machine. Pass `Content` directly for defaults. For example, with a custom host:

```rust
use retroflux_pulse::Pulse;
use retroflux_sdk::{Content, CoreError, Load, NativeSession, Step, host::Host};
use retroflux_test_host::TestHost;

fn first_step(host: &mut Host<'_>) -> Result<Step, CoreError> {
    let load = Load::content(Content::None).options(&[("pulse_stride", "2")]);
    let mut session = NativeSession::<Pulse>::load(load)?;
    let mut check = TestHost::<Pulse>::load_counting(load)?; // independent boot
    assert_eq!(check.run_frames(1)?, Step::Continue);
    session.step(host)
}
```

Each boot validates the declarations, resolves choices and checks firmware
before calling the core. A successful session load guarantees valid initial
AV. The host can still reject it. A zero-frame budget makes no host callbacks.
Use the same services throughout the session. The SDK configures them before
the first step and after reset, polls input once per step and lends them to
the core through `FrameContext`. Generic hosts can use the `Session` trait
and persistence contracts re-exported under `retroflux_sdk::host`.

| Result | What the host can do |
| --- | --- |
| Invalid or startup-only live choice | Correct the request or reload. The machine hasn't changed. |
| `Step::Continue` | Keep stepping. Reset must preserve the AV mode. |
| `Step::Shutdown` | Stop. Read battery RAM and RTC or capture a final state before unloading. |
| Failed session (`is_failed()`) | Discard it. This includes rejected initial configuration, option hook errors and failed steps. Checked transfers reject final reads. Never persist the raw storage cells even though they remain addressable. |

Neither reset nor restore can restart an ended session. For a machine-level
test without session storage or host negotiation, use `load.build::<Core>()?`.

`TestHost<E>` wires the session to `run_steps`, scripted input, last-frame
capture, accumulated stereo samples and AV history. Reset retains observations
and queued input. For long runs, `TestHost::<E>::load_counting(content)?`
counts presentations and stereo frames and keeps only the last AV mode.
Use `load_streaming(content, video, audio)` for custom sinks such as incremental
hashes. See the [examples](crates/retroflux-test-host/src/lib.rs). The caller
controls how much the sinks and input queue retain. Check the returned `Step`:
clean shutdown can stop a budget early. For an already loaded session, attach
`TestHost::recording(session)`, `TestHost::counting(session)` or
`TestHost::streaming(session, video, audio)` before stepping. Only the standard
recorder enables rumble history. Use `host.session()` for inspection,
`host.session_mut()` for updates and `let (session, mut services) = host.parts();`
for observed or explicitly configured steps. For a replay or profiler, keep a
`CountingHost<E>` and call `host.parts_with_input(&mut frame)` before each
step. This polls the supplied input directly and leaves the script queued.
The SDK itself never depends on the test host or platform crates.

## Archives

Libretro frontends extract ZIP, 7z and `.zst` content, then pass the core a file
that matches `INFO.extensions`. A core that reads archives itself, such as an
arcade set in a ZIP, must list the archive's extension **and** set
`Emulator::BLOCK_EXTRACT = true`. Listing `zip` alone isn't enough in RetroArch or
Retroflux. `NativeSession` never extracts: its host supplies the final bytes or path.

## Full-path content and firmware

For a large, self-contained image, set `Emulator::NEED_FULLPATH = true`,
list accepted extensions in `INFO` (for example `&["chd"]`) and match
`LoadContent::Path(content)` in `load`. Use `content.source` only for
[playlist metadata](docs/sdk-discs.md#keep-paths-for-startup-selection)
or other descriptive information. Never reopen the file by name. No-content
startup is independent. The SDK rejects byte loads for these cores and path
loads for byte-backed cores.

Pass `Load::path(&absolute_path).options(&choices).firmware(&files)` to
`NativeSession::<E>::load` or a test host. Files are `(filename, bytes)`
pairs. The libretro export requests `need_fullpath`
and ignores `data` and `size`. Both adapters require a stable nonempty regular
file and match declared extensions ignoring ASCII case. `content.file` is a
read-only handle at zero and `content.size` is in bytes. `content.content_id()`
matches the recording format: BLAKE3 of `0x01` followed by all image bytes, not
the filename or decoded sectors. It reads the whole image, which can take half a
minute for a disc on an SD card, so prefer a digest that the format has in its
header if that is enough. Keep the handle open, validate the format and any expected
identity, and bind states to the image and firmware identities. The host must
not modify the underlying file during the session; opening it read-only does
not freeze it.

Declare `FirmwareRequirement::required("boot.bin", 4096)` or
`FirmwareRequirement::optional("clock.bin", 256)` in `Emulator::FIRMWARE`.
Chain `.blake3(digest)` to pin the raw file digest (no prefix). A pin on an
optional file is checked only when supplied. For a repackable ROM set, chain
`.archive()` to accept 1 through the declared number of bytes. Validate the
archive contents in the core. Native callers supply files explicitly.

The export reads declared files from the frontend's absolute system directory.
Opt in per file with `.beside_content()` to check the game's directory first
for ordinary loads with a trusted absolute UTF-8 path without `..`. Only
absence permits fallback. Use `config.firmware(name)` and copy what the
machine needs after load. See the
[synthetic native/export parity test](crates/retroflux-libretro-export/tests/fullpath.rs).

### Mount a disc image

Add [retroflux-disc](crates/retroflux-disc/README.md) at the same revision as
the SDK. Native and exported cores can share the same `Emulator::load`:

1. For CHD, pass `content.file` directly to `Chd::from_reader`. Do not reopen
   by name. Check `tracks()` against the system's layout, then read and validate
   the first required sector with `frame()`. Opening checks the container, not
   every hunk. See the [mount example](crates/retroflux-disc/README.md#reading-a-chd).
2. Keep the image in the machine. Map guest addresses to physical frames there.
   Start with synchronous reads; opt into `read_ahead` only if it helps.
   A host cache hit must not change the emulated drive's completion time.
3. For [CUE or playlists](crates/retroflux-disc/README.md#sets-and-cue),
   resolve companions through `RelativeFile`, not by joining unchecked paths.
   A native host can query a save key covering all mounted tracks with
   [`NativeSession::load_with_metadata(load, query)`](crates/retroflux-sdk/src/session.rs).
   A sampled save key is not a recording ID. To switch images at runtime,
   expose the mounted playlist through [disc control](docs/sdk-discs.md).

## Optional capabilities

See [authoring patterns](docs/authoring-patterns.md) for runnable examples,
shared codecs, [core workers](docs/authoring-patterns.md#lend-work-to-a-thread),
time, signal integration, conformance and native diagnostics.
On a rejected restore leave the live machine unchanged; session failure
alone doesn't guarantee this. Test it with [rejects_corruption](docs/conformance.md).
Once all rejection paths preserve the live machine, set `ATOMIC_RESTORE` to
`true` to keep the session playable after a rejected snapshot. Panics and
unannounced AV changes still end the session.

Cores that omit these hooks keep the original behavior. The SDK owns the
buffers and the host chooses storage locations. No file or C API is required
in an emulator.

- **Battery and RTC.** Set `SAVE_RAM_BYTES` and/or `RTC_BYTES` (each up to 16 MiB),
  or override `save_ram_bytes()` and `rtc_bytes()` for per-cartridge sizes.
  Each nonempty region starts zeroed. Override `init_save_ram(&self, bytes: &mut [u8])`
  or `init_rtc(&self, bytes: &mut [u8])` to supply power-on contents (for
  example, `bytes.fill(0xff)`). These hooks run once per load, **before** the
  host restores any saved bytes. An all-zero save is valid and replaces those
  defaults. Never infer a missing save from its contents on the first frame.
  Use `frame.save_ram()[index].get()` and `.set(byte)`
  during a frame. This storage survives reset and is independent of machine
  snapshots. `frame.rtc()` works the same way. Native hosts can pair `SaveRam`
  and `Rtc` with `GameFiles::ram` and `GameFiles::rtc`, after `SaveFolders::game`
  names the files and `GameFiles::claim` confirms which game owns them. The exporter exposes
  stable pointers for each nonempty region until unload. Import external edits
  before running the guest. For a whole region use `frame.copy_save_ram_into`
  and `frame.copy_save_ram_from`; for subslices use `read_cells(cells, dst)`
  and `write_cells(cells, src)`. Each transfer checks lengths before copying.
  To supply wall time separately, see [session clocks](docs/time.md#control-external-observations).
- **Discs.** Set `DISC_CONTROL` to `DiscControl::Fixed` for switching and
  initial insertion or `DiscControl::Editable` for [playlist edits](docs/sdk-discs.md).
  Implement `disc_drive()` for loads with media. Native hosts can check
  `session.supports_disc_edits()` without trying an edit.
- **Multiple components.** Declare `SUBSYSTEMS` and implement `load_subsystem`
  for [simultaneous slots](docs/sdk-subsystems.md), not a playlist. Each slot
  can have its own content mode, requirements and persistent memory IDs.
- **Core-native cheats.** Implement `Cheats` and return `Some(self)` from
  `Emulator::cheats()` (or return a separate cheat store).
  `set(index, enabled, code)` replaces one entry, including disabled codes.
  Parse before mutating: leave all state intact on rejection. `clear()` must
  remove every entry without failing or resetting the machine.
  [RetroArch clears and replays enabled codes](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/cheat_manager.c#L87-L102).
  Native hosts can check `session.supports_cheats()` without changing any codes.
  To edit codes, call `session.set_cheat(0, true, "CODE")?` and
  `session.clear_cheats()?`. With the default `None`, both return unsupported
  errors and the exported ABI calls do nothing. This is independent of
  frontend memory patching.
- **Memory observation.** Override `system_ram()` and `video_ram()` to expose
  [comparison channels](docs/diff.md). Keep each region's length and byte order
  fixed for the load. Native sessions borrow the bytes; the exporter copies
  them on each data query. These views are not persistent storage.
- **Live memory and achievements.** For retained views, return handles to the
  machine's actual buffers from `memory_layout()`. Native hosts retain
  `session.memory_map()?` and borrow `map.view(&session)?` for live-first
  reads. See [memory maps](docs/sdk-memory.md) for address translation and
  the explicit `achievements` declaration.
- **Machine snapshots.** Set `STATE_BYTES` or override `state_bytes()` (maximum
  256 MiB) and implement
  `serialize` and `unserialize` over exact-size byte slices. Use an explicit
  portable format, validate before mutation and never serialize pointers or
  Rust layout. Keep AV settings fixed. A zero size disables snapshots;
  `StatePortability::SameSession` disables persistent `SaveState` operations. All three storage sizes are sampled once after
  resolving startup choices and constructing the machine, and remain fixed for
  that load. Restoring an ordinary snapshot doesn't roll back SDK-managed RAM or RTC.
  The SDK stores clock bytes but doesn't interpret or advance them. See
  [RTC verification](docs/rtc-verification.md) for time-dependent routes.
  The [loader](docs/architecture.md#save-states) can handle changing snapshot
  sizes from third-party libretro cores; that doesn't change the SDK contract.
- **Execution and rollback.** `frame.execution()` reports host intent and
  pacing. Set `STATE_SUPPORT` beyond `Basic` only after verifying temporary
  snapshots. See [execution and state contracts](docs/sdk-execution.md) for
  output suppression, complete checkpoints and netplay readiness.
- **Options.** The SDK supports configurable cores. For Retroflux's own
  emulators, [reserve settings for player needs](docs/design.md#make-the-engineering-decisions);
  don't expose competing audio algorithms or accuracy levels.
  Declare static `CoreOption` entries in `OPTIONS` and handle
  `set_option` for live changes. Supply a
  unique nonempty key, a description without `;`, distinct nonempty values
  without `|`, and a default from that list. Use NUL-free strings. Hosts can
  change a selection between steps. Use at most **127** choices. The
  [header](crates/retroflux-libretro-sys/libretro.h#L8907-L8914) allows
  frontends to accept all 128 slots, as our importer does. We reserve the last
  slot for a terminator because RetroArch
  [v1 conversion](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_option_manager.c#L117-L130)
  and [option construction](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_option_manager.c#L971-L979)
  scan for one without checking the array bound.

  ```rust
  const OPTIONS: &'static [CoreOption] = &[
      CoreOption::new("model", "Model (reload)", "auto", &["auto", "color"])
          .labels(&["Automatic", "Color"])
          .startup_only(),
  ];
  ```

  Add `.info(text)` or `.category(key)` for a group in `OPTION_CATEGORIES`.
  Set overrides with `Load::content(content).options(&[("model", "color")])`.
  Inside `load`, `config.options()` contains every key once, in declaration
  order, including defaults. The SDK **does not** replay choices after load.
  If startup and live settings have the same effect, call `set_option` yourself
  for each pair as [Pulse](cores/pulse/src/lib.rs) does.

  The exporter negotiates v2, v1 or legacy definitions and polls for changes.
  It substitutes the default for a stale or non-UTF-8 response and leaves the
  selection alone for a missing response. Startup-only changes wait for the
  next load. Direct native requests reject invalid values.

  `NativeSession::set_options` validates the complete batch before delivery.
  Override `Emulator::set_options` to coalesce work. The default forwards
  each selection to `set_option`, including repetitions. The exporter reads
  all keys on [one global notification](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/runloop.c#L2675-L2727).
  `OptionUpdate::changed()` compares with the last frontend selection,
  not the restored machine. Don't discard retries for command-like settings.

- **Input and region.** Declare `INPUT_DESCRIPTORS` for control labels. The
  default `region()` is `Region::Ntsc`; override it for PAL machines. Timing
  always comes from `av_info()`, not the region.
- **Stereo audio.** For existing `[[i16; 2]]` buffers, use
  `frame.write_audio_pairs(&pairs)?` instead of building a vector of
  `StereoSample`. Both methods borrow native-endian left/right pairs. The
  exported batch callback can consume the same storage without repacking.
- **Software video.** For runtime buffers, use `present_rgb565`,
  `present_xrgb1555` or `present_xrgb8888` with a typed slice, width, height
  and stride in **pixels**. Final-row padding is optional. A bad slice
  layout can be retried. Both packed rows and slices must match the accepted
  raster exactly. A wrong raster, declared format or output type fails the step
  even if the error is ignored or video is suppressed. To change geometry, timing or sample rate
  during a frame, call `frame.configure(next)` **before** new output. Update
  your machine's `av_info()` only on success. Rejection leaves the old mode
  usable. An unannounced change is terminal. Reset, restore and option hooks
  must preserve the mode; queue changes for the next frame.
- **Controller rumble.** `frame.set_rumble(port, RumbleMotor::Weak, strength)`
  or `RumbleMotor::Strong` sets one motor on a zero-based port. Strength is
  a `u16` from 0 (stop) to 65535 (full). False means unconfirmed:
  [RetroArch can queue a change before returning a previous result](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/input/input_driver.c#L10820-L10876).
  Use one `MotorState` per motor to suppress repeats and retry on the next
  `submit`. Invalidate it on reset and restore; never serialize this host cache.
  Never make guest execution depend on the answer. Hosts opt in
  through `AvSink`, and must silence active motors on pause and teardown.
  If a host independently stops a motor, `AvSink::rumble_needs_refresh`
  can request the next nonzero submission even at unchanged strength.
  The export uses this on controller disconnect and reconnect. For bounded tests,
  `TestHost::load` records requests in `host.av.rumble()`.
- **Notifications.** `frame.message(text, frames)` returns false when the
  host doesn't offer messages. The libretro frontend prints to stderr.

[Pulse](cores/pulse/src/lib.rs) saves the next column in a one-byte snapshot.
Its separate battery byte counts frames modulo 256. Its `pulse_stride` option
chooses one or two columns per frame. For example, with a test host:

```rust
use retroflux_pulse::Pulse;
use retroflux_sdk::Content;
use retroflux_test_host::TestHost;

let mut host = TestHost::<Pulse>::load(Content::None).unwrap();
host.session_mut().set_option("pulse_stride", "2").unwrap();
host.run_frames(3).unwrap();
let state = host.capture_state().unwrap();
assert_eq!(state, [6]);
host.run_frames(1).unwrap();
host.restore_state(&state).unwrap();
assert_eq!(host.capture_state().unwrap(), [6]);
assert_eq!(host.save_ram().unwrap(), [4]); // The fourth frame still counts.
```

For a fresh-load test, copy `host.save_ram()?` and `host.rtc()?` into a new
test host with `restore_save_ram(&ram)?` and `restore_rtc(&rtc)?`. If resuming
a snapshot, call `restore_state(&state)?` last, as the CLI does. See the
[round-trip test](crates/retroflux-test-host/tests/persistence.rs).

## Export a libretro core

Keep the emulator as a normal Rust library. Put the C entry points in a separate
`cdylib` so native users do not link global `retro_*` symbols. Copy the
[Pulse wrapper manifest](cores/pulse-libretro/Cargo.toml), changing the package
name and emulator dependency. Its [entire adapter](cores/pulse-libretro/src/lib.rs)
inherits `Emulator::VIDEO` with `export_core!(retroflux_pulse::Pulse)`.
For fixed-format software, use `Video::software` and the same one-argument
macro. If the native format is undeclared, specify it in the wrapper as in
[the RAM-view example](crates/retroflux-libretro-export/examples/ram_views.rs).

Invoke it **once** in a dedicated library that owns all 25 libretro symbols.
The format (`Rgb565`, `Xrgb8888` or `Xrgb1555`) must match every submitted
frame. Only a successful in-frame negotiation may change the mode.
Use NUL-free metadata and list extensions without dots. The wrapper
negotiates no-content support at registration and the device or pixel format
at load. A hardware context becomes usable only after the frontend reset.
A null game means no content; a non-null game supplies bytes unless the core
opts into [full-path content](#full-path-content-and-firmware).
The frontend reads AV settings with `retro_get_system_av_info` after loading.

```sh
mise exec -- cargo build --locked -p retroflux-pulse-libretro
mise exec -- cargo test --locked -p retroflux-libretro-export
```

The debug library is `target/debug/libretroflux_pulse_libretro.dylib` on macOS,
`target/debug/libretroflux_pulse_libretro.so` on Linux or
`target/debug/retroflux_pulse_libretro.dll` on Windows.

Check the [compiled export](docs/export-conformance.md) with
`retroflux-lab conformance` and generate its RetroArch `.info` file with
`retroflux-lab core-info`. These complement the
[native conformance checks](docs/conformance.md); neither replaces replay
against a reference or loading the release artifact in both frontends.

The frontend must make stateful calls synchronously on one thread, without
reentry, and keep callbacks valid through `retro_deinit`. During a full AV
change, the exporter also answers RetroArch's nested no-content probe
without replacing the live environment callback. The exporter polls
once per frame, forwards device queries, and prefers interleaved stereo batches
with a single-sample fallback when no batch callback is installed.

- `frame.joypad(port)` uses a negotiated mask or queries the 16 buttons
  individually. A disconnected port reads as neutral. For consecutive joypad
  ports starting at zero, declare labels in `INPUT_DESCRIPTORS`. Return extra
  pad names from `joypad_subclasses()` and implement `set_joypad_subclass` to
  switch the selected port. `None` restores the loaded default. The exporter
  advertises RetroPad plus the loaded system's choices and retains host
  selections across loads. Following [RetroArch's port setup](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/command.c#L1220-L1275),
  selection uses full device IDs (257 and 513 for subclasses 0 and 1), but
  polling still uses the base joypad device.
- For pads with analog axes or gaps, set `Emulator::JOYPAD_PORTS` in physical
  order, e.g. `&[JoypadPort::Pad("Dreamcast Controller"), JoypadPort::Disconnected]`.
  Give every pad at least one button descriptor. The layout advertises choices;
  it does not rewire the machine. The exporter keeps each nested list alive for
  [frontends that shallow-copy ports](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/runloop.c#L4219-L4261).
- For unchanged video, try `frame.repeat_frame()`. Loading, resetting, restoring
  state, applying a live option or accepting a new AV configuration requires
  a fresh presentation before a repeat. Draw a new frame if it returns
  false, including the first presentation and after exported mode changes.
- A frontend may consume fewer stereo frames than submitted. The exporter
  forwards the count without buffering or retrying. `frame.write_audio` reports
  a short write as an error; propagating it with `?` ends the session, even
  when the frontend was only temporarily unable to accept audio.

Shutdown, a core error, an unwinding core panic or a detected callback
contract violation stops stepping and requests frontend shutdown.
After clean shutdown, the exporter ignores reset and rejects unserialization
but still allows final reads. Unload and deinitialize before starting a fresh
session. Only run trusted native code: panic containment cannot protect against invalid C pointers,
foreign exceptions or aborts.

Keep [the independent diagnostic core](tests/test-core) separate from this SDK
and exporter: otherwise a shared ABI error could hide a frontend bug. See the
[oracle procedure](docs/compatibility.md).

### Export variable video geometry

By default, libretro's base and maximum dimensions both follow the exact SDK
mode. If a machine can change its dot count without changing the nominal
picture size, reserve the largest framebuffer and fix just the relevant base
axis. For example, declare the SNES viewport alongside the native machine:

```rust
pub const EXPORT_GEOMETRY: retroflux_sdk::VideoGeometry =
    retroflux_sdk::VideoGeometry::bounded(512, 239).with_base_width(256);
```

Share it with the [parity check](docs/native-comparison.md#test-a-native-core-against-its-export)
and use it in the export crate:

```rust
retroflux_libretro_export::export_core!(native_core::Core, geometry = native_core::EXPORT_GEOMETRY);
```

Use the same `Core` for both hosts. Call `frame.configure`
with the **actual** width before presenting 256 or 512 dots. Width alone
needs no frontend callback. The base height still follows the accepted
224- or 239-line mode. Request width first and overscan separately so a
frontend rejecting overscan can still receive 512×224 pixels. The emulator
must crop or pad to the last accepted height; the exporter never resizes.
Changes only to base dimensions or aspect ratio use `SET_GEOMETRY` so the
frontend can adjust its viewport without restarting its drivers during
`retro_run`. Changes to maximum dimensions, frame rate or sample rate require
`SET_SYSTEM_AV_INFO`. Rejection leaves the whole previous mode in force;
the exporter does not retry a rejected viewport as a full driver reset.

If a startup option raises the internal resolution, declare bounds for the
ordinary resolution and return the multiple from `Emulator::video_scale`. The
exporter samples it once after a configured load and multiplies both maxima
for that load. Base dimensions stay nominal, and other loads are unaffected.

`with_base_height` fixes the other axis when needed. Bounds must be nonzero
and cover the base dimensions. An oversized initial mode fails load; an
oversized `configure` returns false. Every frame must match the accepted
SDK size and format, not just fit the framebuffer. Keep ABI tests, but call
the generated symbols through `unsafe extern "C"` declarations rather than
`super::retro_*` Rust paths, as in `crates/retroflux-libretro-export/tests/geometry.rs`.
