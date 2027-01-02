# Controller-first UI

The desktop, [Android](android.md) and [Linux handheld](handheld.md) launchers run the same
[Rust frontend](../crates/retroflux-frontend/src/application.rs).
Run `mise run ui` to try it on desktop.
Without arguments, Linux and Windows show a demo with 10,000 generated entries
per system. It keeps favorites in memory and never opens a ROM or loads a core.
macOS opens [the folder you chose in the app](library.md#set-up-your-retroflux-folder)
or asks for one. Pass the parent of `ROMs/`, e.g.
`mise run ui -- "$HOME/Retroflux"`, to [launch games](library.md#launch-games).
Use a trusted root: it can contain executable cores. Add `--browse-only`
to disable playback. Browsing can still
[download missing game information and artwork](library.md#automatic-game-information).

**Clean** is the stock library, pause menu and settings UI. Move around the
[systems grid](library.md#all-games-and-browsing) with the D-pad or arrow
keys. Use **Q / E** or **L / R** to change pages. Choose a tile to see
its games. Press **Back** to return to the same tile. Press **S**
(controller **Start**) to open **App Settings**. Choose an **Accent Color**
or **Game Transition**; these two choices last for this session. Mint and
Reveal are the defaults. Reveal opens the game over the library; Iris,
Shutter and Fade pass through black. Instant skips the animation. These
choices don't affect pause/resume or transitions inside a library theme.

Clean moves focus, the highlight and the visible rows together immediately.
[Game previews](library.md#artwork) update without moving the list.
Theme motion and game transitions use the current display rate
reported by the desktop, Android or SDL2 host. Unknown rates and SDL 1.2
(Miyoo Mini) use 60 Hz. This sets a redraw target, not a guaranteed frame
rate or a request to change display modes. A settled menu requests no
animation frames. Controller repeat, video timestamps and emulation keep
their own clocks.

When themes are installed, choose **Theme** in App Settings to switch
between the stock browser and [installed themes](emulationstation-themes.md#using-a-theme).
Confirm to return to the same library location. Use `mise run ui -- --theme DIR`
to try a theme with the demo. On a grid or
carousel, left and right move between entries rather than paging.

| Action | Keyboard | Controller |
| --- | --- | --- |
| Move | Up / Down | D-pad up / down |
| Page through a list | Left / Right or Page Up / Page Down | D-pad left / right or L2 / R2 |
| Change systems page or jump by initial in a game list | Q / E | L / R |
| Switch settings tab | Q / E | L / R |
| Adjust setting | Left / Right | D-pad left / right |
| First / last | Home / End | — |
| Open, play or apply | Enter or Space | A (east) |
| [Game actions](library.md#favorites) | Y | Y |
| Launch fresh, reset setting or delete search character | X | X |
| Back | Escape or Backspace | B (south) |
| App Settings | S | Start |
| Toggle fullscreen | F | — |

Tap past either end to wrap. Hold to scroll faster and stop at the boundary.
Back closes the top panel, clears an active filter or returns to the parent list.
L goes to the start of the current initial group, then the previous group.
R goes to the start of the next. In collections, history, the demo and manually
sorted lists, the shoulders page instead. A scroll thumb marks the visible range.

Highlight a game and choose **Actions** to see details,
add or remove a favorite, [sort or search](library.md#all-games-and-browsing),
[choose an emulator](library.md#launch-games), start fresh when playback is
enabled or change settings. Each hint is a separate tap target. Start and X also work as shortcuts.

Click or tap a row or footer hint to activate it. Use `-`, `+` or `0` to
change or reset zoom. With a library, the launcher remembers this setting
locally in `.retroflux/zoom-*.txt` per library.

To set what **100%** means for one launch, set `RETROFLUX_UI_BASE` to a
percentage from 75 to 125, without a percent sign. For example:

```sh
RETROFLUX_UI_BASE=110 mise run ui
```

This replaces automatic sizing, not the player's **UI Size**. A saved 105%
on a 110% base gives 115.5%. Resetting UI Size returns to the 110% base.
This works in desktop and handheld launchers; [Android](android.md#try-it)
accepts the same value as a launch extra. Omit it to use automatic sizing.
Invalid values are ignored. Neither setting scales game video.

The window opens at
1280×720 points, or smaller to fit the screen. F1–F8 request physical window sizes from 320×240 to
3840×2160, including square and widescreen layouts. The window manager may
constrain the size. During playback the same window shows the game.
**F1** on desktop, **Back** on Android, **Menu** on Linux handhelds, **L3 + R3**, or a tap on the
game opens the [game menu](cli.md#windowed-shortcuts).

For a dedicated device, use `retroflux ui --fullscreen /path/to/Retroflux`
as the startup command in a graphical session. Use a writable local root. This doesn't install a login service or change power settings.
On Linux, Clean shows the same battery gauge in the library, pause menu and
settings when the host reports a system battery through sysfs. A plus means
charging. Hosts without a reading show only the clock.

Confirm **Reset** to restart and resume play. **Quit Game** returns to
the library without a confirmation prompt.

While **Save State** or **Load State** is highlighted, use Left and Right
to choose a slot. The preview shows the selected number.
An empty slot and a save without a preview have different labels.
With a pointer, tap a state row to select it, then use the arrows or tap a
dot on the preview card to change slots. Tap the selected row or **Select**
to save or load. A successful load resumes play. If you overwrite a slot,
[Undo Save State](library.md#launch-games) restores its previous contents.
Swipe vertically on a long settings list to page through it.

## In-game options

Open **Game Settings** from the pause menu. A or Enter toggles a switch,
opens a section or opens a value picker. Left and Right change a value
directly. You can also tap a value's arrows. X restores one default or clears
a binding. Use the shoulders,
Q/E or Page Up / Page Down for tabs, or to page inside a picker.
B or Backspace returns one level; F1 or both stick clicks return directly
to play. The library and menu keep using the original controller layout.

- **Frontend** — [Screen Scaling and Aspect Ratio](frontend-scaling.md), sound
  and a speed limit for user fast-forward. Fit and Cropped let you choose
  between the core's intended shape and the base grid when they differ.
  Native is 1:1, Integer uses equal whole multiples on both axes, and
  Fullscreen stretches the game to fill the screen. Sound requires an open
  output device.
- **Emulator** — visible options from this core. Open a category if the core
  supplies one. The footer explains the highlighted option.
  Save before relaunching for settings marked as requiring a restart.
- **[Disc](library.md#launch-games)** — switch images when a core reports
  multiple discs or offers an image for an empty tray. Confirm with A or Enter.
- **Controls** — choose a player's gamepad mapping. Pick a physical button
  for a virtual control; choosing one already in use swaps assignments.
  [Stick to D-pad](frontend-stick.md) adds directions from a chosen stick.
  It's off by default. Forced modes reserve that stick even in analog games.
  This doesn't connect additional players or change keyboard bindings.
- **Shortcuts** — optionally enable Start + Select for the menu. Assign
  Select combinations on player one for states, slots, fast-forward or mute.
- **Save** — **Save for Game** remembers differences for this path;
  **Save for System** uses this configuration for the emulator and removes
  this game's overrides. **Restore Defaults** requires confirmation and
  only affects this session until you save again.

Changes take effect for this session without saving. Saving progress or
quitting does **not** automatically save menu settings.

## Compose a Clean screen

[Clean](../crates/retroflux-ui/src/clean.rs) is the shared presentation layer.
It accepts application messages, not emulator settings or game objects. Keep
the UI and list state between frames. Reserve the header, optional tabs and
footer first. On a game page, call `Screen::game_preview` before `Screen::list`
even when the selected entry has no artwork. Add a picker or confirmation last to replace
the lower layer's input targets. A toast does not steal input. Use `Style::Overlay` for a transparent
gameplay HUD. The frontend reuses the toast display list until its message
or viewport changes and composites it over the current publication.

```rust
use retroflux_ui::{ListState, Viewport, clean::{self, Header, Hint, Icon, Row, Screen, Style}};

let mut ui = clean::ui();
let mut cursor = ListState::default();
let viewport = Viewport::new(640, 480, 480., 1.).unwrap();
let mut screen = Screen::new(&mut ui, viewport, Style::Library);
screen.header(Header { title: "Library", ..Header::default() });
screen.footer("", [Hint::new("B", "Back", None)]);
let systems = ["Handheld", "Console"];
screen.list(&mut cursor, systems.len(), |i| {
    Row::new(systems[i], Some(i)).icon(Icon::Controller)
});
let frame = screen.finish();
assert_eq!(frame.confirm(), Some(&Some(0)));
```

See [Pause](../crates/retroflux-frontend/src/pause/view.rs) for a real
example with a thumbnail, tabs, switches and modal pickers. Use the
[Studio reference](../tools/menu-studio/port.md) for visual comparisons.
Measure stock layout, RGB565 drawing and transition overhead without a
display, ROMs or a playback worker:

```sh
cargo run --locked --release -p retroflux-frontend --no-default-features --example theme_bench -- --clean 640 480
```

Set `THEME_PREVIEW_DIR` to an existing output directory to save the library
in PPM format. This measures UI cost, not the cost of running a game.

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

For example, Clean uses `Screen::list` for games, pause actions and settings. The toolkit handles which rows fit, how to page through them and how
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
The launcher uses a design height of 480. Without a display density hint,
a 640×480 window at 100% zoom gives 640×480 logical units; 125% gives
512×384. At 1280×960 and 100%, the same 640×480 layout draws with twice
the pixel density. Don't apply the OS scale a second time. `None` means
the surface or scale isn't usable.

On Android, 100% means the automatic menu size. Android supplies logical
density, not a physical screen measurement. The frontend adjusts the baseline
by `sqrt(640 / short_edge_dp)`, limited to 90–116%, then multiplies by the
player's saved UI Size. This keeps controls readable on small displays
without a device list. It doesn't scale the game or change the saved value.

Keep one `Ui` for font discovery and shaping. `Ui::layout` fills the viewport
with the root, computes flex layout in logical units and snaps shared edges
at the end. Labels are single lines with end ellipses. The launcher bundles
[Geist Variable](https://github.com/google/fonts/tree/0b58fb370093f9a9f4ff785d94405710b79de67c/ofl/geist)
under the [SIL Open Font License](../crates/retroflux-ui/fonts/Geist-OFL.txt).
[Lucide outlines](../crates/retroflux-ui/src/clean/icons/LUCIDE-LICENSE.txt)
and the Studio cartridge are bundled as SVGs. Clean rasterizes them at the
display size and caches each size and tint. This keeps thin strokes balanced
without changing nearest-neighbor sampling for game art.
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
