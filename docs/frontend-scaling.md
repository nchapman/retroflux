# Game aspect and scaling

**Design proposal, not a list of available settings.** Retroflux currently
[offers Aspect and Integer](../crates/retroflux-frontend/src/pause/pages.rs#L210-L223).
Both use the core's display aspect. The ordinary game draw uses nearest
sampling. This note defines pictures to compare before choosing renderers,
menu labels or new settings.

Consider a 256×224 game intended for a 4:3 TV on a 640×480 display:

| Shape | Show the whole game as large as possible | Keep whole multiples of the source rows |
|---|---:|---:|
| Core (4:3) | 640×480 | 597×448 |
| Base grid (8:7) | 549×480 | 512×448 |

Moving **down** changes the shape of the artwork. Moving **across** changes
how much screen it uses. Both pictures on the right have exactly two display
rows per source row. Only the lower right also has two columns per source
column. A filter can't choose the right shape for the player, and choosing
Integer doesn't tell the renderer whether it needs a filter.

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
- **Stretch** ignores both and uses the shape of the available game surface.
  It need not be a third aspect preference; it has only one useful size.

Keep **base geometry**, **submitted frame** and **surface** distinct. If the
core sends 512×224 instead of 256×224 without changing geometry, neither row
of the table should suddenly become twice as wide. The samples have changed,
not the shape. A preference for literally square *submitted* pixels would do
something different. Don't silently substitute it for the base grid.

Resolve the shape in source coordinates. On a [quarter turn](frontend-rotation.md),
swap the submitted dimensions and invert the aspect once for 90° or 270°.
Use the turned dimensions below. Reconsider the shape and available choices
when the core changes geometry, not every time a frame changes resolution.

## How large?

These are working names. The first three rules work with **either** shape.

| Rule | Intended picture | What the player gives up |
|---|---|---|
| **Aspect** (fit, default) | Largest complete picture of the chosen shape. Fractional sizes relative to the source are fine. | Some pixels may need blending. |
| **Integer** (Pastime's Native) | Largest complete picture with a whole number of display rows per submitted row. | More unused screen; columns may still be fractional. |
| **Cropped** | Round the fit up to an integer row multiple and clip the excess at the edges. | Parts of the game, possibly including text or the HUD. |
| **Fullscreen** (stretch) | Show the complete frame across the entire available surface. | Proportions can change. No clipping. |

For fit, constrain the limiting dimension to the surface and round the other
to the nearest pixel (at least one). For an integer step `n` and submitted
height `h`, the picture is `round(n × h × DAR)` by `n × h`. Round the final
width only: `round(448 × 4/3)` is 597, not `2 × round(224 × 4/3)` = 598.
Use the largest fitting step for Integer. For Cropped, keep that step if it
already touches either edge pair; otherwise try the next step. If even 1×
doesn't fit, propose fit for both rather than losing content on a small screen.

Center the **full picture** first. Put an odd extra pixel of border or crop
on the right or bottom. Paint unused space black. Clip without rescaling the
visible part or resetting the sampling grid at the clip edge. These are
picture dimensions **before** clipping, not GPU allocation sizes:

| Submitted frame and shape | Surface | Aspect | Integer | Cropped candidate |
|---|---|---|---|---|
| 240×160, 3:2 | 640×480 | 640×427 | 480×320 | 720×480 |
| 160×144, 10:9 | 720×720 | 720×648 | 640×576 | 800×720 |
| 160×144, 10:9 | 1280×800 | 889×800 | 800×720 | 960×864 |
| 256×240, 4:3 | 640×480 | 640×480 | 640×480 | 640×480 |
| 256×224, 4:3, turned 90° | 640×480 | 360×480 | 192×256 | 384×512 |

Cropped is **not** a promise to cover the screen. On the square display it
loses 40 display pixels per side. On 1280×800 it loses 32 at top and bottom
and still leaves 160 on either side. A fill-at-any-cost rule would crop much
more. Fullscreen always uses the surface dimensions in the second column.

**Open decision: how much loss is acceptable?** In the opening 4:3 example
the next step is 896×672. Over a quarter of the picture disappears on each
axis in total. Pastime's inherited guard falls back to fit here (see below).
Compare that with omitting an excessive crop from the picker. Don't silently
turn Cropped into stretch or change the game's aspect to make it fit.

## What should the player see in the menu?

Pastime's useful insight is that the dimensions of the decision need not be
separate controls. One picker can offer Aspect, Integer, Cropped and Fullscreen
for a 3:2 GBA game. For the 4:3 example it can additionally offer **Aspect
(8:7)**, **Integer (8:7)** and **Cropped (8:7)**. Show the effective ratio in
the description of the core choices too. Never offer a second Fullscreen.

Treat shape and sizing as independent intent even if we show a single list.
If the two ratios coincide, show one set without overwriting a saved base-grid
preference. Don't collapse distinct preferences just because they happen to
produce the same rectangle on this display. Compare a combined picker with
separate shape and size controls before settling the UI. Neither requires a
choice of interpolation algorithm.

## What should the pixels look like?

Judge the ordinary game draw against the **actual oriented frame and full
picture**, axis by axis, not the name of the mode or the clipped rectangle.

- At 1× or exact enlargement, reproduce the source values in uniform blocks.
  Never soften an exact axis to correct a fractional one. The 256×240 case
  above needs help horizontally (2.5×) but not vertically (2×).
- For fractional enlargement, aim for flat interiors and stable thin features
  in motion. As a reference, an output pixel entirely inside one source pixel
  keeps its value; one straddling a boundary mixes by coverage. At 3 → 8,
  `A B C` becomes `A A (2A+B)/3 B B (B+2C)/3 C C` along that row.
- For reduction, account for the whole source footprint. Alternating black
  and white lines shouldn't vanish or flash as they scroll. Test mixed
  enlargement and reduction too; an enlargement shortcut isn't a general
  downsampler.

These are visual targets, not a required kernel. Compare one-pixel scrolling
stripes, checkerboards, text, diagonals and edge markers as well as stills.
[Custom shaders](shaders.md) keep control of their input and sampling. Don't
insert a rescaled image ahead of a preset that expects original source rows.

## Implementation and verification order

1. **Prove geometry first.** Turn the tables into shared tests for
   [viewport fitting](../crates/retroflux-video/src/software.rs#L355-L417),
   including all turns, odd margins, small surfaces, geometry changes and
   repeated frames. Cropping needs a logical picture and a visible intersection;
   today's unsigned, in-bounds viewport alone can't describe both.
2. **Keep one frontend decision.** The [SDK](../crates/retroflux-core/src/video.rs)
   separates geometry from submitted samples. The [libretro exporter](../crates/retroflux-libretro-export/src/geometry.rs)
   and [loader](../crates/retroflux-libretro/src/loader/environment.rs) carry
   nominal geometry. The [native window callback](../crates/retroflux-libretro/src/loader/callbacks.rs#L242-L255)
   currently passes a resolved aspect and frame size; those alone can't recover
   a different base ratio. Check that equivalent facts reach all presenters,
   including paused redraws, resize and changes without a new frame.
3. **Compare implementations against the same pictures.** Keep exact copies
   cheap. Try cached spans and reused RGB565 rows on the [Mini](miyoo-mini.md),
   and adjusted texture coordinates in the existing final draw on GLES, wgpu
   and native GL/Vulkan. Measure rather than assume parity. Avoid extra full
   frames, GPU readbacks or steady-state allocations for ordinary enlargement.
4. **Verify the player experience.** Compare visible output separately from
   Lab's unscaled `SCREEN` and replay digests. Keep menus, notifications and
   [save previews](frontend-rotation.md#ownership-and-capture) independent of
   gameplay clipping. Run the [presentation gate](hardware-bench.md#presentation-gate).
   Measure emulation throughput, pacing and audio as well as draw time. On the
   Mini, include conversion and scanout: blending vertical boundaries can cost
   [repeated-row reuse](../apps/retroflux-handheld/src/miyoo/scanout.rs) downstream.

## Source notes

These are source observations, not measurements on the devices.

- [libretro geometry](../crates/retroflux-libretro-sys/libretro.h#L8454-L8498)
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
  least as large as the corresponding base dimension triggers fit. In the
  opening example their 3× width is 897, so the excess is 257 ≥ 256.
  The proposed final-width rounding preserves Retroflux's existing Integer
  behavior rather than reproducing that intermediate rounding.
