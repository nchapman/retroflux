# Hardware video for Rust cores

**Design proposal, not a shipped API.** Today a Rust core can [submit software
pixels](../CORE_SDK.md#optional-capabilities). Retroflux can [host GL and Vulkan
libretro cores](architecture.md#hardware-transfer-and-effects), but the SDK and
[exporter](../crates/retroflux-libretro-export/src/lib.rs) cannot produce those
hardware frames. A GPU-accelerated window does not close that gap.

**Goal:** write the machine and its drawing code once. Run it directly in a
Rust application, test it offscreen and export it to a different frontend.
No emulator should have to implement a window, a menu, or a libretro callback.
No player should have to choose a transfer mode.

**Share the lifecycle, not a drawing language.** The SDK arranges a usable
device, calls the core's renderer and hands the result to the host. The
renderer issues OpenGL or Vulkan commands directly. There is no SDK draw
executor, mandatory shader language or translation of one API into another.
A core can support one backend, several, or just software. The tradeoff is
explicit: targeting two graphics APIs may require two renderer implementations.

## Start with Pulse

Use [Pulse](../cores/pulse/src/lib.rs), our existing ROM-free SDK example.
Its [headless tests](../cores/pulse/tests/headless.rs) check the 16×8 scan bar,
input, audio and reset. Pulse also implements save RAM and snapshots.
Keep its default build software-only. Add optional GL
Core and Vulkan renderers to **that machine**, not a second emulator loop.

Here is the intended author experience. All new names are **API sketches**,
not code that compiles against today's SDK:

```rust
// Hardware-enabled build. A core can register just one renderer.
const DISPLAY: Renderers<Bar> = Renderers::new()
    .gl::<PulseGl>()
    .vulkan::<PulseVk>()
    .or_pixels(PixelFormat::Rgb565);

// Inside impl Emulator for Pulse:
const VIDEO: Video = DISPLAY.video();

fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
    let reverse = frame.input(0, REVERSE) != 0;
    let bar = Bar { column: self.column, reverse };

    match frame.output() {
        Output::Hardware => frame.render(&DISPLAY, &bar)?,
        Output::Pixels => bar.present_rgb565(frame),
    }

    self.write_tone_and_advance(frame, reverse)?;
    Ok(Step::Continue)
}
```

A hardware-only core omits the fallback and calls `render` directly.
A software-only core declares nothing and keeps using `frame.present(...)`.
No extra dependency, empty renderer, device probe or new required trait method.
Keep `export_core!(Pulse, Rgb565)` working. A hardware wrapper should use
`export_core!(Pulse)` and read the same declaration, including any software
format. Reject conflicting declarations. Preserve geometry bounds and scaling.

`DISPLAY` is a typed registration, not a device. Its input type connects
both renderers to the same data at compile time. The SDK borrows that input
only for the call. A larger core could pass a reference to its video chip;
it needn't copy VRAM or build a display list for Retroflux. Never expose
libretro callbacks, untyped resources or the host's window in the machine.

### Same hooks, different targets

```rust
impl Renderer<GlCore, Bar> for PulseGl {
    const REQUIREMENTS: GlRequirements = GlRequirements::core(3, 3);

    fn create(gl: &GlContext<'_>) -> Result<Self, GraphicsError> {
        Self::build(gl)
    }

    fn render(&mut self, target: GlFrame<'_>, bar: &Bar) -> Result<(), GraphicsError> {
        self.draw(target.gl(), target.framebuffer(), target.extent(), bar)
    }

    fn destroy(self, gl: &GlContext<'_>) {
        self.release(gl);
    }
}
```

`Renderer<Vulkan, Bar>` uses the same three hooks with `VkRequirements`,
`VkContext` and `VkFrame`. Those types should make the backend's rules
visible rather than passing a bag of optional fields:

| | GL Core | Vulkan |
| --- | --- | --- |
| Declare | Version, depth/stencil and origin | API version, required device features, extensions and queue capabilities |
| Create | Current context and resolved entry points | Borrowed device, enabled capabilities, queue family and sync slots |
| Render | Current borrowed draw FBO and active extent | Reusable slot, output image/view, layout contract and command recording access |
| Complete | Return after drawing; no window swap | Finish recording; the adapter hands off commands and image with the required synchronization |

Make the common Vulkan path supply an output and command buffer per available
slot. A renderer should also be able to supply its own compatible image and
recorded commands without an extra blit. That path needs an explicit lease
covering layout, ownership, waits and release; don't accept a bare image handle.
Never assume a private queue or that the frontend enabled every device feature.

Authors own shaders, buffers, pipelines, textures, caches and draw order.
The SDK should provide convenient access to established API bindings, not
wrap every draw. Keep backend dependencies opt-in. Scoped wrappers prevent
safe code from keeping a frame borrow or sending it to another thread.
Raw driver calls still carry unsafe obligations, including not retaining
borrowed handles, destroying the host's device or bypassing queue rules.
Document those obligations at the backend boundary. No safe wrapper can
validate arbitrary commands after the fact.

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

Fallback is allowed only before committing to hardware, only for declared
alternatives, and never by rerunning a guest step. A readback is a transport
choice, not software emulation. Report the failed phase, backend, required
and available capabilities, and driver error. For example:

```text
video: Pulse / Vulkan unavailable: no compatible queue; selected GL Core 3.3
video: GL Core required; host offers pixels only; supply an offscreen device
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

- **Core and SDK:** preserve the four borrowed [host services](../crates/retroflux-core/src/lib.rs).
  Give [`VideoSink`](../crates/retroflux-core/src/video.rs) an optional,
  object-safe graphics provider, unsupported by default. Keep driver types
  out of the base SDK. Share selection, repeat tracking and a frame guard in
  [`NativeSession::step_with`](../crates/retroflux-sdk/src/session.rs) across
  normal, observed and exported execution. Check the session binding and
  device generation before polling input; never retain a borrowed sink.
  Latch failed renders, reject double submission and discard unpublished
  work on error. Preserve the existing software path.
- **Optional graphics integration:** define typed renderer registration
  and backend adapters. Bind one renderer to the session's graphics provider
  on its owner thread. Persist it across frame borrows, outside serialized
  machine state. Dispatch at the frame boundary, not per draw. Extract
  reusable device and target management from the loader only where shared.
- **Native and embedded hosts:** supply the provider and destination through
  public interfaces. Use retained game targets on same-device surfaces.
  For a separate presenter, hand off a compatible owned lease via
  [`FramePublisher`](../crates/retroflux-video/src/software/channel.rs) or
  explicitly account for readback. Bound in-flight storage and release
  skipped frames. [`submit_external`](../crates/retroflux-core/src/video.rs)
  is a transport mechanism, not a way to borrow an FBO or negotiate a device.
- **Loader and exporter:** translate between the same lifecycle and the
  two sides of the C ABI. Keep foreign callbacks in those adapters and
  shared ABI definitions in `retroflux-libretro-sys`. No loader dependency
  in the exporter or core, and no libretro types in the graphics contract.
- **Presentation:** preserve the unfiltered active image for pause, previews
  and capture. Apply player effects and UI only for display. A zero-size
  window suspends presentation, not retention or emulation.

An embedder should be able to use the existing [streaming test host](../crates/retroflux-test-host/src/lib.rs)
with a proposed offscreen provider rather than a separate GPU test runner:

```rust
let video = OffscreenVideo::new(FrameRecorder::default());
let mut host = TestHost::<Pulse>::load_streaming(Content::None, video, audio)?;
host.run_frames(1)?;
let image = host.video.last_frame()?;
```

Open the device lazily. Provide a streaming pixel hash sink for longer Lab
runs. Record the selected backend and readback count. Hardware tests must
assert which renderer ran; a successful software fallback is not GPU evidence.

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
preference. Don't retry a successful `SET_HW_RENDER` or replay stateful device
hooks. Keep callback storage alive independently of a stack load request.

- **GL Core:** acquire functions after reset and ask for the current framebuffer
  for each fresh frame. Respect its lifetime, depth, origin and active size.
  Never swap the frontend's window. On [reset without destroy](../crates/retroflux-libretro-sys/libretro.h#L7155-L7168), abandon stale names.
- **Vulkan:** obtain the v5 interface at reset. Allocate export-owned output
  images and commands on the supplied device. Use the advertised sync-index
  mask and wait for safe reuse; don't assume three images. Keep image
  descriptors and backing objects alive through their required lifetime.
  Supply the image and commands before the hardware refresh. Respect layout,
  queue ownership and the frontend's lock. Do not present its swapchain.
- **Both:** integrate callbacks into the [exporter's owner and reentry
  checks](../crates/retroflux-libretro-export/src/ffi.rs). A reset callback
  cannot return a Rust error: latch it, issue a diagnostic and request shutdown
  at a legal boundary. Separate the graphics lifetime from the loaded machine
  so cleanup is safe even if the frontend unloads content first.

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

**Use Pulse as the reference core.** Preserve its default software tests
and dependency graph. Keep the independent [GL](../tools/hardware-bench.c)
and [Vulkan](../tools/vulkan-bench.c) C fixtures to detect shared adapter bugs.

1. **Prove the lifecycle.** Exercise selection, missing requirements, partial
   initialization, ignored errors, repeat invalidation, restore, device
   replacement, reset without destroy and close after failure. Verify exact
   hook order and that frame borrows cannot escape or cross threads.
2. **Run Pulse end to end.** Start with GL Core, then Vulkan. For each,
   require native offscreen and windowed playback, a compiled export loaded
   in Retroflux and that same artifact in pinned RetroArch. Check slot reuse,
   resource lifetime and teardown with an independent C host as well.
3. **Compare the three renderers.** Use the same inputs. Compare normalized
   scan-bar pixels, audio, polls, save RAM and restored state. Add an asymmetric
   test pattern to Pulse to catch vertical flips the full-height bar cannot.
   Exercise a real port's resource and synchronization needs before freezing
   backend access. Don't require that every emulator implement both APIs.
4. **Verify all destinations.** Run the [presentation gate](hardware-bench.md#presentation-gate)
   in standalone playback and the existing launcher surface. Test return to
   library, pause before first frame, live effects, notices, suspend/restore,
   previews and save/load. Test an embedder without the desktop event loop.
   Android, macOS and handheld builds must advertise only proven capabilities;
   a GLES 2 or software sink is not desktop GL Core.
5. **Make Lab an equal consumer.** Feed the same frozen inputs to native,
   exported and reloaded sessions. Compare unfiltered active pixels, audio,
   state, polls and repeats, including restore mid-stream. Use exact expected
   bytes for integer-defined fixtures, not a blanket promise of identical
   floating-point rasterization across drivers. Separate lifecycle tests from
   pixel evidence. Headless GPU tests need a device, not a window;
   no device must report unsupported, not pass. Keep software CI device-free.
6. **Measure the whole path.** Compare equivalent direct and SDK runs on
   the same device with identical draws, synchronization and presentation.
   Vary the draw count; Pulse alone cannot establish overhead. Measure
   core CPU, uploads, command encoding, copies, waits, readbacks, frame pacing
   and peak retained memory. No per-frame readback for ordinary same-device
   playback. Explicit capture and offscreen comparison are different workloads.

Until those checks pass, report which paths work. A successful negotiation,
a faster imported core, or a standalone triangle demo is not SDK support.
