# Core-requested rotation (P5)

`SET_ROTATION` sets an **absolute** number of counter-clockwise quarter turns.
It changes how to show the game, not the raster the core must produce. For
example, a top-down frame `ABC / DEF` becomes `CF / BE / AD` at one turn.
Menus, notifications and host display orientation are independent.

## Contract and upstream choices

The [libretro header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L763-L771)
specifies a pointer to an unsigned integer, values 0–3 and a success reply.
Retroflux rejects null, normalizes other integers modulo four and leaves the
last accepted orientation in place on rejection. The interactive hosts accept
all four orientations. A raw sink can decline; there is no separate user
rotation or allow-rotation setting.

Source comparison with [RetroArch 1.22.2](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576):

- `runloop.c:1872–1892,4550–4564` distinguishes requested from allowed
  rotation and combines applied core rotation with the user's setting. The
  log uses modulo four; the stored request is the original integer.
- `gfx/video_driver.c:1950–1966` resolves explicit or base aspect before
  testing parity. Its expression adds the core request to a getter that
  already includes the applied core rotation, so a core's own turn never
  inverts the ratio. Cores rely on that and report the shape **on screen**:
  FBNeo, MAME 2003 and 2003-Plus send 3:4 for vertical games, Beetle
  WonderSwan 9:14 in portrait. Retroflux uses a reported aspect as is. When
  there is none, or on the base grid, it turns the base dimensions instead.
  [Integer scaling](frontend-scaling.md) uses both rotated source dimensions,
  including when the submitted size differs from base. Legacy Whole rows uses
  the rotated source height.
- `gfx/drivers/vulkan.c:4030–4039` changes projection, not core storage.
  `tasks/task_screenshot.c:459–538` distinguishes reading a viewport from
  reading the raw frame cache. Retroflux orients requested images but does
  not bake window scaling, effects, bars or UI into game captures.

## Ownership and capture

The SDK's `FrameContext::set_rotation` and the libretro loader use the
optional `VideoSink::set_rotation` operation. The exporter forwards it to the
hosting frontend. `Geometry` dimensions, AV negotiation, pitch and hardware
extents remain in source coordinates; `Geometry::aspect_ratio` is
the shape on screen. An AV change does not reset rotation. The loader exposes
the accepted turns through `LibretroSession::rotation()`.

[Rotation](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-frame/src/rotation.rs) owns fitting, pixel
mapping and GPU transform selection. The frame channel publishes orientation
with the image, including changes on a repeat or skipped frame. An option
visibility callback can update the paused display without a step. A native
GL or Vulkan refresh samples the current turn; if it changes after refresh
or without one, the session redraws the retained image at step end.

- RGB565 uses the packed or converted source directly. GLES composes the
  source-origin flip with the texture transform. wgpu and native GL/Vulkan
  use the same [vertex shader](../crates/retroflux-video/src/frame.wgsl)
  for the final game pass. Earlier passes stay in source orientation; a
  viewport-sized intermediate swaps dimensions on odd turns.
- Frame snapshots, native readbacks and normalized shared textures remain
  raw. [Save previews](../crates/retroflux-frontend/src/preview.rs) rotate
  while fitting the game aspect into the thumbnail bounds. Lab's `SCREEN`
  request rotates the full raster on demand, leaving comparison channels and
  replay digests in core order. There is no interactive screenshot command.

## Coverage

The asymmetric pixel tests cover all four turns, retained images, both GLES
origins (matrix test), packed and converted CPU sources, wgpu readback from
uploads and texture leases, Lab screenshots and thumbnails. Loader and export
tests cover acceptance, refusal and AV changes. Run the device-dependent
wgpu test `gpu_rotation_matches_upload_and_texture_on_repeated_draws` with
`--ignored`. The native EGL and Vulkan readback cases are also device tests;
use the [presentation gate](hardware-bench.md#presentation-gate) on Linux.
Matrix and offscreen tests do not verify handheld panels, real core behavior
or paired RetroArch runtime parity.
