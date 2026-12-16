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
before the first frame and again after reset. A zero-frame budget does neither.
Use the same host services for the lifetime of the session. Each frame polls
input once before calling the core. `FrameContext` borrows those services only
for that call. The SDK treats rejected configuration, short audio writes
propagated by the core, and core errors as terminal. `Step::Shutdown` also ends
the session. Load a new machine rather than resuming an ended one.

`TestHost<E>` wires the session to `run_steps`, scripted input, last-frame
capture, accumulated stereo samples and AV history. Reset retains observations
and queued input. Use bounded runs: audio history grows with the frame count.
The SDK itself never depends on the test host or platform crates.

## Native versus libretro

Native cores are linked as Rust libraries, not dynamically loaded Rust plugins.
The first SDK supports fixed packed software frames and synchronous execution.
Path-based loading, variable-sized buffers, optional save-state traits and
exported cores are future work.

After phase 1 pins the ABI, phase 2 will use the [export crate](crates/retroflux-libretro-export)
to wrap Pulse as a standard libretro `cdylib`. The same `Emulator` implementation
will run natively and through Retroflux's loader. Compare those outputs locally
before testing the exported binary in RetroArch in phase 3. Advanced export
features such as save states and options remain in phase 7.

Keep [the independent diagnostic core](tests/test-core) separate from this SDK
and exporter: otherwise a shared ABI error could hide a frontend bug. See the
[oracle procedure](docs/compatibility.md).
