# Game aspect and scaling

The [shared frontend](../crates/retroflux-frontend/src/pause/pages.rs)
chooses the picture. All presenters use the same [geometry rules](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-frame/src/software.rs).
Stock presentation uses area coverage for fractional enlargement on wgpu,
GLES, native GL and Vulkan, and software RGB565. Exact multiples stay sharp.
The player chooses the picture size and shape, not a filtering backend.

## Two player choices

1. **Aspect Ratio** — what shape should the picture have? Default to **Core**.
   Offer the **Base grid** ratio when it differs. Show the actual ratios,
   for example **Core (4:3)** and **Base grid (8:7)**.
2. **Scaling** — how should the picture use the screen? Default to **Fit**.
   Also offer **Native**, **Integer**, **Cropped** and **Fullscreen**.

Keep Pastime's distinction between shape and size, but use two short lists
rather than one list of combinations. Fit and Cropped honor Aspect Ratio.
Native and Integer lock the shape to the submitted pixels; Fullscreen locks
it to the surface. Show why the aspect control is inactive in those modes.
Remember the player's choice when it doesn't apply or the two ratios coincide.
Switching back to Fit should restore it.

For a 256×224 game intended for a 4:3 TV on a 640×480 display:

| Scaling | Picture | What it means |
|---|---:|---|
| Native | 256×224 | One display pixel per submitted pixel, centered. |
| Integer | 512×448 | Every pixel is a 2×2 block. |
| Fit, Core (4:3) | 640×480 | The complete picture at TV proportions. |
| Fit, Base grid (8:7) | 549×480 | The complete picture at nominal grid proportions. |
| Cropped, Core (4:3) | 640×480 | The overscale guard rejects excessive loss and uses Fit. |
| Cropped, Base grid (8:7) | 768×672 before clipping | The guard accepts 3×; only the central 640×480 is visible. |
| Fullscreen | 640×480 | Stretch the entire frame, even on a differently shaped display. |

Old settings files called the 597×448 picture **Integer**. It has two
output rows per input row but about 2.33 columns per input column. It
remains active as **Whole rows** until the player changes the setting.
New **Integer** selections use a distinct saved value (`IntegerPixels`).

## Which shape?

- **Core** (default): the intended display aspect ratio, or **DAR** (picture
  width divided by height). Use the core's positive aspect, otherwise the
  ratio of its nominal **base** width and height. This is the shape to use
  when the player wants the proportions the core recommends.
- **Base grid**: use base width divided by base height even when the core
  supplies a different DAR. This gives square pixels at the nominal resolution.
  In the example above the grid is 8:7, not the shape of one pixel. The
  implied pixel aspect ratio at 4:3 is `(4/3) / (8/7) = 7/6`: each nominal
  pixel is wider than it is tall.

Keep **base geometry**, **submitted frame** and **surface** distinct. Following
RetroArch, derive the core and base ratios from geometry, and use the current
frame dimensions for pixel counts. If a game switches from 256×224 to 512×224
without reporting a geometry change on the display above:

- Fit stays 640×480 at 4:3 or 549×480 at 8:7. Recompute the sampling, not the
  shape. A doubled row width doesn't mean a TV twice as wide.
- Native changes to 512×224. Integer also becomes 512×224 because only 1×
  fits. These modes intentionally follow the actual grid, even when that
  changes the picture's proportions.
- Re-evaluate Cropped using the current frame height. If the core actually
  changes base dimensions or aspect, refresh the aspect choices and layout.
  Don't reset the player's preferences.

On a 90° or 270° [rotation](frontend-rotation.md), swap the submitted and base
dimensions. Don't invert an aspect the core reported: like RetroArch, treat it
as the shape on screen, after the turn. Use the turned dimensions below.

## How large?

For a submitted frame `w × h` and available game surface `W × H`:

- **Fit** shows the largest complete picture at the selected display aspect.
  Constrain the limiting dimension and round the other to the nearest pixel
  (at least one). Fractional enlargement and reduction are both allowed.
- **Native** is exactly `w × h`. **Integer** is `n × w` by `n × h`, where
  `n = min(floor(W / w), floor(H / h))`. Never stretch one axis, interpolate
  or crop to satisfy either label. If 1× won't fit, temporarily use Fit and restore
  the requested mode as soon as it fits.
- **Cropped** follows RetroArch's vertical-axis overscale rule below. It can
  remove text or HUD elements. It does not promise to cover the whole screen.
- **Fullscreen** maps the entire frame to `W × H`. No bars or clipping;
  proportions may change.

### Cropped: limit the loss on each display axis

Use an aspect-corrected step `c = round(h × DAR)` pixels wide and `h` high.
If the step is too large to fit at 1×, use Fit. Otherwise choose
`n = min(ceil(W / c), ceil(H / h))`. The candidate is `n × c` by `n × h`.
This rounds the width **before** multiplication, unlike legacy Whole rows. If the excess width is at least the base width **or** the excess
height is at least the base height, use Fit at the selected aspect instead.
The guard compares against the base dimensions, not a percentage. Unlike
[RetroArch 69a4f0e](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_driver.c#L2720-L2727),
we swap the base thresholds on quarter turns so they match the axes of the
displayed picture. For example, turn a 320×240 game on a 720×720 display:
the 720×960 candidate loses 240 rows, less than the turned height of 320.

If the full crop would exceed the GPU viewport or an intermediate target's
dimension limit, use Fit with the same aspect for this draw. Keep Cropped
selected and try it again on resize, including while paused.

In the opening example, the core step is 299×224. At 3× the candidate is
897×672; the excess width is 257, just over the 256 threshold. At 8:7 the
excess is 128×192, below both thresholds. The guard is not a guarantee that
every accepted crop is small.

Center the **full picture** first. Put an odd extra pixel of border or crop
on the right or bottom. Paint unused space black. Clip without rescaling the
visible part or resetting the sampling grid at the clip edge. These are
picture dimensions **before** clipping, not GPU allocation sizes:

| Submitted frame and selected shape | Surface | Fit | Integer | Cropped |
|---|---|---|---|---|
| 240×160, 3:2 | 640×480 | 640×427 | 480×320 | 720×480 |
| 160×144, 10:9 | 720×720 | 720×648 | 640×576 | 800×720 |
| 160×144, 10:9 | 1280×800 | 889×800 | 800×720 | 960×864 |
| 256×240, 4:3 | 640×480 | 640×480 | 512×480 | 640×480 |
| 256×224, 4:3, turned 90° | 640×480 | 360×480 | 224×256 | 384×512 |

On the square display Cropped loses 40 display pixels per side. On 1280×800
it loses 32 at top and bottom and still leaves 160 on either side. A rule
that always filled the screen would crop much more.

## What should the pixels look like?

**Use integer enlargement followed by interpolated reduction as the visual
reference for fractional enlargement.** The goal is balanced pixel widths
and heights, sharp interiors and stable thin features in motion. This is a
sampling decision, not another size or a requirement to allocate a large image.

For example, consider the 240×160 GBA frame above. Three ways to use 3×:

- **Cropped:** center 720×480 and discard 40 columns at each edge.
- **Fit:** imagine a 720×480 image made of exact 3×3 blocks, then interpolate
  the **entire** image down to 640×427. No game content is lost.
- **Fullscreen:** reduce that same image to 640×480. Only the horizontal
  axis needs interpolation; leave the three identical rows intact.

For repeatable comparisons, use the smallest whole enlargement that reaches
the target on each enlarged axis, followed by pixel-center aligned linear
sampling of that expanded grid. Compare against the **full picture** before
clipping. A direct sampler can reproduce the result without storing the grid.

For example, horizontally the GBA case repeats every three source pixels.
With the reference above, `A B C` expands to `AAA BBB CCC`, then reduces to
these eight output samples:

```text
A  A  (11A + 5B)/16  B  B  (5B + 11C)/16  C  C
```

**Stock fractional enlargement uses area coverage.**
Weight each source pixel by how much of the output pixel it covers. In the
same example, only two of eight samples still need a horizontal blend:

```text
A  A  (2A + B)/3  B  B  (B + 2C)/3  C  C
```

Each source pixel now contributes exactly 8/3 output pixels before rounding.
The visual reference gives A and C slightly more weight than B. This is why
we compare sharpness and stability in motion rather than require a byte match
to the reference. Test optimized coverage implementations against the coverage
weights themselves, including rounding to the destination format.

At 1× or exact enlargement, reproduce the source values in uniform blocks.
Never soften an exact axis to correct a fractional one. When actually shrinking
a source below 1×, account for its footprint: alternating black and white
lines shouldn't vanish or flash as they scroll. Test mixed axes too.

Compare one-pixel scrolling stripes, checkerboards, text, diagonals and edge
markers as well as stills. [Custom shaders](shaders.md) keep control of their
input and sampling. Don't insert a rescaled image ahead of a preset that
expects original source rows.

## Implementation and verification

1. **Geometry.** The [viewport tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-frame/src/software.rs)
   cover odd margins, small surfaces and resolution changes. Signed origins
   describe a full picture extending beyond the surface. Clip to the drawable
   without changing the texture coordinates.
2. **One frontend decision.** The [SDK](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-core/src/video.rs)
   separates geometry from submitted samples. The [libretro exporter](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/src/geometry.rs)
   and [loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/environment.rs) carry
   nominal geometry. The [native window](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/native.rs)
   keeps geometry and rotation separate from the retained texture so a redraw
   can change the layout without a new frame.
3. **wgpu and native GL/Vulkan.** The [shared stock shader](../crates/retroflux-video/src/presenter/coverage.wgsl)
   adjusts coordinates for a single hardware-filtered sample. Compare the
   submitted frame against the full viewport in source axes. Exact multiples
   on both axes retain the nearest draw. Sampling follows the texture's transfer
   function: sRGB textures blend in linear light. Reduced axes use ordinary
   linear filtering, not a full area downsampler. No additional render target,
   readback or shader pass is needed. Only the stock pipeline binds the
   clamped linear sampler. [Native GL](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/native/renderer.rs)
   and [Vulkan](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/native/scene.rs)
   sample the retained image, never the core's reusable target.
4. **Handheld GLES.** The [blitter](../apps/retroflux-handheld/src/display/texture.rs)
   treats shared textures and software uploads alike. [GLES 2](../apps/retroflux-handheld/src/display/coverage.frag)
   computes the covered fraction in the fragment shader. On GLES 3 the
   [coordinate cache](../apps/retroflux-handheld/src/display/coverage.rs)
   exploits the repeating grid: an axis has a period of
   `extent / gcd(source, extent)` display pixels. A nearest-sampled RG32F
   tile holds up to 4096 coordinate pairs (32 KiB). For longer periods a
   single row holds two independent axis tables instead. If the row would
   exceed the texture limit, use the GLES 2 shader. All paths take one linear
   sample of the original image, with the same reduction rule as wgpu.
   GLES 2 drivers without high-precision fragment arithmetic use nearest
   rather than amplify coordinate rounding into visible stripes. All four
   GPU paths log recoverable coverage shader rejections and keep nearest
   available; this does not suppress device loss or allocation errors.
5. **Software RGB565.** The [software scaler](../crates/retroflux-video/src/rgb565/scaler.rs)
   blends in RGB565, rounding the horizontal and vertical results separately.
   It uses cached boundaries for common 1–4× widths and a general map for
   rotations, clipping and other ratios. Exact axes repeat source pixels;
   reduced axes retain nearest sampling. There is no intermediate enlarged
   texture. Check streamed and composited output on the same rotated display.

**Verify the player experience at each stage.** Compare visible output
separately from Lab's unscaled `SCREEN` and replay digests. Keep menus,
notifications and [save previews](frontend-rotation.md#ownership-and-capture)
independent of gameplay clipping. Run the [presentation gate](hardware-bench.md#presentation-gate).
Measure emulation throughput, pacing and audio as well as draw time. On the
Mini, include conversion and scanout: blending vertical boundaries can cost
[repeated-row reuse](../crates/retroflux-video/src/rgb565/scanout.rs) downstream.

## Source notes

These are source observations, not measurements on the devices.

- [libretro geometry](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L8454-L8498)
  defines nominal and maximum sizes and the fallback for nonpositive aspect.
  It allows a frontend to ignore the aspect. The picker, rounding, crop and
  sampling rules are frontend choices, not ABI requirements.
- [Pastime 1350fa0](https://github.com/nchapman/Pastime/blob/1350fa06ef939fcfdf76e6a48b1344e5b6a35317/menu/drivers/pastime.c#L3927-L4093)
  compares core and base ratios with an absolute tolerance of 0.005 and maps
  choices to aspect, integer enablement and under/overscale. Its [picker](https://github.com/nchapman/Pastime/blob/1350fa06ef939fcfdf76e6a48b1344e5b6a35317/menu/drivers/pastime.c#L4456-L4513)
  hides redundant base variants. [LessUI 0a55d5c](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/player/player_scaler.c#L67-L111)
  instead sizes Native and Cropped from source dimensions directly.
- [RetroArch 69a4f0e](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_driver.c#L2420-L2728)
  and [Pastime's driver](https://github.com/nchapman/Pastime/blob/1350fa06ef939fcfdf76e6a48b1344e5b6a35317/gfx/video_driver.c#L2458-L2769)
  round the aspect-corrected width at 1×. With the default vertical integer
  axis, overscale takes the smaller of the two ceiling factors. Excess at
  least as large as the corresponding base dimension triggers fit.
- At the same RetroArch revision, [frame refresh](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_driver.c#L3779-L3784)
  updates cached dimensions. [Geometry changes](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2934-L2962)
  refresh the [aspect selection](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_driver.c#L2058-L2073);
  [square](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_driver.c#L1703-L1735)
  and [core](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_driver.c#L1946-L1974)
  derive from nominal geometry. Strict Native and Integer are our choices,
  not claims about RetroArch's default integer behavior.
- [LessUI's GL path](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/common/gl_video.c#L1389-L1459)
  distinguishes Sharp (nearest), Crisp (integer nearest then linear) and
  Soft (linear). Its [prescale](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/common/gl_video.c#L709-L726)
  uses 4× or 1×, not the per-axis reference above. At this revision the
  [Mini's sharpness hook](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/miyoomini/platform/platform.c#L619-L623)
  does nothing. The GL implementation is not evidence of Mini performance.
