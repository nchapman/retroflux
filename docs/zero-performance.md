# Zero software-core comparisons

Orange Pi Zero 3, four Cortex-A53 cores up to 1.416 GHz, 2 GB RAM,
Mali-G31 (Panfrost), Mesa 25.2.8, SDL 2.30.0. HDMI was disconnected; there
was no desktop. Both release builds requested GLES 2 and reported hardware
GLES 3.1. These are **unpaced software-core to completed GLES draw** times,
not display latency, game speed, power measurements or a comparison of whole
applications. Neither side swaps, presents to a panel or plays audio.

## Repeat the workload

Build only the trusted [contentless fixture](../tools/software-bench.c). On
Linux with SDL2, EGL, GLES, the handheld build dependencies and the
[SDK checkout](https://github.com/nchapman/retroflux-sdk) alongside this one:

```sh
for w in 320 640; do
    cc -std=c11 -O2 -fPIC -shared -I../retroflux-sdk/crates/retroflux-libretro-sys \
        -DWIDTH=$w -DHEIGHT=$((w * 3 / 4)) tools/software-bench.c -o sw$w.so
done
export EGL_PLATFORM=surfaceless SDL_VIDEODRIVER=offscreen SDL_AUDIODRIVER=dummy
RF_BENCH_CORE="$PWD/sw320.so" RF_BENCH_WIDTH=1280 RF_BENCH_RGBA="$PWD/final.rgba" \
    cargo test --locked --release -p retroflux-handheld --features parity \
    --bin retroflux-handheld software_core_to_gles -- --ignored --nocapture
```

For cross builds, use `--target aarch64-unknown-linux-gnu --no-run`, copy the
reported test executable and matching AArch64 fixtures and run the same test
filter on the device. Check for the renderer, fixture timing line and expected
file length: the general parity suite excludes this opt-in benchmark.
Use widths 640, 1280 and 1920 (480, 720 and 1080 rows). Default is 320×240
XRGB8888, nearest, 4:3 Fit.
At 720p also try `sw640.so`, `RF_BENCH_RGB565=1` or `RF_BENCH_REPEATS=1`
separately. Unset unused flags; presence enables them. Repeats send null on
alternate frames but both presenters still draw. The [runner](../apps/retroflux-handheld/src/display/bench.rs)
uses a synchronous libretro session, real frame channel and handheld renderer,
not the worker, event loop, UI draws or pacing.

### Reference setup

Use an external checkout of [RetroArch 1.22.2 gl2](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl2.c#L3373)
(`69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576`, `-O3 -DNDEBUG`, EGL,
OpenGL ES and GLSL enabled). The stock executable alone is not sufficient.
The following instrumentation was local to that checkout:

1. Adapt `gfx/drivers_context/gfx_null_ctx.c` as a fixed-size `pbuffer`
   context. Advertise GLES, GLSL and `eglGetProcAddress`; create an RGBA8 EGL
   pbuffer with client version 2 and the requested output dimensions. Report
   those dimensions, keep the context current and leave swap buffers null.
2. Wrap `video_gl2.frame` around the original `gl2_frame`, calling `glFinish`
   immediately afterward. Record count, dimensions, pitch and duplicate flag
   in memory; flush records only at shutdown. Leave upload, shaders, draw and
   runloop intact. At entry to `gl2_free`, read framebuffer zero once with
   `glReadPixels` (RGBA8, bottom row first). Do not time readback.
3. Run `retroarch -v -c bench.cfg -L /absolute/path/sw320.so --max-frames 211`
   from a fresh directory with the same fixture flags. Set `video_driver = "gl"`,
   `video_context_driver = "pbuffer"`, fullscreen, force aspect, index 0 (4:3),
   null input/audio, no audio, vsync, smoothing, threaded video, frame delay,
   OSD, integer scaling, throttling, auto shaders or overrides. Use stock nearest.
   Reject fallbacks, incorrect renderers, extra passes or missing frames.

Alternate execution order across five pairs per case. The [shared timer](../tools/hardware-timing.h)
measures the same 180 intervals between entries 30 and 210 of `retro_run`,
including host work and GPU completion, not just command submission. Compare
final `width × height × 4` dumps byte for byte within each host across runs and
compare every RGB byte across hosts. Ignore alpha only: the black bars clear
to different alpha values. This checks the last image, not a trace of every
intermediate frame. No readback or extra finish was added to gameplay.

## Measurements

These historical results predate the removal of the handheld scanline effect.
The last three rows used a matching [single pass](../tools/software-bench.glsl)
on RetroArch and cannot be repeated with the current handheld renderer.

Each cell is RetroArch / Retroflux, medians of run means or run statistics.
Times are milliseconds per frame. CPU is process CPU including driver threads,
not GPU time. Peak process RSS in KiB includes startup, the test harness, SDL
and UI allocations on Retroflux, and is not a texture-memory measurement.

| Output / variant | Mean | CPU | p95 | p99 | RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| 480p | 1.374 / 1.154 | 0.903 / 0.689 | 1.491 / 1.255 | 1.541 / 1.317 | 86332 / 90004 |
| 720p | 2.193 / 1.984 | 0.944 / 0.726 | 2.668 / 2.198 | 3.096 / 2.471 | 86344 / 89936 |
| 1080p | 3.516 / 3.334 | 0.898 / 0.745 | 3.826 / 3.496 | 4.242 / 4.381 | 86984 / 89940 |
| 720p, 640×480 input | 5.093 / 3.862 | 3.847 / 2.583 | 5.286 / 4.124 | 8.276 / 4.502 | 94556 / 99024 |
| 720p, RGB565 | 1.714 / 1.601 | 0.494 / 0.379 | 1.757 / 1.664 | 1.850 / 1.751 | 85576 / 89356 |
| 720p, repeats | 1.724 / 1.617 | 0.532 / 0.423 | 2.167 / 1.968 | 2.297 / 2.090 | 86344 / 89892 |
| 480p, scanlines | 3.171 / 2.417 | 0.915 / 0.693 | 3.254 / 2.486 | 3.439 / 2.574 | 86352 / 89972 |
| 720p, scanlines | 6.240 / 4.779 | 1.013 / 0.750 | 6.518 / 4.969 | 6.876 / 5.450 | 86352 / 89904 |
| 1080p, scanlines | 12.937 / 9.955 | 1.172 / 0.923 | 13.415 / 10.364 | 13.658 / 10.770 | 87248 / 89972 |

All 45 pairs matched final RGB. In each row the slowest Retroflux run mean
was below the fastest RetroArch mean. Median frame time fell 5.2–24.2%;
median peak RSS was **higher** by 2.7–4.4 MiB. These are not memory wins.
Plain 1080p p99 was worse in this sample, despite better means and p95.
In 12 additional alternating pairs it reversed (4.042 / 3.509 ms p99,
3.502 / 3.283 ms mean); do not claim a consistent p99 advantage.

Another 12 consecutive pairs at 1080p with scanlines measured 12.914 / 9.901
ms mean and 13.544 / 10.556 ms p99. The hottest sensor read 45.0 °C at the
end. These were repeated short runs with process restarts, not a continuous
thermal endurance test. All 24 additional pairs matched final RGB and had
lower Retroflux means.

## Why the path changed

- A disabled scanline uniform still cost roughly 10 ms at 1080p. In an
  isolated alternating A/B with 240 timed uploads per run, plain 1080p fell
  from 13.236 and 13.366 ms to 3.328 and 3.292 ms with identical RGBA. The
  plain fragment only samples the image. The former scanline pass computed
  strength in the vertex shader to preserve GPU rounding without per-pixel
  smoothstep.
  Computing it on the CPU instead changed four color bytes at 480p.
- RetroArch's [packed texture path](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl2.c#L3078)
  and [quad order](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl2.c#L273)
  are implementation choices, not libretro requirements. Keep RGB565 packed
  through upload, including odd rows. Start interpolation at the top left to
  avoid wrong-row nearest ties at 3:2 on Mali. Use high precision where
  supported for frame and UI coordinates. The UI comparison keeps its original
  one-level tolerance.

## Other paths, not head-to-head results

- Initial 320×240 upload probes (240 frames after 30 warmups, no effects)
  took 0.78 / 1.76 / 5.13 ms for CPU scaling into RGB565 memory and 5.93 /
  7.69 / 11.52 ms for offscreen wgpu GL on Mali at 480p / 720p / 1080p.
  These have different targets and no matched RetroArch run.
- Offscreen Vulkan selected CPU llvmpipe (9.13 / 16.98 / 34.27 ms), not
  Mali. PanVK declined this GPU without an unstable override. The handheld
  rejects software Vulkan; do not enable the override or report CPU rendering
  as a hardware result. No Vulkan or Wayland swapchain comparison was possible.
- The shared-context GLES diagnostic requires `MESA_GLES_VERSION_OVERRIDE=2.0`
  as in `mise run handheld:test`; otherwise the diagnostic rejects the newer
  preferred API. With the override, both launches, repeats and transitions to
  software and back passed. This is a correctness test. The reference pbuffer
  has no second context or worker and is not a matched shared-GPU benchmark.
