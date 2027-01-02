# Clean menu reference

**Rust design:** Clean for the default menus and unthemed library, with Geist
Variable, mint (`#69eed1`) and Reveal. Retro and Friendly are visual comparisons
in Studio only. There are no Retro or Friendly modes in Rust. Keep installed library
themes working. Use a controller for a system and a cartridge for a game.
The stock background follows the accent; themed surfaces use the theme's
primary color or a precomputed system tint, never screenshot sampling.

Use the Studio as a visual and interaction reference, not as a second settings
schema. Keep navigation, settings and actions in the [shared frontend](../../docs/architecture.md).
Use native setting IDs and core option keys, not the prototype's English labels
or array positions. The Studio toolbar and browser input adapter aren't part of
the runtime UI.

## Start here

From the checkout root, run `cd tools/menu-studio`, `npm ci`, then `npm run dev`
(Node 26 tested). Open the local URL printed by Vite. Use **Library** to launch,
return to the pause menu and confirm **Quit Game**. **Controls** lists keyboard
and controller bindings. **Expand** removes the Studio frame. Run `npm test`
and `npm run build` in the same directory to check the reference.

See the [Rust component guide](../../docs/ui.md#compose-a-clean-screen) and
[shared Clean components](../../crates/retroflux-ui/src/clean.rs). For visual
or behavior changes, verify these flows in order:

1. Start with one end-to-end slice: the unthemed library, launch, pause,
   resume and confirmed quit with Instant. Preserve selection on return.
   Trace [Application](../../crates/retroflux-frontend/src/application.rs),
   [GameScreen](../../crates/retroflux-frontend/src/game.rs) and the existing
   [pause flow](../../crates/retroflux-frontend/src/pause.rs). Use
   [Preview.tsx](src/Preview.tsx) and [preview.css](src/preview.css) for visual
   comparisons, including the shaded frozen gameplay behind Pause.
2. Share the row behaviors below across [menus](../../crates/retroflux-frontend/src/menu.rs)
   and [settings](../../crates/retroflux-frontend/src/settings.rs). Compare
   [menu.ts](src/menu.ts), [library actions](src/LibraryActions.tsx),
   [controls](src/Controls.tsx) and [toast samples](src/toasts.tsx). Exercise
   controller, keyboard and pointer paths, including cancellation and focus
   restoration. Don't port mock games, saves or settings values.
3. Add the transition policy below in the frontend. Pass composition work to
   [Presentation](../../crates/retroflux-frontend/src/ui/graphics.rs), not
   menu navigation or session ownership. Compare [scene.ts](src/scene.ts) and
   [Portal.tsx](src/Portal.tsx) for timing and input behavior only. The Studio
   uses a still image; it cannot validate live playback or renderer budgets.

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

### Rust implementation and remaining hardware checks

[Portal](../../crates/retroflux-frontend/src/game/portal.rs) selects fresh game
publications on launch, with a fixed library display list. It doesn't cache a
second framebuffer. On confirmed exit the renderer currently uses the paused
game frame: the circle contracts but emulation does **not** resume. Live exit
is still a design target, subject to the save constraint below. The frontend
exposes an override for presenters to select a cheaper effect; device budgets
have not been established by the Studio or by desktop renderer tests.

Keep all five choices. Prefer **Reveal**. If a renderer can't hold both sources
or meet the measured playback budget, use **Fade** for that handoff without
changing the saved preference. Decide before starting, not midway or by device
name. Reduced motion always uses **Instant**. Keep game transitions separate
from themed library navigation and its simulated Transitions setting.

- **Launch:** cache the library once. Wait for the first presentable game frame
  before starting the clock. Present fresh frames from the worker inside the
  expanding circle; don't scale or freeze the first frame. Release the cache
  at full coverage. On startup failure restore the selected row and show the
  error rather than leaving input locked.
- **Quit:** prepare the destination library once with the return selection.
  Contract the live game over it, not the pause dialog. Release game resources
  through the normal stop and join path. Never wait on animation completion
  to handle host shutdown, worker failure or surface loss.
- **Lifecycle constraint:** [PlaybackControl](../../crates/retroflux-frontend/src/playback.rs)
  pauses in the menu. The portal defers stop for confirmed exit only; a live exit
  would require an explicit pre-stop phase with neutral input. Advancing a
  paused core can change saves. Resolve and test the save boundary before
  enabling live exit. Don't synthesize Suspend or resume a stopped worker.
- **Input:** discard menu and game actions during the handoff, including
  repeats. Require release of the initiating button before accepting it again.
  Keep host lifecycle events responsive.

Use half the viewport diagonal as the full radius and the Studio easing
`cubic-bezier(.42, 0, .58, 1)`. The wgpu and GLES 2 shaders discard UI fragments
inside the aperture. RGB565 clips the menu to the spans outside the circle
on each row, leaving the underlying video untouched. Avoid readback and per-pixel
software distance tests.

Verify with visibly changing frames: check that video advances while library
pixels stay unchanged outside the circle, on launch. On quit verify the paused image stays unchanged. Test a delayed
first frame, failed launch, held Select, interrupted exit, reduced motion and
forced fallback. Check save contents, audio continuity and exactly one teardown.
Run `mise run check` from the checkout root alongside the renderer checks below.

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

### Systems grid

Open `/?preview=library`. Use the D-pad or arrow keys to move between
systems and L/R or Q/E to change pages. Select a tile to open its game list.
Back returns to that tile. Try resizing with a system on the second page
selected: the grid reflows around the same selection. Expand should use the
window, not the aspect ratio slider. The space between the title and footer
determines the layout: 2×3, 3×3, 3×2 or 4×2. A short last page keeps the same
tile size and column count.

The [grid](src/SystemGrid.tsx) uses [Controllercons 2.1](https://controllercons.github.io/)
Duotone by Kieran McClung ([SIL OFL 1.1](public/controllercons/LICENSE.txt)).
The shell inherits the theme tint through SVG fill; buttons use a lighter
tone through `currentColor`. Clean marks the selection with a translucent tint
and an accent outline. Retro and Friendly use a solid accent and dark ink.
Game Boy, Game Boy Advance, PICO-8 and All Games use original Studio icons.
The [native Clean grid](../../crates/retroflux-ui/src/clean/grid.rs) uses
the same SVGs. It caches the icon and its drop shadow separately from the
tile's white glaze, inset edges and two focus shadows. Selection changes
the tile, never the artwork. The [frontend](../../crates/retroflux-frontend/src/menu/systems.rs)
uses the grid dimensions from the last layout, not a fixed column count.
Real libraries retain discovery order and fill in counts asynchronously.

### Game previews

Open `/?preview=games` in Studio and move from Harbor Lights to Lemon Loop
(no artwork) to Mint Quest. For examples without catalog metadata, try Moon
Garden (artwork), Ocean Circuit (neither artwork nor play history) and Skybound
(play history). The layout reserves space for the selected game
beside the list, or above it when the two columns would be too narrow. Neither
image availability nor text length should change the list bounds, hit targets
or footer. Keep system browsing full width. The artwork sheet and descriptions
are demo data, not a runtime media-loading strategy.

[Art Book Next at d772d07](https://github.com/anthonycaccese/art-book-next-es-de/blob/d772d07109701d9bd7c9fda305bfef6601105ab8/theme.xml#L245-L400)
separates game art, description, rating and metadata from the text list.
[RetroArch Ozone at 69a4f0e](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/menu/drivers/ozone.c#L6262-L6302)
uses a dedicated thumbnail bar. Clean keeps the preview in place even for a
game without media. The [native stock list](../../docs/library.md#artwork)
uses the same placeholder and fits each image at its original aspect ratio.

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
