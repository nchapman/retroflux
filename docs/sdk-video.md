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

**Recommendation:** add a portable raster pass to `FrameContext`. Keep
device creation, synchronization and presentation in host adapters. A public
wgpu device would be convenient in a native app, but a libretro frontend
offers a borrowed GL framebuffer or its own Vulkan device, not a wgpu target.
A private device plus readback would defeat GPU-resident export. A portable
pass costs us two draw implementations; prove it fits a real emulator before
committing to that maintenance cost.

## Start with the author

Consider a video chip that emits textured triangles from emulated VRAM. The
core already knows the draw order, palette, clip rectangle and active size.
It should be able to submit those, rather than first generating a complete
CPU framebuffer or writing separate GL and Vulkan renderers.

Proposed additions to an existing `Emulator` implementation (illustrative
Rust, not an example that builds against today's SDK):

```rust
// Module scope. The preset supplies the vertex layout and shader.
const ATLAS: Texture<Rgba8> = Texture::new("atlas", 256, 256);
const SPRITES: Pipeline<TexturedVertex> = Pipeline::textured(&ATLAS, Blend::Over);
const DISPLAY: RasterProfile = RasterProfile::new().with_pipeline(&SPRITES);

// Inside impl Emulator for Console:
const VIDEO: Video = Video::raster(&DISPLAY);

fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
    self.advance(frame)?; // Includes input, timing and audio, even on repeats.
    let picture = self.vdp.scanout();
    if picture.unchanged() && frame.repeat_frame() {
        return Ok(Step::Continue);
    }

    frame.render(picture.size(), |pass| {
        pass.clear(picture.border())?;
        pass.upload(ATLAS, picture.atlas())?;
        for batch in picture.batches() {
            pass.scissor(batch.clip())?;
            pass.draw(&SPRITES, batch.vertices())?;
        }
        Ok(())
    })?;
    Ok(Step::Continue)
}
```

`DISPLAY` declares the resources and pipelines needed for this machine.
The preset includes its texture slot, so there is no separate binding table
to keep in sync. A different vertex type is a compile error. A draw using
a pipeline absent from the profile is a labeled validation error. These are
**descriptions**, not handles. The example uploads an atlas, not an already
rendered screen. Validate programs before play and compile once per device
generation, never per draw.

- **Software core:** nothing changes. `Emulator::VIDEO` defaults to software.
  Keep `frame.present_rgb565(...)`, `Pixels`, `TestHost::load` and existing
  `export_core!(Pulse, Rgb565)` wrappers. No graphics dependencies in their
  isolated builds, no new trait bound, no empty renderer to implement.
- **Raster core:** `Video::raster(&DISPLAY)` requires a compatible device.
  No mandatory second renderer. `frame.render` is the only call required:
  a successful step commits the image. No extra `present` or `swap`.
- **Core with an existing software implementation:** declare
  `Video::raster(&DISPLAY).or_pixels(PixelFormat::Rgb565)`. Dispatch on
  `frame.output()` (`Raster` or `Pixels`) **after** advancing the machine
  once. `Pixels` calls the existing pixel method. The choice is stable for
  the load. Never retry an emulation step to change renderers.
- **Export:** `export_core!(Console)` uses `Console::VIDEO`, including any
  fallback format. Keep geometry bounds and `video_scale` in force. Reject
  a conflicting old-style software override. Do not make the wrapper specify
  APIs, device features or shader files a second time.

### Run it without a window

An embedder should be able to supply the same video service the app uses.
For example, use the existing [streaming test host](../crates/retroflux-test-host/src/lib.rs)
with a proposed offscreen sink, rather than a new hardware test runner:

```rust
let video = OffscreenVideo::new(FrameRecorder::default());
let mut host = TestHost::<Console>::load_streaming(content, video, audio)?;
host.run_frames(1)?;
let image = host.video.last_frame()?; // Game pixels, never the window.
```

Here `OffscreenVideo` comes from the device implementation, not the SDK.
It opens lazily, renders to a private target and forwards normalized frames
to the supplied sink. Pass a streaming hash sink instead of a recorder for
long comparisons. A native app supplies a window destination instead. Neither
needs to load a libretro core; the offscreen path needs no hidden window.

### What the first drawing contract covers

Start with one opaque RGBA8 UNORM output, top-left coordinates, active pixel
extent, ordered triangle lists, clipping, nearest texture sampling, clear and
explicit blend state. Specify channel order, pixel centers, winding and rounding
in the fixture before stabilizing them. The preset should be an ordinary
pipeline, not a special driver path.
Prove the programmable version too: WGSL vertex and fragment entry points,
explicit vertex locations, one 2D sampled texture and one nearest sampler in
group zero, no storage writes, atomics, dynamic indexing or extra bindings.
Map that pair to a single GL texture unit and distinct Vulkan descriptors. These
programs produce the **game image**. They are not the player's optional WGSL
post-processing effects. A core cannot silently lose part of its rendering
when a player turns off scanlines.

Use typed vertex slices and checked texture layouts. No strings or pipeline
lookup by name in the per-draw API. No implicit previous contents: a new frame
fully defines its output and sampled inputs. Start with full uploads; allow
persistent dirty-page caches only with a tested rebuild path after restore or
device loss. Reject missing bindings, mismatched layouts, invalid extents,
overflow and budget violations before issuing the affected commands. A failed
pass is terminal, not a partial presentation followed by a software retry.

**Scope test:** this is a small rendering contract, not a promise to emulate
every console GPU. A machine that reads back a framebuffer mid-scanline,
uses compute for emulation, or needs custom depth/feedback rules must keep
those semantics in its machine model or demonstrate a need for a new
capability. If the first real port needs a different primitive, change the
proposal before freezing it. Don't add raw device access to `FrameContext`
as a shortcut or build a general-purpose graphics engine on speculation.

## The two sides of a frame

```text
Native Rust core ─── SDK pass ─── Retroflux device ────┐
                                                       ├─ unfiltered image ─┬─ capture / Lab
Imported C core ─── libretro callbacks ────────────────┘                    └─ effects → UI → window

Same Rust core ───── SDK pass ─── export adapter ─── frontend's GL target or Vulkan interface
                                                   └─ that frontend owns composition
```

The SDK describes how to **produce** an image. The frontend decides how to
**consume** it. When Retroflux loads its own export, both adapters participate
but only the host composes. Third-party C cores continue to issue their own
GL/Vulkan work; don't translate them into SDK draw commands.

### Ownership and crate boundaries

| Owner | Responsibility |
| --- | --- |
| `retroflux-core` | Keep `Session::step` and the four borrowed `Host` services. Extend `VideoSink` with a default unsupported raster capability. Its object-safe interface takes borrowed descriptions and batches, not driver types. An existing software sink still builds. |
| `retroflux-sdk` | Defaulted `Emulator::VIDEO`, `FrameContext::render` and typed resource descriptors. Lower the generic closure to the borrowed sink; do not put a generic method on `dyn VideoSink`. Enforce output mode and repeat rules in `NativeSession`, including observed steps. |
| Optional device crate | Build the missing draw executor for native and export. Extract only reusable target, shader and synchronization helpers from the loader. Keep driver calls and unsafe code in audited adapters. No dependency on a window, UI, runtime, loader or C ABI in the executor. |
| `retroflux-libretro` | Translate incoming C requests, callbacks, image layouts and synchronization into the shared device and frame lifetime. Keep foreign pointers here. |
| `retroflux-libretro-export` | Implement the other side of the ABI. Negotiate during load, attach a borrowed target at reset, and publish through the host's callbacks. Share pinned ABI declarations through `retroflux-libretro-sys`, not by importing the loader. |
| `retroflux-native` and application hosts | Supply the device and destination on the session thread. Select a dedicated surface, an owned frame for an existing presenter, or an offscreen capture target. The public host integration must work outside the desktop app. |
| `retroflux-video` and `retroflux-frontend` | Retain/consume images and own display policy. Preserve `GameScreen`, live effects, notifications, pause, redraw, preview capture and return to the library. No graphics API switch in a menu. |

### The embedder contract

The proposed extension point is small. A sink that offers raster owns the
encoder and any device state, not the session. Sketch of the object-safe
part (existing pixel methods omitted):

```rust
trait VideoSink {
    fn raster(&mut self) -> Option<&mut dyn RasterSink> { None }
}

trait RasterSink {
    fn prepare(&mut self, profile: &RasterProfile, bounds: Extent)
        -> Result<Generation, VideoError>;
    fn begin(&mut self, size: Extent) -> Result<(), VideoError>;
    fn command(&mut self, batch: Command<'_>) -> Result<(), VideoError>;
    fn finish(&mut self) -> Result<(), VideoError>;
    fn discard(&mut self);
}
```

- `prepare` is idempotent for a session, profile and device generation.
  A host lends its sink anew each step. Recheck the generation before input;
  a replacement must prepare the selected mode and invalidate repeats or fail.
  Don't retain the borrowed sink in the machine. Use a fresh session binding
  on reload even if the same device serves the next game.
- Assign dense pipeline and resource IDs when validating the profile. Match
  typed descriptors by declaration, not pointer or label. Resolve once per
  profile; lower each command to a checked ID plus borrowed bytes and layout.
  Validate again at the safe driver boundary. No per-vertex dispatch, boxed
  command stream or host-visible raw pointers.
- One guard in [`NativeSession::step_with`](../crates/retroflux-sdk/src/session.rs)
  covers ordinary, observed and exported execution. It tracks idle, recording,
  ready, repeat or failed. `render` seals a successful pass; defer `finish`
  until guest return and AV validation succeed. Latch the first error, discard
  unfinished work on any exit and refuse a second submission. An unsupported
  repeat leaves the guard idle so the core can draw. An accepted repeat
  reserves the previous image until commit. Keep the existing
  immediate pixel path for software-only cores.

### Getting a native image to the screen

- **Owner-thread surface:** render into a retained game target on the same
  device. Feed that target to the existing composition passes. Don't render
  directly to a transient swapchain image; it can't supply a paused preview.
- **Separate presenter:** the producer must publish a compatible owned lease
  to [`FramePublisher`](../crates/retroflux-video/src/software/channel.rs).
  Start by proving a shared device and bounded handoff, including release
  when a newer frame replaces an unconsumed one. If interop isn't available,
  normalize into a software frame and measure the readback. Never transfer a
  borrowed target across threads or wait for UI redraw to release a slot.
- **Offscreen:** consume the same target without a display surface. Read
  back for a pixel consumer, not just because the run is headless.

[VideoSink::submit_external](../crates/retroflux-core/src/video.rs) is an
existing **consumer** boundary for an owned, shareable resource. It cannot
negotiate a producer device, express a borrowed FBO or establish fence
ownership. Keep it internal to compatible transport paths. Don't expose
`&dyn Any`, a `wgpu::Texture`, an EGL context or a Vulkan queue to core
authors. In particular, [a foreign Vulkan device is not automatically a
wgpu device](clean-room.md#direct-presentation-on-linux).

## Lifecycle and failure behavior

1. **Load the machine without graphics.** Resolve options, content, firmware,
   bounds and initial AV. Keep metadata, save inspection and zero-step native
   loads device-free. An embedder can inspect the requirements before play.
2. **Select once.** `NativeSession` negotiates with the supplied video
   service before the first input poll. The export must instead request the
   frontend API during `retro_load_game`; its sink reports that existing
   selection at the first step. Keep the device on the owner thread, not in
   a `Send` launch request. No change to the runtime clock or a second loop.
3. **Attach when ready.** Validate profile and target limits, create resources
   and bind them to this session and device generation. Reject an unavailable
   required profile before running guest code. If a host only reveals limits
   at context reset, report failure there, not as a successful black frame.
4. **Step.** `render` borrows the frame mutably. The pass cannot escape the
   closure, be sent to a worker, or coexist with `configure` or another
   submission. The adapter consumes or stages borrowed bytes before they
   expire. End the pass on every exit, publish only on success. A sink error
   must fail the step even if the author ignores a result. A raster step
   may skip output; at most one fresh image or accepted repeat per step.
5. **Retain.** A repeat references the last valid game image. A UI redraw is
   not a repeat, a new input sample or an emulator step. A paused preview
   reads the unfiltered image, not the overlay or letterbox. A zero-size
   window suppresses presentation, not core work or retention. Bound in-flight
   storage and retire resources before reuse, even on skipped display frames.
6. **Invalidate deliberately.** Reset, restore, accepted AV changes and live
   options require fresh output before a repeat. Failed AV changes keep the
   old mode. Device reset is not machine reset. Resize the destination without
   changing emulated resolution. Rebuild disposable caches from machine state;
   no GPU object, driver-selected index or compiled shader belongs in a save.
7. **Close.** Stop submissions, retire in-flight work, then release resources
   while their owner is valid. Handle controlled destruction, sudden context
   loss, failed startup, unload and deinit separately. Preserve final reads
   after clean shutdown, not failure. Never call a stale foreign function or
   delete a lost GL name in a replacement context.

Fallback is legal **only before committing to hardware**, and only when the
core declared a software implementation. A CPU readback of a hardware frame
is a transport decision, not a software renderer. Report the selected profile,
API, destination and fallback reason separately in compatibility reports and
Lab results. For example:

```text
video: Console requires raster; host offers pixels only
video: Console / sprites / fragment: unsupported binding 3 on GL Core 3.3
video: raster via Vulkan; offscreen capture; 120 fresh, 3 repeats, 120 readbacks
```

Keep errors structured (phase, requirement, available capability, resource
label, underlying cause). A `TestHost` user should be told how to supply an
offscreen device, not get an empty frame hash or an unrelated audio error.

## Mapping the export onto real frontends

The [libretro contract](../crates/retroflux-libretro-sys/libretro.h#L961-L977)
requires hardware frames or null duplicates after hardware negotiation.
`GET_PREFERRED_HW_RENDER` [can write a preference even when it returns
false](../crates/retroflux-libretro-sys/libretro.h#L2024-L2048). Initialize
the output to `NONE` to distinguish an unanswered query. Respect a fixed
preference. Don't retry a successful `SET_HW_RENDER` or replay stateful device
hooks. Keep callback storage alive independently of a stack load request.

- **GL Core:** acquire functions after reset and ask for the current framebuffer
  for each draw. Treat it as borrowed; respect depth, origin and active size.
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

**First deliverable: one Rust core, not two backends in isolation.** Use a
small ROM-free test machine with an asymmetric textured pattern, overlapping
clipped triangles, a moving edge, deterministic audio and a serializable frame
counter. Keep Pulse software-only as a dependency and compatibility canary.
Keep the [GL](../tools/hardware-bench.c) and [Vulkan](../tools/vulkan-bench.c)
C fixtures independent to catch shared adapter bugs.

1. **Prove the author contract.** First lower the fixture shader through the
   workspace's Naga 31 to GLSL 330 and SPIR-V 1.0. The [GL](../crates/retroflux-libretro/src/loader/hardware/native/shader.rs)
   and [Vulkan](../crates/retroflux-libretro/src/loader/vulkan/native/pipeline.rs)
   effect compilers already use these outputs but restrict bindings to a frame
   texture. Don't relax effect validation for core programs. Verify actual
   linking, layout, orientation and blended pixels on both devices before
   committing to the shader profile.

   Build the core and a separate minimal host
   against public crates only. Check unsupported sinks, optional fallback,
   resource validation, failed passes and repeat invalidation. Compile-fail
   examples must prevent retaining a pass, crossing threads or submitting
   during a borrow. No ABI or platform imports in the core. Include author
   docs and scaffold output that compile in CI.
2. **Take one slice through every layer.** Start with GL Core: native offscreen
   `TestHost`, native playback, a compiled export in Retroflux, and that same
   artifact in pinned RetroArch. Require actual pixels, audio, input polls,
   reset and teardown. Do not publish a GL-only SDK as the finished contract.
3. **Prove portability before stabilization.** Run that unchanged core through
   Vulkan on Linux, including nontrivial slot reuse and context recreation.
   Exercise a representative real port's draw workload before freezing the
   profile. If the portable subset fails it, revise the contract rather than
   adding a player switch. Check missing capabilities and descriptor lifetime
   with an independent C host, not just our own import/export round trip.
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
   floating-point rasterization across drivers. Separate command-validation
   tests from pixel evidence. Headless GPU tests need a device, not a window;
   no device must report unsupported, not pass. Keep software CI device-free.
6. **Measure the whole path.** Compare equivalent outputs and feature sets:
   core CPU, uploads, command encoding, copies, waits, readbacks, frame pacing
   and peak retained memory. No per-frame readback for ordinary same-device
   playback. Explicit capture and offscreen comparison are different workloads.

Until those checks pass, report which paths work. A successful negotiation,
a faster imported core, or a standalone triangle demo is not SDK support.
