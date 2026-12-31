# Desktop GL negotiation and lifetime (P12)

Keep **GL Core** and **legacy OpenGL** distinct. Accept one successful
hardware request per load. Keep the device across a guest reset, not across
sessions. If a transfer reports context loss, fail that session rather than
retrying the same target or deleting its names.

## Which context can we promise?

The [libretro header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L7110-L7124)
defines `OPENGL` as GL 2.x or a later compatibility context. `OPENGL_CORE`
requests a versioned core profile. A newer core profile need not implement
fixed-function drawing. Neither GLES nor a successful symbol lookup proves
legacy support.

RetroArch 1.22.2 (`69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576`) reports
[different preferences for `gl` and `glcore`](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2226-L2272).
Its [driver check](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L727-L755)
can admit a legacy request with either driver. It [validates and copies the callback](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2274-L2336);
that is not proof of the profile ultimately created. This is a source
comparison, not paired execution.

Retroflux's [EGL path](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware.rs)
requests Core 3.3 or higher, including for the Wayland worker. The
[CGL path](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/macos.rs) selects
4.1 Core. The SDK's `GlRequirements::core` and
[`GlContext::load`](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-graphics/src/gl.rs) likewise require
Core. Don't map legacy to Core or advertise compatibility. Revisit with a
legacy-only core and a separate platform probe that verifies compatibility
drawing into our FBO, packed attachments, readback and presentation. A
loader-only backend would not add a legacy SDK renderer.

The [loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/environment.rs) lets a
core retry after rejection during load, but won't replace an accepted
context or overwrite a second descriptor. This protects the selected device
and its callbacks; the core need not have initialized frontend output slots.
It is our ownership rule, not an inference that the ABI forbids retries.

## Reset, loss and caching

- **Guest reset** uses the [same worker command](../crates/retroflux-frontend/src/playback/worker/transport.rs)
  and [session](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs). Invalidate
  retained video, call `retro_reset` and refresh AV, not `context_reset`.
  Native `OffscreenVideo` keeps the generation for a session and replaces
  the FBO on resize only after a complete replacement exists.
- **Controlled close** calls the optional core destroy hook while current,
  releases the hardware, then unloads content and deinitializes. Registration
  alone does not earn a destroy callback. For the opposite direction, the
  [SDK exporter](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/src/ffi.rs) handles a
  frontend's repeated `context_reset` without destroy as [loss](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L7151-L7229):
  abandon the old renderer without driver cleanup, even if recreation fails.
- **Detected loss** is terminal in the loader. The old transfer error drain
  discarded a single `GL_CONTEXT_LOST` like an ordinary stale `INVALID_ENUM`.
  With the next query returning `NO_ERROR`, readback incorrectly succeeded.
  The target now remembers loss across transfer attempts. No fallback read,
  rebind, core destroy callback or explicit target-name deletion follows;
  the platform context still gets released. The shared check covers desktop
  and GLES readback, GLES copy, GL mailbox preflight and [external-memory
  interop](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/interop.rs).
  [Injected errors](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/interop/tests.rs)
  exercise loss during import, wait, copy and signal. This does not
  detect every possible reset, poll robustness extensions, or recover a
  Wayland compositor or an in-flight interop operation.
- **Cache only on a proven video restart.** `cache_context` is a hint, not
  permission to retain a device after loss or unload. RetroArch [sets the hint during driver reinit](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_driver.c#L4439-L4454);
  GLX can [retain](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers_context/x_ctx.c#L174-L196)
  and [acknowledge reuse](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers_context/x_ctx.c#L849-L856),
  [suppressing reset](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/retroarch.c#L1560-L1569).
  No equivalent driver restart is needed for our guest reset or resize.
  Add no cache. Reconsider only for a measured same-session video restart
  that preserves the owner thread, device, share group and live core names.

## Evidence and reproduction

Retroflux `1cf69a3` plus these changes, Rust 1.99.0 release, Apple Silicon
macOS, offscreen CGL. Six loader tests, one generated-ABI test and one
Pulse comparison passed:

- [Negotiation and transfer](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/tests.rs):
  automatic and forced Core both rejected legacy, accepted Core, rejected
  replacement and returned a real core profile. Injecting one loss through
  `glGetError` on a live target failed the regression before the fix and
  passed afterward. This was not a physical GPU reset.
- [Offscreen ownership](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/offscreen.rs):
  oversized replacement failed with the old target readable; after successful
  resize, GL no longer recognized the old FBO or either renderbuffer.
  Separate sessions got distinct generations.
- [Export callbacks](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/tests/hardware.rs):
  mocked GL queries, repeated loss, failed replacement, repeated destroy,
  AV changes and guest reset. Three consecutive creates ending in failure
  produced shutdown and no stale renderer destroy.
- [Pulse](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/cores/pulse-libretro/tests/graphics.rs): 20 steps, software vs
  native and exported Core 3.3, including restore and guest reset. Pixels,
  audio, RAM and state matched; native generation stayed stable. CGL logged
  `gldCopyBufferSubData: NEEDS IMPLEMENTATION` once. The separate macOS
  [Lab worker comparison](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/apps/retroflux-lab/tests/diff.rs) checks repeated
  and updated images, not driver lifetimes; it was not run here.

Linux verification **not run locally**. From the [SDK checkout](https://github.com/nchapman/retroflux-sdk) with Mesa
surfaceless EGL 1.5, desktop GL 3.3+, GLES and pbuffers:

```sh
export CARGO_BUILD_JOBS=2 CARGO_PROFILE_RELEASE_DEBUG=0
cargo test --release --locked -p retroflux-libretro --features gl,gles --lib loader::hardware:: -- --include-ignored --test-threads=1
cargo test --release --locked -p retroflux-libretro-export --features gl --test hardware
cargo build --release --locked -p retroflux-pulse-libretro --features gl
cargo test --release --locked -p retroflux-pulse-libretro --features gl --test graphics -- --ignored --nocapture --test-threads=1
```

For the Linux GPU path use a matching GL/Vulkan device with external
memory and semaphore FD support, not software GL:

```sh
WGPU_BACKEND=vulkan cargo test --release --locked -p retroflux-libretro --features gl,gles,gpu --lib loader::hardware:: -- --include-ignored --test-threads=1
```

These targeted tests do not replace the [windowed presentation gate](hardware-bench.md#presentation-gate).
No live Wayland, handheld, performance or game compatibility result is implied.
