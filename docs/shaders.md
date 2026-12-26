# Game shaders

Start with the included [scanlines preset](../examples/shaders/scanlines.slangp):

```sh
mise run ui -- --shader examples/shaders/scanlines.slangp "$HOME/Retroflux"
```

The alternating rows should stay one display pixel high as you enlarge the
window. The library, pause menu, notifications and saved previews should stay
unfiltered. Omit `--shader` to return to your saved Screen Effect preference.

Use a **trusted local** Slang (`.slangp`, `.slang`) or GLSL (`.glslp`, `.glsl`)
file. For example, try the [GLSL version](../examples/shaders/scanlines.glslp)
with the same command. Keep the collection's directory structure: presets
can load other presets, shader source, includes
and lookup images. These paths are not confined to your library. Compilation
runs locally at launcher startup and complex presets can take several seconds.
There is no preset browser or live parameter editor. To tune a preset without
editing the original, save a sibling `.slangp` with a `#reference` line and
parameter overrides, for example:

```ini
#reference "scanlines.slangp"
DARKEN = 0.25
```

## Rendering path

Enable `retroflux-video`'s `slang` feature and call
`Presenter::set_shader_preset(path)` to use the same runtime in a custom host.
A successful load replaces any WGSL chain; `set_shader_passes(&[])` removes
both. A failed load leaves the installed chain intact. The launcher reports
the error and uses your saved settings.

Lookup textures and render targets share an estimated 512 MiB budget.
Lookup images are checked at load time. If render targets exceed the
remaining budget or GPU validation fails during drawing, the presenter reports the error on
stderr and shows unfiltered video until the next reset. Call `clear_frame`
between games to release retained images and reset frame counters.

Software uploads, OpenGL Core and Vulkan frames enter the same wgpu presenter.
The core API is independent of the presentation API: on macOS the shader runs
on Metal. On Linux, requesting a preset skips direct Wayland presentation so
that frames reach the filter chain. Normal sharing and readback fallback rules
still apply. This does not add presets to native direct surfaces or GLES-only
hosts. `run --headless` and Lab comparisons still see the original frame.

## Compatibility and provenance

Shader support is a frontend convention, not a libretro core requirement. We traced
RetroArch `69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576`:
[configuration](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_shader_parse.c),
[GL Core](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers_shader/shader_gl3.cpp#L2492)
and [Vulkan](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers_shader/shader_vulkan.cpp#L2870).
RetroArch's [GL Core backend selection](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L2190)
can route GLSL to [shader_glsl.c](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers_shader/shader_glsl.c#L750).
Its [Vulkan driver](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/vulkan.c#L3959)
accepts Slang, not GLSL. Retroflux also allows GLSL for Vulkan frames.
For GLSL texture wrapping, Retroflux follows RetroArch's `gl` driver for
[original inputs](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl2.c#L4542)
and [intermediate targets](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl2.c#L1634).
The `glcore` legacy path instead clamps intermediate textures to the edge.

The [GLSL adapter](../crates/retroflux-video/src/presenter/slang/glsl.rs)
preprocesses the combined source twice with `VERTEX` or `FRAGMENT`, defines
`PARAMETER_UNIFORM` and preset aliases, then maps loose uniforms, attributes
and varyings into the shared pipeline. `PrevTexture` means the previous
original input; `PassPrev1Texture` means the preceding pass on this frame.
Only the final window pass uses lower-left fragment coordinates, relative
to the game viewport. Textures are tightly sized, without GL padding.
This is not a general desktop GL driver: extension directives, arbitrary
fixed-function state, uniform arrays and custom vertex textures are outside
the supported subset.

Retroflux uses librashader 0.12.1 for preset loading, glslang compilation,
reflection and translation via Naga. The [runtime](../crates/retroflux-video/src/presenter/slang.rs)
owns device resources and records passes in the presenter's command encoder.

- Unscaled intermediate passes follow their input. An unscaled final pass
  uses the game viewport, not the entire window. Explicitly scaled final
  targets get a separate presentation blit. Rotation happens at presentation.
- Presets can use parameters, aliases, lookup textures, mipmaps, per-axis
  scaling, pass feedback and original history. Only fresh images advance
  history and `FrameCount`; redraws and repeated images do not. Previous
  images retain their own dimensions across resizes. Reset and state restore
  start a new history even if the next frame arrives immediately. This can
  differ from RetroArch for animated effects on duplicated frames.
- Limits: 64 passes, 64 lookup textures, 64 prior images and the device's
  binding and texture limits. Combined source is limited to 16 MiB per preset,
  counting repeated includes. Slang includes can nest 32 levels deep. Use SDR normalized or half-float targets. Integer and full-float
  targets, HDR, sensors, reverse playback and multiple subframes are not
  supported. Timing uniforms assume 60 Hz (16,667 µs). Border clamp falls
  back to edge clamp on devices without border support. Cg presets are
  unsupported. Not every shader translates to WGSL.

## Verification

`mise run video:check` checks GPU pixels for orientation, encoded midtones,
viewport scaling, history, feedback and reset. `mise run sdk:graphics` exercises
synthetic Pulse frames. On macOS also run `mise run sdk:graphics:macos-vulkan`
with a Vulkan driver. These checks do not require games or firmware.

To smoke-test external presets, point `RETROFLUX_SLANG_SHADERS` at a trusted
[libretro/slang-shaders checkout](https://github.com/libretro/slang-shaders/tree/3f4b8a3570d77de3f954effe053f62e855350885)
when running `mise run video:check`. The [test list](../crates/retroflux-video/src/presenter/tests/slang.rs)
includes SMAA, CRT-Royale and CRT Guest Advanced. Set
`RETROFLUX_GLSL_SHADERS` to a [libretro/glsl-shaders checkout](https://github.com/libretro/glsl-shaders/tree/69d34290a8bb300764b7fcf4171c820874c6e09a)
for CRT Pi, CRT Guest Dr Venom Fast, super-4xBR and other GLSL tests.
The smoke test checks that the chain stays active after drawing and resizing.
It does not compare pixels with RetroArch.

For a pixel comparison, use RetroArch's built-in image viewer with a synthetic
PNG. Set `video_gpu_screenshot = "true"`, disable notifications and smoothing,
and use `vulkan` for Slang or `gl` for GLSL. Capture with `--set-shader=PATH
--max-frames=8 --max-frames-ss --max-frames-ss-path=FILE`. Check the log for
fallbacks: RetroArch can save a stock screenshot even when compilation fails.
Match the **physical** screenshot dimensions, not the window size in points,
and compare RGB without resizing. Check nearest first to catch cropping,
rotation or color conversion. Feedback shaders also require matching the
number of actual shader draws.

On Apple Silicon, a 256×192 pattern of ramps, bars, checkerboards and shapes
at 1536×1152 exposed the wrap difference: with bilinear sampling the first
corner channel was 86 in RetroArch and 255 with forced edge clamping. The
[GPU regression](../crates/retroflux-video/src/presenter/tests/slang/compat.rs)
checks this corner on both original and intermediate textures, plus explicit
edge clamping. It also checks the low byte of GLSL FXAA’s `0.587 / 0.299`
coefficient. Dividing the decimal constants before rounding them to single
precision changed the result by one bit, enough to change the edge direction
on checkerboards.

Apple’s `gl` driver rejects `#version 130`. For Super-4xBR 3D 4P, Adaptive
Sharpen and CRT Guest Dr Venom Fast, use RetroArch `gl` on Mesa to test the
unmodified shaders. Keep driver comparisons separate: on the pattern above,
Super-4xBR produced a peak channel difference of 121 between RetroArch on
Mesa llvmpipe and on macOS. This control used `#version 120` on both drivers;
verify that changing only the version directive leaves Mesa’s output unchanged
at every pass before using it as a control.
