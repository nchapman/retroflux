# Miyoo Mini feasibility

**Feasible for software cores; not a supported build yet.** Start with the
original Mini running LessUI. Keep the [handheld application](handheld.md),
replace its SDL2/GLES host, and let the device's SDL 1.2 handle scanout. Don't
emulate GLES or require the SigmaStar driver to run the application locally.

## What ran locally

An isolated experiment based on `6ba5eff` adapted the [Pulse smoke
exercise](../apps/retroflux-handheld/src/smoke.rs). This was a prototype, not
a new build target. It used the shared browser, menu, native playback worker,
state handling and UI layout with the existing RG40XX V control hints. A CPU
renderer sampled the same [prepared quads and glyphs](../crates/retroflux-ui/src/render.rs)
as the GPU renderers. It approximated rounded edges and didn't implement effects.
A small SDL 1.2 adapter packed RGB565, checked a synthetic key event and flipped
the surface. Audio used the existing simulated callback, not an audio device.

| SDL dummy surface | Pitch | Native Linux vs QEMU Cortex-A7 |
| --- | ---: | --- |
| 640×480 | 1280 bytes | All 33 RGB565 frames identical |
| 752×560 | 1504 bytes | All 33 RGB565 frames identical |

Each run drew the library, presented 30 Pulse frames, drew pause over the
last frame, saved, checked the preview and load status, and returned to the
library. Compare the active bytes of each surface row before flip, not BMPs:
SDL versions expanded 565 to 888 differently. Disable live battery readings
in fixtures; QEMU user mode can see the host's sysfs. This comparison checks
portability of the same renderer, **not** accuracy against GLES or device speed.
The built-in Game Boy core compiled but wasn't exercised.

The cross-build used Rust 1.99 `armv7-unknown-linux-gnueabihf`, `cortex-a7`,
and the following LessUI image, extracted without running it:

```text
ghcr.io/lessui-hq/union-miyoomini-toolchain@sha256:5cb41af18e558c3098153c12e677cb3f23966c037a8414e20923cab6877e8b4b
```

The SDK's GCC **runs on AArch64**. Instead, host Clang and LLD targeted
`arm-linux-gnueabihf` with `--gcc-toolchain=/opt/miyoomini-toolchain` and
`--sysroot=/opt/miyoomini-toolchain/arm-linux-gnueabihf/libc` rebased to the
extraction directory. `qemu-arm -cpu cortex-a7 -L <sysroot>` used the SDK
loader with eager binding and `SDL_VIDEODRIVER=dummy`. The stripped executable
was about 4.8 MiB and imported `fcntl@GLIBC_2.28`. Check the actual firmware
loader and symbol versions before deployment. File size isn't peak RAM usage.

## Proposed boundaries

- **Keep one application.** Separate storage, launch and lifecycle decisions
  from [SDL2 events and joystick discovery](../apps/retroflux-handheld/src/host.rs).
  Keep SDL2/GLES and SDL 1.2 in separate builds. The Mini receives keyboard
  events (Space = A, left Ctrl = B, Escape = Menu), not a required joystick.
  Preserve system shortcuts and coalesce worker wakes without polling at full speed.
- **Render into borrowed rows.** Implement [Presentation](../crates/retroflux-frontend/src/ui/graphics.rs)
  over a validated surface with dimensions, pitch and pixel format. Keep
  rasterization in `retroflux-ui` and scaling in `retroflux-video`. Reuse
  `SoftwareVideo` and `Viewport::fit`; scale directly into the destination
  during play. Only compose the menu when needed. Bound glyph storage and
  measure peak memory before optimizing. No full-screen RGBA staging buffer
  or per-frame allocation should be necessary for ordinary gameplay.
- **Keep device calls at the edge.** The host owns SDL initialization, event
  translation, surface locks, flip and teardown. Validate the returned mode;
  don't hold pixel pointers across flips. Start with SDL's own rotation and
  buffer management. Don't rotate twice or add direct MI_GFX calls without
  measurements. Keep hardware Libretro cores out of this target.
- **Separate audio transport from resampling.** `retroflux-native` currently
  enables CPAL unconditionally. The Mini SDK doesn't supply ALSA. Reuse the
  existing queue, pacing and converter with an SDL audio callback, validating
  the obtained format and stopping callbacks before releasing their state.
  Leave the launcher's audio server and mixer alone.

## Verification before a card install

1. Compare the CPU renderer against existing GPU fixtures for text, clipping,
   alpha, rounded edges, previews and notifications. Account for RGB565
   quantization. Test padded rows, orientation, repeats, scaling and scanlines.
2. Run the same host windowed on Linux and under ARM QEMU with dummy SDL
   drivers. Exercise key transitions, wakeups, pause/resume, save/load and exit.
   Compare by publication ID, not wall clock; a busy host may skip frames.
   Test audio with a known signal and a controlled callback clock.
3. Check ELF imports against a trusted local firmware runtime. Reserve real
   hardware for driver initialization, buffer reuse and tearing, physical keys,
   speaker output, SD behavior, memory pressure and sustained Game Boy speed.

## Source decisions

- [LessUI `0a55d5c1`](https://github.com/lessui-hq/LessUI/tree/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/miyoomini/platform)
  sets Cortex-A7 hard-float flags, maps keys and uses both direct rendering
  and accelerated blits. Its [launcher](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/paks/LessUI/platforms/miyoomini/init.sh)
  distinguishes VGA and 560p and configures audio by variant.
- [LessUI's SDL fork `0e09195`](https://github.com/shauninman/SDL-1.2/blob/0e0919585f2f809471ba45bdc16624ef4e887bc0/src/video/SDL_video.c#L296-L411)
  can perform 180° rotation and format conversion on flip. LessUI sets
  `GFX_FLIPWAIT=1` and `GFX_BLOCKING=1`; the shadow allocation can fall back
  to asynchronous access. The SDK dummy driver doesn't exercise this path.
- [Onion `07505ea5`](https://github.com/OnionUI/Onion/blob/07505ea58c7bba698d6b9220ff43946a43cac76b/src/common/utils/sdl_direct_fb.h)
  also has a direct framebuffer path with explicit rotation and evdev input.
  Its [RetroArch patch `f9e959f7`](https://github.com/OnionUI/RetroArch-patch/blob/f9e959f7445d2ba0a4dd6279da41a095163767f2/src/gfx/drivers/miyoomini/gfx.c)
  manages blits and fences itself. Don't assume interchangeable SDL builds.
- [RetroArch `69a4f0e`](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/sdl_dingux_gfx.c#L797-L868)
  locks when required and presents pitched software frames and menu textures
  through SDL. These are frontend choices, not Libretro requirements.
