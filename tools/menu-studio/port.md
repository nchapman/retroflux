# Clean menu port notes

Use the Studio as a visual and interaction reference, not as a second settings
schema. Keep navigation, settings and actions in the [shared frontend](../../docs/architecture.md).
Use native setting IDs and core option keys, not the prototype's English labels
or array positions. The Studio toolbar and browser input adapter aren't part of
the runtime UI.

## Four row behaviors

| Row | Left / right | Select | Example |
| --- | --- | --- | --- |
| Action | No change unless it has a slot | Run or ask for confirmation | Save State, Quit Game |
| Group | No change | Open child list; Back restores the parent cursor | Emulator → Video |
| Switch | Toggle | Toggle immediately | Sound |
| Choice | Step through values | Open the shared picker | UI Size, Region |

Keep the highlighted picker value separate from the committed value. Back
cancels. UI Size clamps at the ends and shows only the percentage. Colors,
button bindings and discs add a swatch, keycaps or an icon to the same choice
row. A disc change must be confirmed even when initiated with an arrow.
Use a switch only for a known boolean mapping, not every two-value core option.

Use the same title, list, contextual help and button legend for settings and
the library. A slot preview is a side panel, not ten thumbnails. The list,
confirmation, details and search keyboard share a dim backdrop. Only the top
panel handles input. A toast is a separate, non-modal message, not another
menu. The Studio shows one example at a time; it doesn't define runtime core
message priority, targeting or lifetime.

## Launch and quit

Use the portal only when entering a game from the library or confirming Quit
Game. Pause, resume, reset, load and ordinary navigation stay immediate.
**Try launch** and **Try quit** in the Studio replay the effect without having
to navigate the menus.

Iris closes a centered circle to black, switches scenes while covered, then
opens from the center. The open radius is half the viewport diagonal. Shutter
uses two horizontal panels; Fade goes through black. The prototype closes in
245 ms, holds for 45 ms and opens in 335 ms. Instant and reduced motion skip
both phases. Don't queue input across the handoff.

Reveal instead opens the game frame directly over the library in one 480 ms
pass. On quit the same circle contracts to uncover the library. No black
midpoint or zoom: the game keeps its final scale throughout.

For the port, wait for the first game frame before opening. Iris needs only
one scene at a time: software can cover the outside of the circle with two
opaque spans per row. Reveal needs both sources briefly. Reuse the first or
last game frame over a static menu, copying only the span inside the circle
on each row. Neither effect needs a per-pixel distance test. Measure memory
and frame time on each renderer before choosing a default.

## One responsive layout

The Studio's 4:3, 16:9 and 1:1 presets are test fixtures, not layout modes.
Use one Flexbox-style layout driven by the available width, height and measured
content. In Menu Studio, drag the aspect ratio slider to explore shapes between
and beyond the presets. Expand fills the browser viewport; resize the window
to test arbitrary dimensions. Keep the shape controls outside the menu itself.

- Size the header, category navigation, help and button legend to their content.
  Give the list the remaining height. Show complete rows and scroll to keep the
  selection visible.
- Scale type and spacing continuously within readable bounds, respecting UI Size.
  Let labels and values share the available width. Reflow when content no longer
  fits, not when the viewport crosses a named aspect ratio.
- Size dialogs to their contents within the viewport. Cap content width on
  wide screens so labels and values stay easy to scan together.

Verify by resizing continuously through and beyond the presets, including
narrow and ultrawide windows. Try long labels and both UI Size extremes. Check
that focus stays visible and that help, controls and toasts don't overlap.

## Performance across rendering pipelines

Use the same layout, interactions and drawing primitives on wgpu, GLES 2 and
software RGB565. Keep rendering costs predictable and memory bounded without
separate platform menus or a low-end visual mode. The [Miyoo Mini](../../docs/miyoo-mini.md)
is a useful constrained test case, not the target that defines the design.
These are port constraints to verify, not measurements of a Rust implementation.

- Submit existing quads, images and atlas glyphs. Rasterize icons and rounded
  masks at the active scale. Cache the static background by viewport and tint;
  don't sample artwork or regenerate gradients as the cursor moves. Dim a
  frozen image once, without blur or display readback. One extra full-size
  RGB565 image costs 600 KiB at 640×480 or 822.5 KiB at 752×560. Don't retain a
  full-size surface per system, dialog or animation frame.
- Lay out only the visible rows and clip the list. Reuse filtered indexes and
  measured text until their inputs change. The Studio renders short fixture
  lists, not a ROM collection. RetroArch's [RGUI idle check](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/menu/drivers/rgui.c#L5072-L5086)
  and [visible range](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/menu/drivers/rgui.c#L5171-L5180)
  are useful precedents, not libretro requirements.
- Redraw for input, changed data, expiry or active motion. A settled menu or
  persistent status should request no animation frames. Keep input responsive
  independently of redraw. Gameplay still presents its own frames.
- Use elapsed time, not frame counts. Keep the 120 ms switch slide and 160 ms
  toast fade/offset. Change progress by clipping a strip; use 12 spinner phases
  per second only while indeterminate. Skip the 155 ms full-screen pause fade
  first if blending is expensive. Reduced motion should settle immediately.
- On representative hardware for each pipeline, compare idle, rapid scrolling,
  picker open/close and notifications over gameplay. Check peak memory, input
  latency, frame-time tails and audio underruns at multiple viewport sizes.
  Browser timings can't establish a runtime frame budget.
