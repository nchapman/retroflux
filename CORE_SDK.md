# Writing a native Rust core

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

## Add a core

1. Add a Rust library under `cores/` (already a workspace glob). Start with
   [Pulse's manifest](cores/pulse/Cargo.toml), changing the package name. Depend
   on `retroflux-sdk` normally and `retroflux-test-host` only for tests/examples.
2. Implement [`Emulator`](crates/retroflux-sdk/src/lib.rs) on the machine state.
   Describe the core in `INFO`. Load from `Content::Bytes` or opt into
   `Content::None`. Copy anything needed beyond that call. Empty bytes are not
   the same as no content. Return a descriptive error for invalid input.
3. Report geometry and timing in `av_info`. Advance one frame in `run_frame`.
   Query `frame.input(port, control)`, submit packed native-endian rows via
   `frame.present(Pixels::Rgb565(&rows))` and send stereo frames with
   `frame.write_audio(&samples)?`. `Xrgb1555` also takes `u16` words;
   `Xrgb8888` takes `u32`. Dimensions and pitch come from the array type.
4. Implement `reset` to restore machine state with the same content. Test with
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

## Lifecycle and boundaries

`NativeSession<E>` implements the runtime's `Session`. It configures the host
before the first frame and again after reset. Reset must preserve the AV mode;
a change ends the session immediately. A zero-frame budget does not configure the host.
Use the same host services for the lifetime of the session. Each frame polls
input once before calling the core. `FrameContext` borrows those services only
for that call. The SDK treats rejected configuration, short audio writes
propagated by the core, and core errors as terminal. `Step::Shutdown` also ends
the session. Load a new machine rather than resuming an ended one.

`TestHost<E>` wires the session to `run_steps`, scripted input, last-frame
capture, accumulated stereo samples and AV history. Reset retains observations
and queued input. Use bounded runs: audio history grows with the frame count.
The SDK itself never depends on the test host or platform crates.

## Optional capabilities

Cores that omit these hooks keep the original behavior. The SDK owns the
buffers and the host chooses storage locations. No file or C API is required
in an emulator.

- **Battery RAM.** Set `SAVE_RAM_BYTES` (maximum 16 MiB). The session allocates
  zeroed bytes once. Use `frame.save_ram()[index].get()` and `.set(byte)`
  during a frame. This storage survives reset and is independent of machine
  snapshots. A native host can use the `SaveRam` contract with `SaveFile`.
- **Machine snapshots.** Set `STATE_BYTES` (maximum 64 MiB) and implement
  `serialize` and `unserialize` over exact-size byte slices. Use an explicit
  portable format, validate before mutation and never serialize pointers or
  Rust layout. Keep AV settings fixed. The SDK exposes `SaveState` to hosts;
  a zero size means unsupported.
- **Options.** Declare static `CoreOption` entries in `OPTIONS` and handle
  `set_option`. Defaults are applied after load, before stepping. Supply a
  unique nonempty key, a description without `;`, distinct nonempty values
  without `|`, and a default from that list. Use NUL-free strings. Hosts can
  change a selection between steps. The exporter uses legacy `SET_VARIABLES`
  for compatibility and polls for updates. If a frontend returns a stale or
  non-UTF-8 choice, the exporter uses the declared default. A missing response
  leaves the selection alone. Direct native requests still reject invalid values.

[Pulse](cores/pulse/src/lib.rs) saves the next column in a one-byte snapshot.
Its separate battery byte counts frames modulo 256. Its `pulse_stride` option
chooses one or two columns per frame. For example, with a test host:

```rust
use retroflux_pulse::Pulse;
use retroflux_sdk::Content;
use retroflux_test_host::TestHost;

let mut host = TestHost::<Pulse>::load(Content::None).unwrap();
host.session().set_option("pulse_stride", "2").unwrap();
host.run_frames(3).unwrap();
let mut state = [0];
host.session().serialize(&mut state).unwrap();
assert_eq!(state, [6]);
assert_eq!(host.session().battery()[0].get(), 3);
```

## Export a libretro core

Keep the emulator as a normal Rust library. Put the C entry points in a separate
`cdylib` so native users do not link global `retro_*` symbols. Copy the
[Pulse wrapper manifest](cores/pulse-libretro/Cargo.toml), changing the package
name and emulator dependency. Its [entire adapter](cores/pulse-libretro/src/lib.rs)
is a single invocation of the [exporter](crates/retroflux-libretro-export):

```rust
retroflux_libretro_export::export_core!(retroflux_pulse::Pulse, Rgb565);
```

Invoke it **once** in a dedicated library that owns all 25 libretro symbols.
The format (`Rgb565`, `Xrgb8888` or `Xrgb1555`) must match every submitted
frame. Keep geometry and timing fixed for the loaded content, including after
reset. Use NUL-free metadata and list extensions without dots. The wrapper
negotiates no-content support at registration and the software format at load.
A null game means no content; a non-null game supplies bytes, not a path.
The frontend reads AV settings with `retro_get_system_av_info` after loading.

```sh
mise exec -- cargo build --locked -p retroflux-pulse-libretro
mise exec -- cargo test --locked -p retroflux-libretro-export
```

The debug library is `target/debug/libretroflux_pulse_libretro.dylib` on macOS,
`target/debug/libretroflux_pulse_libretro.so` on Linux or
`target/debug/retroflux_pulse_libretro.dll` on Windows.

The frontend must make stateful calls synchronously on one thread, without
reentry, and keep callbacks valid through `retro_deinit`. The exporter polls
once per frame, forwards joypad controls, and prefers interleaved stereo batches
with a single-sample fallback when no batch callback is installed.

- Present a complete frame on every step, even if the pixels are unchanged.
  The exporter does not negotiate duplicate frames or replay missing video.
- A frontend may consume fewer stereo frames than submitted. The exporter
  forwards the count without buffering or retrying. `frame.write_audio` reports
  a short write as an error; propagating it with `?` ends the session, even
  when the frontend was only temporarily unable to accept audio.

Shutdown, a core error, an unwinding core panic or a detected callback
contract violation stops stepping and requests frontend shutdown.
Unload and deinitialize before starting a fresh session. Only run trusted
native code: panic containment cannot protect against invalid C pointers,
foreign exceptions or aborts. The exporter does not provide cheats, special
loading, hardware rendering or memory regions other than save RAM.

Keep [the independent diagnostic core](tests/test-core) separate from this SDK
and exporter: otherwise a shared ABI error could hide a frontend bug. See the
[oracle procedure](docs/compatibility.md).
