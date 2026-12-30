# Hardware video for Rust cores

Render directly with **GL Core or Vulkan on macOS and Linux**, or
**OpenGL ES 2.0–3.2 on Linux**.
The host selects among the renderers you register. The base [SDK](../CORE_SDK.md)
and [host contract](../crates/retroflux-core/src/graphics.rs) have no driver
dependencies. Software-only cores need no hardware renderer.
See the [GLES design](sdk-gles-plan.md) for the wire format and upstream sources.

**Share the lifecycle, not a drawing language.** The SDK arranges a usable
device, calls the core's renderer and hands the result to the host. No SDK
commands, shader language or per-draw translation. Targeting multiple APIs can
mean writing multiple renderers. Software fallback is optional.

## Start with Pulse

[Pulse](../cores/pulse/src/lib.rs) is our ROM-free reference core. Its default
build is software-only. To exercise the device adapters and the export, run:

```sh
mise run sdk:graphics
mise exec -- cargo run --release --locked -p retroflux-window --example custom_player --features sdk-graphics -- --smoke
```

Enable `gl`, `gles` or `vulkan` on `retroflux-graphics` in your core and on
`retroflux-libretro-export` in your wrapper. Follow the [Pulse manifest](../cores/pulse/Cargo.toml)
for conditional registration and its [separate libretro package](../cores/pulse-libretro/Cargo.toml)
for feature forwarding. With GL Core and Vulkan enabled the declaration is:

```rust
use retroflux_graphics::{gl::GlContext, vulkan::VkContext};
use retroflux_sdk::{Output, PixelFormat, Renderers, Video};

const DISPLAY: Renderers<Bar> = Renderers::new()
    .with::<GlContext, PulseGl>()
    .with::<VkContext, PulseVk>()
    .or_pixels(PixelFormat::Rgb565);

// In impl Emulator for Pulse:
const VIDEO: Video = DISPLAY.video();

// In run_frame, after sampling input:
let bar = Bar { column: self.column, reverse };
match frame.output() {
    Output::Hardware => frame.render(&DISPLAY, &bar)?,
    Output::Pixels => bar.present_rgb565(frame)?,
}
// Generate audio and advance the machine once, regardless of renderer.
```

A hardware-only core omits `or_pixels` and calls `render` directly. `Bar`
is Pulse's picture type, borrowed only for the call. A larger core can use its
video chip as the picture type and pass `&self.video` without copying VRAM
or building a display list. The type must be `'static`, not the reference.
The [wrapper](../cores/pulse-libretro/src/lib.rs) uses
`retroflux_libretro_export::export_core!(retroflux_pulse::Pulse);` for all
builds. The one-argument form inherits the registered backends and pixel
format. An explicit format cannot add or change a hardware core's fallback.

### Same hooks, different targets

Implement `Renderer<GlContext, Bar>` or `Renderer<VkContext, Bar>`. See the
working [GL renderer](../cores/pulse/src/gl.rs) and [Vulkan renderer](../cores/pulse/src/vk.rs).

| Hook | GL Core | Vulkan |
| --- | --- | --- |
| `REQUIREMENTS` | `GlRequirements::core(3, 3)`, depth/stencil and origin | `VkRequirements::GRAPHICS` or `GRAPHICS_COMPUTE` on one Vulkan 1.1 queue; no optional device features assumed |
| `create` | Current context and resolved `glow` entry points | Borrowed `ash` instance, physical device, device and graphics family |
| `render` | Bind the current `GlFrame` framebuffer and draw its active extent | Record directly in the primary command buffer supplied by `VkFrame` |
| `destroy` | Release owned resources with the original context current | Release renderer-owned resources after retirement |

The [Vulkan adapter](../crates/retroflux-graphics/src/vulkan.rs) supplies a
top-down RGBA8 UNORM image per sync slot. Enter and return outside a render
pass with the image in `COLOR_ATTACHMENT_OPTIMAL`. Synchronize your own draws.
Don't submit the buffer yourself. Key framebuffer caches by `slot()` and
`target_id()`; a resize can replace the image in a slot. Arbitrary output
images and custom extension negotiation aren't supported.

The [GL adapter](../crates/retroflux-graphics/src/gl.rs) supplies a borrowed
draw FBO per fresh frame. Never cache it or swap the host window. Both
adapters scope the target to the owner thread and draw call. Raw driver
calls are still unsafe: don't retain borrowed handles beyond their lifetime,
delete host objects or bypass queue rules. The SDK can't validate arbitrary
driver commands after the fact.

### OpenGL ES

Use [`GlesContext`](../crates/retroflux-graphics/src/gles.rs) instead of
`GlContext`. A renderer's minimum is part of its declaration:

```rust
use retroflux_graphics::gles::{GlesContext, GlesFrame};
use retroflux_sdk::{GlesRequirements, GlesVersion, GraphicsError, Renderer};

impl Renderer<GlesContext, Picture> for Basic {
    const REQUIREMENTS: GlesRequirements = GlesRequirements::new(GlesVersion::Es20);

    fn create(context: &GlesContext) -> Result<Self, GraphicsError> {
        Self::allocate(context.gl())
    }

    fn render(&mut self, frame: GlesFrame<'_>, picture: &Picture) -> Result<(), GraphicsError> {
        self.draw(frame.gl(), frame.framebuffer(), frame.extent(), picture)
    }
}
```

`Basic`, `Picture`, `allocate` and `draw` belong to your core. Release owned
objects in `destroy`. See [Pulse](../cores/pulse/src/gles.rs) for complete
working code. Register with `.with::<GlesContext, Basic>()`. Add a higher
tier first if you want it tried first. The six slots allow one GL Core,
one Vulkan and one each of `Es20`, `Es30`, `Es31` and `Es32`. Repeating a
minimum with different attachments isn't a separate tier. Stencil implies
depth. The default origin is bottom left.

A 3.2 device can run a 3.1 declaration. The declaration selects the renderer
for both work and draw; inspect `context.gl().version()`, extensions and limits
for optional acceleration. Don't assume ES 3 calls are available on ES 2.
The borrowed draw target can change, including to framebuffer zero.

### Work before presentation

If the guest needs GPU results **during** a step, use `with_renderer` before
`render` or `repeat_frame`. Skip this entirely for simple display renderers.
For example, a Vulkan-only implementation can resolve a texture into emulated
memory, resume the CPU, then draw:

```rust
let pixels = frame.with_renderer(&DISPLAY, |mut access| {
    let rebuild = access.invalidated();
    let (gpu, context) = access.get::<VkContext, PvrVk>()
        .ok_or("expected the registered PVR renderer")?;
    if rebuild {
        gpu.reload(context, &self.vram)?;
    }
    gpu.resolve_texture(context, &self.scene)
})?;
self.vram.write_texture(&pixels);
self.resume_cpu();
frame.render(&DISPLAY, &self.scene)?;
```

`PvrVk`, its methods and the guest data are core-defined, not SDK commands.
For multiple backends, branch on the matching `get` once per batch, as in
[Pulse](../cores/pulse/src/lib.rs). The borrow can't escape the callback.
Make as many visits as needed, even in steps with no new display image.
The same renderer handles the final draw. A work visit neither consumes a
display slot nor makes a previous picture repeatable.

- `access.invalidated()` marks the **first work visit** on a device or after
  reset, restore, a live option or accepted AV change. This is independent of
  the draw target's `invalidated()`, which stays true until a fresh picture.
  Don't overwrite the results of intermediate work when redrawing.
- GL runs with the owning context current. Use private buffers or attachments
  and restore changed state. Don't draw to the frontend framebuffer here.
- On Vulkan, allocate your own command pool for `context.family()`. Use
  `unsafe { context.submit(&submits, fence)? }` to enqueue work immediately.
  The host locks the shared queue for submission only. The renderer supplies
  barriers, keeps resources alive and waits on its own fence if the guest
  needs the result now. Never submit the final `VkFrame` buffer yourself.
- Keep guest-visible state recoverable outside the renderer. Save operations
  don't acquire a graphics context. Return results to the machine before a
  step ends if they cannot be reconstructed. Discarding a display image does
  **not** undo submitted commands, VRAM writes or guest execution.

This distinction follows Flycast's [render-to-texture and optional VRAM
writeback](https://github.com/flyinghead/flycast/blob/6c97987589022eb883dcdc02c02ed69f1c44d247/core/rend/vulkan/drawer.cpp#L529-L578)
and Beetle PSX's [conditional guest readback](https://github.com/libretro/beetle-psx-libretro/blob/0e58788ab10521f18a96c5b0a956589044a7c6c1/mednafen/psx/gpu_raster.h#L597-L646).
Neither policy belongs in the frontend.

### Initialization and management

The SDK owns one renderer instance per live device generation. It handles
selection and callback ordering so the emulator never needs an
`Option<Renderer>` initialization check in its frame loop.

| Event | SDK behavior | Author responsibility |
| --- | --- | --- |
| Load | Read requirements without creating graphics objects in `Emulator::load`. Keep native metadata and zero-step loads device-free. | Declare what each implementation needs, not what the player should pick. |
| Attach | Choose a compatible backend automatically. Call `create` once on the owner thread after the context is usable, before guest input or execution. | Create persistent resources. On error, clean up partial allocations while the device is valid. |
| Fresh frame | Acquire a valid target for the current extent, call `render` once and publish on success. | Issue direct API commands. Don't swap, present the window or advance the guest again. |
| Repeat or UI redraw | Reuse a valid retained game image. A redraw doesn't step the guest. If `repeat_frame()` returns false, draw normally. | Don't rely on previous target contents. |
| Resize | Reacquire targets as needed. A window resize does not reset the machine or recreate every pipeline. | Use the supplied extent. Request emulated AV changes through `frame.configure`. |
| Guest reset, restore or option change | Invalidate stale output and signal that cached machine data must be refreshed. Keep a healthy device. | Rebuild derived data from guest state; don't serialize graphics handles. |
| Controlled teardown | Stop new frames, retire in-flight work and call `destroy` once while the original context is valid. | Release only renderer-owned resources. |
| Unexpected context loss | Invalidate the old generation and repeat history. Abandon invalid handles, then call `create` on a valid replacement or fail the session. | Never issue driver calls from unconditional Rust `Drop`. CPU bookkeeping must be droppable even without a live device. |

For GL, reset without destroy means **no driver cleanup of old names**.
For Vulkan, distinguish a lost device from a revoked frontend interface;
follow the owner's permitted cleanup operations. Resource wrappers must
support this distinction, not rely on leaking the entire renderer.
Device recreation must not advance or reset the machine. If GPU results
affect guest-visible memory, the emulator must preserve those semantics
through save, restore and recovery; a presentation cache is not guest state.

A core that draws on the GPU only when a player asks can return `false` from
[`Emulator::wants_hardware`](../crates/retroflux-sdk/src/lib.rs) after loading.
That load then uses the pixel fallback without opening a device; without a
declared fallback it fails. The default is `true`. The choice holds until the
next load.

Fallback is allowed only before committing to hardware, only for declared
alternatives, and never by rerunning a guest step. A readback is a transport
choice, not software emulation. Report the failed phase, backend, required
and available capabilities, and driver error. For example:

```text
offscreen: Vulkan unavailable: not enabled for this host; selected pixels
Console requires hardware video ([Vulkan]); no compatible graphics provider
```

### When the device runs on the CPU

In your renderer's `create`, check
`context.acceleration() == retroflux_graphics::Acceleration::Software`.
This works on `VkContext`, `GlContext` and `GlesContext`. Vulkan uses the
selected physical device's type and name. GL uses the current renderer
string. Known software names such as llvmpipe override hardware hints.
Treat `Unknown` as inconclusive, not a reason to reject a device.
Recheck on each context generation.

If your emulator's CPU rasterizer is faster, choose it **inside** the
renderer. For a fresh frame, upload the software picture to a
texture and draw it into the supplied framebuffer or Vulkan target. Keep
the same frame, synchronization and repeat contract. Do not return a
creation error to request `or_pixels`: after acceptance the frontend
expects hardware frames or duplicates. The SDK reports the device; it
doesn't switch the frontend or generate an upload pass for you.

For example, choose between two core-provided implementations at creation
time, not on each draw (illustrative GL renderer):

```rust,ignore
fn create(context: &GlContext) -> Result<Self, GraphicsError> {
    use retroflux_graphics::Acceleration;
    if context.acceleration() == Acceleration::Software {
        Ok(Self::Upload(CpuUpload::new(context)?))
    } else {
        Ok(Self::Native(GpuRasterizer::new(context)?))
    }
}
```

Both paths must honor the target lifetime and orientation. Never rerun
guest-visible work on redraw or upload again for a duplicate.

`Presenter::new` keeps wgpu's compatible adapter, even on software-only
machines. To opt into the desktop policy, use `Presenter::with_adapter_policy`
with `AdapterPolicy::PreferAccelerated`. This controls the window, not the
core's renderer.

The [desktop UI and headless CLI](cli.md#video-output) decline known software devices
*before* accepting a request. Exports must honor the external frontend's
choice. RetroArch 1.22.2 can [retry with a null GPU or use default creation](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L631-L690);
declining device creation isn't a way to renegotiate the video API.

To reproduce the pre-acceptance check on Linux with Mesa and lavapipe,
set `VK_DRIVER_FILES` to the installed lavapipe ICD manifest (the filename
can include an architecture suffix). The test checks both refusal before
commitment and Vulkan-first selection when software drivers are allowed:

```sh
LIBGL_ALWAYS_SOFTWARE=1 EGL_PLATFORM=surfaceless \
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json \
cargo test --release --locked -p retroflux-libretro --features gpu,gles,vulkan \
  --lib software_devices_are_opt_in -- --ignored --nocapture
```

## One host contract

```text
Rust core → SDK renderer ────┐
                             ├─ game image ─┬─ capture / Lab
C core → libretro adapter ───┘              └─ effects → UI → display

Same Rust core → SDK renderer → export adapter → external frontend's device
```

When Retroflux runs its own export, both adapters participate but only the
host composes. Existing imported C cores keep issuing their own commands.

[`VideoSink::graphics`](../crates/retroflux-core/src/video.rs) defaults to
`None`. Hosts that return a provider keep it alive across frames.
[`NativeSession::step_with`](../crates/retroflux-sdk/src/session.rs) checks the
binding and generation before polling input in normal, observed and exported
execution. Forward `Graphics::work` synchronously to `Driver::work` with
the device current. Pass the active queue requirements and a serialized
submission callback to `VkContext::new`. The provider publishes a fresh
hardware image or repeat only after the emulator, observer and AV checks
succeed. Errors suppress publication, not GPU writes: GL may already have
modified the frontend's framebuffer. Software submissions keep their existing
synchronous behavior. A wrong output, declared format or raster is terminal,
even if the core ignores it.

Native hosts can pass an owned GPU lease to
[`FramePublisher`](../crates/retroflux-video/src/software/channel.rs) via
[`submit_external`](../crates/retroflux-core/src/video.rs). The publisher
retains the unfiltered image for pause, previews and capture. Effects and UI
apply only at display time. The exporter uses the same renderer lifecycle,
but hands the result to the frontend over the C ABI. Neither the exporter
nor the core depends on the loader.

### Connect a host

The [offscreen adapter](../crates/retroflux-libretro/src/loader/offscreen.rs)
lives alongside the existing device owners in `retroflux-libretro`. Enable the
matching `gl`, `gles` or `vulkan` feature. It needs no window, C callbacks or dynamic
core. Wrap a pixel consumer for the existing [streaming test host](../crates/retroflux-test-host/src/lib.rs):

```rust
let video = OffscreenVideo::new(FrameRecorder::default());
let mut host = TestHost::<Pulse>::load_streaming(Content::None, video, audio)?;
host.run_frames(1)?;
let api = host.video.backend();
let image = host.video.inner().last_frame().expect("Pulse submitted a frame");
```

Device creation is lazy. Without a GPU connection, hardware frames are read
back as XRGB8888. Inspect
`backend()` and `readbacks()` so a software fallback cannot masquerade as
GPU evidence. For playback, wrap the publisher with
`player.map_video(OffscreenVideo::new)`. On Linux and macOS enable `gpu` on the
adapter and `retroflux-video`, then call
`player.video_sink_mut().connect_gpu(presenter.gpu_context(), false)?`
before stepping. Use `true` in tests to require GPU transfer for hardware
cores. A declined
lease can be read back in automatic mode; this is not a switch to software
rendering. On macOS both native SDK sessions and imported libretro cores can
render with Vulkan through [MoltenVK](cli.md#video-output). With a connected display,
the host uses [Metal sharing](hardware-bench.md#when-frames-cross-to-the-cpu)
for OpenGL and Vulkan when available. The [window example](../crates/retroflux-window/examples/custom_player.rs)
is a native SDK embedder, not the Retroflux launcher.

For interactive play, package the **export**. Desktop, Android and handheld
hosts all use [`Game`](../crates/retroflux-frontend/src/playback.rs) to load
libretro libraries. On Linux the [desktop host](../apps/retroflux/src/launcher/host.rs)
automatically uses [native Wayland composition](architecture.md#hardware-transfer-and-effects)
for eligible GL Core and Vulkan sessions. Here “native” describes the display
path, not the core ABI. Desktop GLES uses readback. The [SDL2 handheld](handheld.md#choose-a-renderer)
switches to shared GLES textures or the negotiated Vulkan device according
to the core request. Neither needs a second SDK player. Lab can compare an
export against a software build without running either display path.

## Mapping the export onto real frontends

Native hosts can select a device when configuring the first step. The exporter
must negotiate during `retro_load_game`, attach on `context_reset` and reuse
that selection at the first step. Registration is not initialization: a
successful `SET_HW_RENDER` alone does not make a device usable.

The [libretro contract](../crates/retroflux-libretro-sys/libretro.h#L961-L977)
requires hardware frames or null duplicates after hardware negotiation.
`GET_PREFERRED_HW_RENDER` [can write a preference even when it returns
false](../crates/retroflux-libretro-sys/libretro.h#L2024-L2048). Initialize
the output to `NONE` to distinguish an unanswered query. Respect a fixed
preference except for the GL driver ambiguity below. This exception applies
to all frontends because the hint does not identify a GLES build. Don't retry a successful `SET_HW_RENDER` or replay stateful device
hooks. Keep callback storage alive independently of a stack load request.

- **GL Core:** acquire functions after reset and ask for the current framebuffer
  for each fresh frame. Respect its lifetime, depth, origin and active size.
  Never swap the frontend's window. On [reset without destroy](../crates/retroflux-libretro-sys/libretro.h#L7155-L7168), abandon stale names.
- **GLES:** use the dedicated 2.0 and 3.0 tags or an explicit 3.1 or 3.2
  version. The exporter checks the actual context at reset, then the current
  framebuffer on each draw. RetroArch's `gl` driver reports desktop GL even
  on GLES builds. For `OPENGL` or `OPENGL_CORE` try exact matches first,
  then GLES even when switching is disabled. With switching enabled, keep
  other GL-family requests ahead of unrelated APIs. Preserve declaration
  order within each group. See [negotiation rules](sdk-gles-plan.md#preferences-in-both-directions).
  A clean refusal permits another candidate; an accepted request followed
  by an insufficient context fails the session.
- **Vulkan:** obtain the v5 interface at reset. Allocate export-owned output
  images and commands on the supplied device. Use the advertised sync-index
  mask and wait for safe reuse; don't assume three images. Keep image
  descriptors and backing objects alive through their required lifetime.
  Supply the image and commands before the hardware refresh. Respect layout,
  queue ownership and the frontend's lock. Do not present its swapchain.
  [Vulkan v5](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/include/libretro_vulkan.h#L442-L480)
  allows both modes: submit intermediate work under the queue lock; defer
  the final buffer to the frontend via `set_command_buffers`.
  [Cached redraws](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_driver.c#L2836-L2857)
  can sample the previous Vulkan image on another sync index without a
  core repeat. Before replacing a slot on a change of **core** extent, the
  exporter waits for the shared queue and keeps the old image until the
  new recording succeeds. Window resizing alone does not require this wait.
- **All APIs:** integrate callbacks into the [exporter's owner and reentry
  checks](../crates/retroflux-libretro-export/src/ffi.rs). A reset callback
  cannot return a Rust error: latch it, issue a diagnostic and request shutdown
  at a legal boundary. Separate the graphics lifetime from the loaded machine
  so cleanup is safe even if the frontend unloads content first.
  During an AV update the frontend may synchronously destroy and reset the
  context. Only the owner's device callbacks can borrow the binding, not
  the running machine. As in [Beetle PSX](https://github.com/libretro/beetle-psx-libretro/blob/0e58788ab10521f18a96c5b0a956589044a7c6c1/rhi/rhi_lib_vulkan.c#L25214-L25232),
  skip the interrupted presentation and start fresh at the next step,
  even if the frontend rejected the mode change.

Source decisions: RetroArch 1.22.2, revision
`69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576`, [acceptance and callback
installation](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2274-L2336),
[interface lookup and negotiation storage](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2992-L3026),
[GL target sampling](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L3799-L3822),
[Vulkan image and command registration](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/vulkan.c#L3358-L3434)
and [combined submission](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/vulkan.c#L5153-L5235).
Combining work under one fence is a frontend choice, not an SDK guarantee.
Use the [pinned Vulkan ABI and independent probes](clean-room.md#linux-hardware-playback).

## Implementation and release gates

- `mise run check` includes [device-free lifecycle tests](../crates/retroflux-sdk/tests/graphics.rs).
  Run `mise exec -- cargo test --locked -p retroflux-libretro-export --features gl,vulkan`
  for callback order, failed initialization, reentry, wrong-thread access,
  Vulkan sync masks and image descriptor lifetimes.
- `mise run sdk:graphics` builds this checkout's release Pulse library and
  [compares 20 frames](../cores/pulse-libretro/tests/graphics.rs) per API:
  software, native device and compiled export in Retroflux. It compares
  active pixels, audio, save RAM and state across input changes, reset and
  restore. On the first work visit after invalidation Pulse also verifies
  a four-byte GPU readback before drawing (GL buffer copy or Vulkan fill,
  barrier and fence). This probe is separate from display transport.
  Linux also checks [GPU delivery and snapshot capture](../crates/retroflux-window/tests/sdk_graphics.rs),
  discarded Vulkan resizes and [six desktop paths](hardware-bench.md#presentation-gate):
  native Wayland, offscreen GPU transfer and CPU readback for each API.
  These are [test harness modes](../apps/retroflux/tests/hardware_bench.rs), not launcher switches.
  Use a trusted build and matching devices. A missing device is not a pass.
- On Linux Mesa/Wayland, `mise run sdk:graphics:gles` runs the
  [GLES subset](../tools/sdk-gles.sh) of `sdk:graphics`. It builds separate
  Pulse exports (`gles`, `gles30`, `gles31`, `gles32`), checks actual versions
  and compares each to software in Lab. The work probes use RGBA4, a buffer
  copy, a compute dispatch and an image copy respectively. A mixed build
  checks selection on a newer context. Desktop GLES uses readback, not
  external GPU transfer. [Handheld tests](handheld.md) cover texture sharing
  and explicit preview capture.
- On macOS, `mise run sdk:graphics` covers GL Core. With MoltenVK, also run
  `mise run sdk:graphics:macos-vulkan`. Both tasks require zero window
  readbacks. The latter checks Vulkan negotiation and the Vulkan-only
  export, plus native SDK GPU delivery and capture for both APIs.
- Keep the independent [GL](../tools/hardware-bench.c) and [Vulkan](../tools/vulkan-bench.c)
  C fixtures and [presentation gate](hardware-bench.md#presentation-gate).
  Pulse's full-height column alone cannot detect a vertical flip. Use the
  asymmetric fixtures for orientation and the window tests for composition.
- In an earlier Linux Wayland probe (Intel Lunar Lake), the Pulse export ran
  for 30 frames each on GL Core and Vulkan in both frontends. Retroflux reported 30 GPU frames and no
  readbacks per run. RetroArch at the pin above logged 30 hardware refreshes
  per run with the export's `oracle` feature. Its isolated test profile logged
  menu and audio driver initialization errors. This checks negotiation and
  frame delivery, not pixel or audio equivalence in RetroArch.

### External GLES observations

These measurements predate the fixed GL hint exception. For the current
behavior with switching on and off, see the [Zero comparison](retroarch-differences.md).

On Linux Wayland (Intel Lunar Lake, Mesa 26.3.3), we built the
[two RetroArch pins](sdk-gles-plan.md) with `--enable-wayland`,
`--enable-opengles`, `--enable-opengles3`, `--enable-opengles3_1` and
`--enable-opengles3_2`, without desktop GL, X11 or Vulkan. We ran separate
Pulse exports with `oracle,gles` and `oracle,gles32`, no content and a
30-frame frontend budget. The trace records the preferred tag and whether
the frontend allows switching, then each request and refresh.

| Revision | Driver and preferred tag | Switching on | Switching off |
| --- | --- | --- | --- |
| `69a4f0e` | `glcore` / GL Core | 30 hardware refreshes per export | 30 RGB565 frames each |
| `69a4f0e` | `gl` / desktop GL | Accepted, crashed before reset | Crashed before first frame |
| `68f4326` | `glcore` / GL Core | 30 hardware refreshes per export | 30 RGB565 frames each on rerun |
| `68f4326` | `gl` / desktop GL | 30 hardware refreshes per export | 30 RGB565 frames each |

Every successful hardware run reported an actual ES 3.2 context. With
switching off neither export requested hardware. One initial `68f4326`
`glcore` run delivered 26 software frames from the 3.2 export; the frontend
frame budget isn't a guarantee of the number of core steps. The older `gl` driver
also crashed during EGL startup with just the menu, no core loaded.
These are negotiation and delivery observations, not pixel or audio
comparisons. The ES 2 baseline comes from the Mesa-capped Retroflux gate.

Before expanding the contract, measure a representative renderer on the
same device with and without the SDK. Vary draw count, compare like output
and separate encoding, uploads, copies, waits, capture and display pacing.
There is per-frame dispatch and synchronization, not a claim of zero cost.
Pulse is not evidence of complex emulator performance or compatibility.
