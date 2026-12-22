# Controller-first UI

The desktop, [Android](android.md) and [Linux handheld](handheld.md) launchers run the same
[Rust frontend](../crates/retroflux-frontend/src/application.rs).
Run `mise run ui` to try it on desktop.
Without arguments it generates 10,000 entries per system, keeps favorites in
memory and never opens a ROM or loads a core. Pass the parent of `ROMs/`, e.g.
`mise run ui -- "$HOME/Retroflux"`, to [launch games](library.md#launch-games).
Use a trusted root: it can contain executable cores. Add `--browse-only`
to disable playback.

Press **S** (controller **Start**) → **Theme** in Appearance to switch
between the stock browser and [installed themes](emulationstation-themes.md#using-a-theme).
Confirm to return to the same library location. Use `mise run ui -- --theme DIR`
to try a theme with the demo. On a grid or
carousel, left and right move between entries rather than paging.

| Action | Keyboard | Controller |
| --- | --- | --- |
| Move | Up / Down | D-pad up / down |
| Page | Left / Right or Page Up / Page Down | D-pad left / right or L2 / R2 |
| Previous / next initial | Q / E | L / R |
| First / last | Home / End | — |
| Open, play, toggle demo favorite or apply | Enter or Space | A (east) |
| [Game actions](library.md#favorites) | Y | Y |
| Launch fresh (skip automatic resume) | X | X |
| Back | Escape or Backspace | B (south) |
| Appearance (UI size if no themes installed) | S | Start |
| Toggle fullscreen | F | — |

Tap past either end to wrap. Hold to scroll faster and stop at the boundary.
In a real folder, L goes to the start of the current initial group, then
the previous group. R goes to the start of the next. In
[Recently Played](library.md#recently-played), [Collections](library.md#collections), manually sorted lists, the demo and settings, those
buttons page instead. Small arrows above and below a list mark the directions
with more rows. The launcher keeps navigation
on the right. Highlight a game and choose **Actions** on the left to see details,
add or remove a favorite, [sort or search](library.md#all-games-and-browsing),
start fresh when playback is enabled or change settings. Each hint is a separate tap target, even when it shares a pill. Start
and X also work as shortcuts. Percentages appear only in the size picker.

Click or tap a row or footer hint to activate it. Use `-`, `+` or `0` to
change or reset zoom. With a library, the launcher remembers this setting
locally in `.retroflux/zoom-*.txt` per library. F1–F8 request physical window sizes from 320×240 to
3840×2160, including square and widescreen layouts. The window manager may
constrain the size. During playback the same window shows the game.
**F1** on desktop, **Back** on Android, **Menu** on Linux handhelds, **L3 + R3**, or a tap on the
game opens the [game menu](cli.md#windowed-shortcuts).

For a dedicated device, use `retroflux ui --fullscreen /path/to/Retroflux`
as the startup command in a graphical session. Use a writable local root. This doesn't install a login service or change power settings.
On Linux, the library shows a battery gauge when a system battery exposes
capacity through sysfs. A plus beside the gauge means charging.

While **Save State** or **Load State** is highlighted, use Left and Right
to choose a slot. The strip below the thumbnail shows the selected number.
An empty slot and a save without a preview have different labels.
With a pointer, tap a state row to select it, use the arrows under the
preview to change slots, then tap the selected row or **Okay**. Swipe
vertically on a long settings list to page through it.

## In-game options

Open **Options** from the pause menu. A or Enter opens a section or a list
of choices. Left and Right change a value directly; X restores one default
or clears a binding. Page with the shoulders or Page Up / Page Down.
B or Backspace returns one level; F1 or both stick clicks return directly
to play. The library and menu keep using the original controller layout.

- **Frontend** — aspect or integer scaling, scanlines, sound and a speed
  limit for user fast-forward. A custom shader chain replaces the effect
  setting. Sound requires an open output device.
- **Emulator** — visible options from this core. Open a category if the core
  supplies one. Open a value picker to see more of a long explanation.
  Save before relaunching for settings marked as requiring a restart.
- **[Disc](library.md#launch-games)** — switch images when a core reports
  multiple discs or offers an image for an empty tray. Confirm with A or Enter.
- **Controls** — choose a player's gamepad mapping. Pick a physical button
  for a virtual control; choosing one already in use swaps assignments.
  This doesn't connect additional players or change keyboard bindings.
- **Shortcuts** — optionally enable Start + Select for the menu. Assign
  Select combinations on player one for states, slots, fast-forward or mute.
- **Save Changes** — **Save for Game** remembers differences for this path;
  **Save for System** uses this configuration for the emulator and removes
  this game's overrides. **Restore Defaults** requires confirmation and
  only affects this session until you save again.

Changes take effect for this session without saving. Saving progress or
quitting does **not** automatically save menu settings. Input recording
and replay omit Options and don't load menu preferences.

## Compose an interface

The [UI crate](../crates/retroflux-ui/src/lib.rs) doesn't own a window, poll
controllers or depend on an emulator. Keep the model and a `ListState` per
list in the application. Build elements with ordinary Rust functions:

```rust
use retroflux_ui::{Color, Element, ListState, list, row, spacer, text};

enum Action { Open(usize), Back }

fn browser<'a>(cursor: &'a mut ListState, names: &'a [String]) -> Element<'a, Action> {
    list(cursor, names.len(), 48.0, |index, selected| {
        let label = text(names[index].as_str(), 28.0).padding_x(16.0);
        let label = if selected {
            label.background(Color::WHITE).color(Color::BLACK).pill()
        } else {
            label
        };
        row([label, spacer()]).on_click(Action::Open(index))
    })
}
```

- `image(width, height, pixels)` takes an `Arc<[u8]>` of tightly packed,
  straight RGBA8, up to 512 pixels per side. Set the element's width and
  height to the desired display size. Scaling uses nearest-neighbor sampling.
- `on_click` works on a label, a group or a whole row. Pass a message, not a
  callback. For pointer input, retain `frame.press(x, y)` until release, then
  call `press.release(&frame, x, y)`. Drop the press on cancellation. Coordinates
  are physical pixels. Nested targets win over their parents.
- `frame.confirm()` returns the focused target's message. Lists automatically
  focus the selected row root. Use `.focused(false)` on other lists, or
  `.focused(true)` on a standalone button. If several targets are focused,
  the last painted one wins.
- `cursor.navigate(Navigation::Down)` and its page and jump counterparts use
  the last layout's item count and visible range. Rebuild on changes before
  handling confirm. Layout clamps the cursor when the collection shrinks and
  calls the row builder only for the current page. See the [three list
  examples](../crates/retroflux-frontend/src/menu.rs). Use
  `.scroll_indicators(height, above, below)` to reserve two bands on an
  overflowing list. Layout shows each indicator only when rows are hidden
  on its side and omits both if a full row would no longer fit.

## Extending the toolkit

Start a new component as an ordinary function in the application. Share it
across screens there, even if it never belongs in `retroflux-ui`.

For example, the launcher uses the same `list` for systems, games and UI
sizes. The toolkit handles which rows fit, how to page through them and how
to activate the selection. The application supplies the rows, chooses how to
highlight them and decides what each action means. A save picker could use
that same list with a different row builder.

When a real screen needs something the existing elements can't express,
[add the smallest reusable capability](design.md#compose-before-extending).
Prefer a chainable modifier for behavior that applies to many elements.
A useful test: could a controller-driven app unrelated to emulation use the
API without learning anything about games, cores or Retroflux's menus?

## Layout and drawing

`Viewport::new(width_px, height_px, design_height, zoom)` derives a logical
viewport from the physical **window**, independent of the game's aspect ratio.
The launcher uses a design height of 480. At 640×480, 100% zoom gives 640×480
logical units; 125% gives 512×384. At 1280×960 and 100%, the same 640×480
layout draws with twice the pixel density. Don't apply the OS scale a second
time. `None` means the surface or scale isn't usable.

Keep one `Ui` for font discovery and shaping. `Ui::layout` fills the viewport
with the root, computes flex layout in logical units and snaps shared edges
at the end. Labels are single lines with end ellipses. The launcher bundles
[Inter Tight](https://github.com/google/fonts/tree/0b58fb370093f9a9f4ff785d94405710b79de67c/ofl/intertight)
under the [SIL Open Font License](../crates/retroflux-ui/fonts/OFL.txt).
Fallback coverage depends on installed system fonts.

The default `gpu` feature adds a [wgpu renderer](../crates/retroflux-ui/src/render/gpu.rs).
Prepare the frame with the same `Ui` that laid it out, then draw into a
matching single-sample render pass. The renderer sets the viewport and
scissor; draw it last. The host controls clearing, submission and presentation.
Reuse a prepared UI across draws; submit the previous draw before preparing
another. For one pass, `Renderer::render_to_view` handles preparation and
submission. See the [shared drawing code](../crates/retroflux-frontend/src/ui/graphics.rs)
and the [independent frontend examples](frontends.md).
Disable default features for layout and input tests without wgpu. Enable
`gles` for the [GLES 2 renderer](../crates/retroflux-ui/src/render/gles.rs).
Keep the SDL context current until the renderer is dropped. GLES reuses
artwork in the same atlas slot across draws when the frame shares the same
immutable pixel allocation. Glyphs occupy a separate strip. A second
1024×1024 RGBA texture (4 MiB) is allocated on demand and retained until
renderer drop. Larger frames stream through the original four-page path.

To measure GLES draw throughput on a machine with a GLES display, run:

```sh
MESA_GLES_VERSION_OVERRIDE=2.0 cargo test --locked --release -p retroflux-handheld --features parity benchmark_gles_carousel -- --ignored --nocapture
```

This moves three or six shared 512×384 images over 240 draws, including
GPU completion but excluding layout, swapping and vsync. Compare the same
driver and hardware; desktop results don't establish handheld frame rates.

Run `mise exec -- cargo test --locked -p retroflux-ui` for device-free tests.
With a GPU adapter, also run `mise exec -- cargo test --locked -p retroflux-ui --test renderer -- --ignored`
for a 4K overlay readback.
