# Clean menu port notes

Use the Studio as a visual and interaction reference, not as a second settings
schema. Keep navigation, settings and actions in the [shared frontend](../../docs/architecture.md).
Use native setting IDs and core option keys, not the prototype's English labels
or array positions. The Studio toolbar and browser input adapter aren't part of
the handheld UI.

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

## Software rendering budget

Target the [Mini software path](../../docs/miyoo-mini.md) first. These are port
constraints to verify, not measurements of a Rust implementation.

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
- On device, compare idle, rapid scrolling, picker open/close and notifications
  over gameplay. Check peak memory, frame-time tails and audio underruns at
  both resolutions. Browser timings cannot establish a handheld frame budget.
