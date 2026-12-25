# ES-DE theme engine, as Art Book Next uses it

What does the current EmulationStation Desktop Edition (ES-DE) theme
engine do, and what does a real theme get from it? These are source
observations from two pinned checkouts: the ES-DE engine at the head of
its 3.5 generation and Art Book Next, a theme written for it. The older
EmulationStation lineage (RetroPie's and Batocera's forks) has a
different engine that ES-DE cannot load and is out of scope here.
Retroflux can load these themes directly. See [using a theme](#using-a-theme)
and [comparing the compilers](#comparing-the-compilers) for the implementation,
its limits and the headless compatibility check. The engine notes below
describe upstream behavior, not a claim of rendering parity.

**Short version.** A theme is a directory of XML files plus assets with a
mandatory `capabilities.xml` manifest. The "language" is a small
declarative dialect — `<view>` → named elements → typed properties —
with load-time `${variable}` substitution, user-selectable variants,
color schemes, font sizes, languages and aspect ratios, and data binding
by enumerated value. There are no expressions and no scripting. Only the
system view, gamelist view and their chrome are themable; menus are not.
The engine is MIT-licensed and defined only by its parser and in-repo
guide.

## Version and license

- **Engine:** [ES-DE at `0b2897d`][esde-tree] (2026-12-18, `master`,
  CHANGELOG head "3.5.1 in development"; latest release tag `v3.5.0`).
  [MIT][esde-license], © 2024–2027 Northwestern Software AB, © 2020–2024
  Leon Styhre, © 2014 Alec Lofquist. The theme engine is
  [`es-core/src/ThemeData.cpp`][esde-map] (2,445 lines, mostly the
  property table) and its [author guide][esde-docs].
- **Example theme:** [Art Book Next, ES-DE edition][abn-tree] at
  [`d772d07`][abn-tree] (2026-02-06), CC-BY-NC-SA. Its README declares
  no minimum version, but it binds `<metadata>playtime</metadata>`,
  which arrived with play-time tracking in ES-DE 3.4.0, and uses the
  `systemstatus` element from 3.2.0, so it needs 3.4 or later. The author
  ships [separate ports][abn-readme] for Batocera and RetroPie because
  those engines differ.

## Using a theme

Point the [launcher](ui.md) at an unpacked, trusted **ES-DE edition** directory
containing `capabilities.xml`. No conversion, ROMs, core or installation
required. Retroflux ships no third-party themes. For example:

```sh
mise run ui -- --theme "$ARTBOOK"
mise run ui -- --theme "$ARTBOOK" --variant gamelist-grid-cover --aspect-ratio 4:3
mise run ui -- --theme "$ARTBOOK" --font-size large --transitions slide "$ROOT"
```

Use names, not translated labels, from the manifest. Also available:
`--color-scheme` and `--language`. Without a selection, the first declared
options, automatic aspect and English locale apply.

### Switch themes in Appearance

Install one unpacked theme per directory, with `capabilities.xml` directly
inside it. On desktop the layout is relative to your library root:

```text
Theme/capabilities.xml             # optional default
Themes/modern-es-de/capabilities.xml
Themes/another-theme/capabilities.xml
```

On Android put these directories beside the ROM library directory. On Linux
handhelds use Retroflux's data directory. Use trusted local directories, not
symlinks. Restart after installing or removing files. At startup the menu
scans the immediate entries in `Themes/`, checks manifests in the first 256
visible direct directories by filename and lists up to 64 valid
manifests including `Theme/`, using the theme name or folder name.
If `Themes/` contains more than 4096 entries (including hidden files), the
menu skips that collection rather than showing an arbitrary subset. The
separate `Theme/` directory remains available.

Press **Start** (keyboard **S**) → **Theme**. Select an installation or
**Stock**, then confirm to switch immediately and return to the library.
Back cancels. The selection is saved separately from each theme's settings,
in `.retroflux/appearance-*.txt` per library. If the chosen installation is
missing, the launcher tries `Theme/`, then Stock. A desktop `--theme DIR`
overrides the startup choice without saving it; to keep it, install it
under `Themes/` and select it in the menu.

### Customize a theme

The installed
manifest supplies selectable variants, color schemes, font sizes, aspect
ratios, transitions and languages. You can also turn off **Video Previews**,
**Animations** (GIF, Lottie and carousel motion) and **Navigation Sounds**
(on builds with device audio). Choose a value, then Back to see the updated view. With a library, Retroflux saves choices locally in
`.retroflux/theme-*.txt` per theme directory. Explicit launch options take
precedence. Demo mode and unavailable storage use session-only changes.

The [compiler](../crates/retroflux-theme/src/lib.rs) reads the manifest on
load and when applying settings.
A worker resolves the active system, conditionals, includes and typed
properties. A second worker decodes static PNG, JPEG, WebP and SVG images to bounded
sizes. The [browser](../crates/retroflux-frontend/src/menu/theme.rs) binds
visible entries and draws the result with the shared UI canvas. Grids and
carousels use left/right for individual entries. Settings, errors and empty
pages keep the stock UI. An invalid manifest is an error with explicit
`--theme`; optional installs fail back to stock.

- The [catalog](library.md#library-layout) distinguishes a system ID from
  its theme key, reads game and folder metadata and resolves artwork by
  physical stem, e.g. `ES-DE/downloaded_media/gb/covers/Game.png`.
  Ratings, badges and dates use gamelist fields. A custom collection can
  supply its own lowercase theme directory before the `custom-collections`
  fallback. Overflowing labels and descriptions support timed scrolling.
- Only the selected view requests counts and media checks. A worker walks
  eligible entries for game and favorite totals and checks actual artwork
  paths for media overrides. An unrelated cover cannot select a layout.
  Large systems can take time to survey. Totals describe the whole system
  or collection, not the current search. See the [XML profiles](xml-contracts.md)
  for offline authoring checks.
- This is **not pixel or playback parity**. See [motion and sound](#motion-and-sound)
  for media limits. System game selectors and some alignment, transition and
  icon options are not reproduced.
  Scrolling text has bounded layout work and may wrap differently from ES-DE.
  Text shaping and rasterization use Retroflux fonts and renderers. Image
  rasters are limited to a 512-pixel long edge (1024 on 64-bit GPU builds);
  the decoded cache is 4 MiB on 32-bit hosts and 16 MiB on 64-bit hosts.
- Use immutable local themes. Unlike ES-DE, Retroflux confines paths to the
  theme directory, limits expansion, rejects include cycles and does not
  provide ES-DE's built-in `:/` resources. These checks are not a sandbox.

### Motion and sound

- **Previews:** put a local MP4 next to the other downloaded media, e.g.
  `ES-DE/downloaded_media/gb/videos/Game.mp4`. Select a game in a layout with
  a `<video>` element and wait for its delay. In Art Book Next's media lists
  this is three seconds; its basic list and grids don't request video. Themes
  can also supply a fixed `path` or `default`. Retroflux supports fades, loops
  and returning to the still (`onIterationsDone=image`). Unsupported or missing
  clips leave the still in place. **Video is silent**; the embedded audio track,
  pillarboxes and scanline options aren't implemented.
- The decoder accepts a subset of **progressive 8-bit H.264, 4:2:0** in
  self-contained, non-fragmented MP4s. Use short, square-pixel clips; 640×360
  at 24 or 30 fps is a good starting point. Limits include 64 MiB, 7,200 frames,
  1 MiB each for the index and any sample, four frames of reordering, and a
  coded pixel budget of 1280×720 (864×480 on 32-bit). Not every encoder setting
  is supported. No system codecs, FFmpeg installation or network access needed.
- **Animations:** `<animation>` accepts GIF or vector Lottie JSON. Speed,
  direction (including reverse and alternating), iteration count, sizing and
  tint are supported. GIFs use frame delays and disposal; scaled frames share
  a per-animation 8 MiB budget (4 MiB on 32-bit). Lottie supports keyframes,
  paths, fills, strokes, masks and precompositions, not scripts, external images,
  text or all effects. Complex files may be skipped. Both formats are limited
  to 8 MiB input and ten minutes per cycle.
- **Carousels:** horizontal and vertical lists and wheels use a shared eased
  camera that can reverse mid-move. The camera follows ES-DE's 400 ms
  quadratic ease-out, preserving the chosen direction even with only two
  entries. Retroflux rounds the card spacing and camera travel once in
  physical pixels so narrow gaps don't pulse as the strip moves. Large
  raster images are filtered on the image worker before bilinear resizing
  unless the theme requests nearest-neighbor sampling.
  `itemTransitions=instant` skips the tween.
  Artwork supports rotation, off-center pivots, diagonal offsets, scale,
  opacity, stacking and horizontal reflections. Wheel geometry, rotated hit
  boxes and crop/rotation combinations are approximate; text fallback stays
  upright. Large jumps snap rather than animating through every entry.
- **Sounds:** desktop, Android and device-audio handheld builds play the
  `all` view's `systembrowse`, `scroll`, `select`, `back` and `favorite` WAVs.
  One voice restarts on navigation; absent assets or unavailable output are
  silent. Use mono or stereo PCM or float32 WAVs (2 MiB, four seconds and
  192,000 frames maximum). The menu releases the device before starting a
  game rather than mixing a launch cue with it.

The [player](../crates/retroflux-frontend/src/menu/theme/media.rs) runs at most
one video and two animations, each with a lazy worker and one picture of
lookahead, up to 512 pixels per axis. Deadlines coalesce overlapping updates;
pauses and completed animations don't need continuous redraws. Leaving the
view cancels outstanding presentations. The renderer reuses unchanged artwork
and can upload new frames into retired same-size GPU textures.

Implementation references: ES-DE `0b2897d` `CarouselComponent`, `VideoComponent`,
`VideoFFmpegComponent`, `GIFAnimComponent`, `LottieAnimComponent` and `Sound.cpp`;
[RetroArch `69a4f0e`](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576)
`menu/drivers/xmb.c` and `audio/audio_driver.c`. These are frontend choices,
not part of the libretro contract.

### Rendering checks and timing

To check software rendering with trusted ES-DE and Art Book Next checkouts
at the revisions above, run:

```sh
ESDE="$ESDE" THEME="$ARTBOOK" cargo test --locked --release -p retroflux-frontend --lib upstream_themes -- --ignored
```

This exercises Linear, Modern, Slate and two Art Book Next layouts at seven
sizes, including 320×240, portrait and 1080p. It checks synthetic games,
missing and corrupt artwork, nonblank output and focus. It does not compare
screenshots with the C++ renderer.

For headless timing on the **current host**, run:

```sh
cargo run --release -p retroflux-frontend --no-default-features --example theme_bench -- "$ARTBOOK" gamelist-list-basic 640 480
```

This separates cold compilation, cached compilation, settling async work,
warm selection/layout and RGB565 drawing. It also counts redraws for a single
move in a one-second window and reports median and p95 main-thread time,
excluding background decoding, display and idle waits. Set `THEME_PREVIEW_DIR` to an
existing directory to inspect the two PPM frames. Desktop results do not
measure handheld frame rates.

## Comparing the compilers

On Linux, use trusted local Git clones containing [ES-DE][esde-tree] and
[pugixml 1.15](https://github.com/zeux/pugixml/tree/ee86beb30e4973f5feffe3ce63bfa4fbadf72f38).
Install a C++17 compiler (GCC), pkg-config and development packages for
SDL2, HarfBuzz, FreeType and ICU. No ES-DE build, display, ROMs or core needed.

```sh
export ESDE=/path/to/emulationstation-de PUGIXML=/path/to/pugixml
mise run theme:oracle
THEME="$ARTBOOK" THEME_SYSTEMS="gb gba gc psx" mise run theme:oracle
```

The [task](../tools/theme-oracle/check.sh) exports exact Git objects into a
temporary directory. It builds upstream `ThemeData.cpp`, filesystem, string,
resource and logging code unchanged. A [host adapter](../tools/theme-oracle/main.cpp)
supplies settings, screen aspect and system variables without starting either
app. Each case uses a fresh process to isolate ES-DE's static state; the Rust
compiler reuses its caches. The reference runs native code and **does not**
enforce Retroflux's path or recursion limits. Never pass an untrusted theme.

The [differential test](../crates/retroflux-theme/src/oracle.rs) runs a
fixture generated from the C++ property map, the three bundled upstream
themes and optionally `THEME`. It crosses variants with aspect selections
and palettes with font sizes, then probes automatic aspect, languages,
transition profiles, empty-media overrides and system IDs. It compares
manifest choices and labels, selections, six transition routes, view and
element keys, and all emitted properties including **type and value**.
Floats compare by IEEE-754 bits; paths are lexically normalized relative
to the theme. The first differing case reports keys and both values.
Diagnostics, malformed-input recovery, media decoding, layout and rendered
pixels are not part of this oracle.

## What a theme is

A theme is one directory under `ES-DE/themes/<name>/`. ES-DE loads
`<theme>/<system>/theme.xml` for a system if it exists, otherwise the
root [`<theme>/theme.xml`][esde-systemfile]. A directory without a valid
`capabilities.xml` is [skipped][esde-valid].

Art Book Next has no per-system directories for its 215 systems. Its
root [`theme.xml`][abn-theme] is the hub, and per-system data arrives
through variables (below). The layout:

```
art-book-next-es-de/
  capabilities.xml              manifest: what the theme offers
  theme.xml                     the hub: includes, base views, variants, aspect wrappers
  colors.xml                    one <colorScheme> block per palette group → variables
  aspect-ratio-{16-9,4-3,…}.xml 12 files: layout per aspect ratio
  _inc/
    fonts/  images/  sounds/    3 TTF, 241 SVG, 7 WAV
    systems/artwork*/           5 artwork styles, 213 PNG each
    systems/logos/              212 SVG
    systems/_metadata-global/   215 files: per-system variables + translations
    systems/_coversize/         17 files: grid tile size per cover shape
  custom-collections/ completed/ now-playing/ vertical-arcade/
                                theme.xml that includes the root (small overrides)
```

## `capabilities.xml`: the manifest

Everything the user can pick in _UI Settings_ is declared up front in
[capabilities.xml][abn-capabilities] and parsed by
[`parseThemeCapabilities`][esde-capabilities]: variants, color schemes,
font sizes, languages, aspect ratios, transition profiles, each with
display labels. The menu lists them in file order. Aspect ratios are
checked against a closed engine list; an unsupported value is warned and
ignored. Using a block in the theme whose name isn't declared here fails
the theme.

Art Book Next declares:

| Declared | Count | Notes |
| --- | --- | --- |
| Aspect ratios | 12 | `16:9` … `32:9` plus `5:3_vertical` |
| Font sizes | 4 | `small`, `medium`, `large`, `x-large` |
| Color schemes | 31 | 6 palettes × 5 artwork styles, plus `custom` |
| Variants | 20 | list / grid × with-metadata / media-only / basic × `-nh` ("help off") |
| Transitions | 2 | `instant`, `slide`; the three `builtin-*` profiles suppressed |
| Labels | English only | `<label>Dark [Screenshots]</label>`, no per-locale labels |

Each media variant carries a **trigger**: `<override><trigger>noMedia</trigger><mediaType>cover</mediaType><useVariant>gamelist-list-basic</useVariant></override>`.
When a system has no scraped media of that type, ES-DE swaps in the plain
list variant automatically. Triggers apply only to the gamelist view and
cost a media scan, which the [guide][esde-docs] warns about.

## Grammar: views, elements, properties

Three [views][esde-views]: `system`, `gamelist`, and `all` (navigation
sounds only). Inside a view, an element is `<type name="…">` with
properties as child tags. Names are arbitrary; the same `(view, type,
name)` defined in several files merges property by property, and a
comma-separated `name` styles several elements at once. One *primary*
element per view — `textlist`, `carousel` or `grid` — owns navigation;
every other element type may appear any number of times. With the exception of the default system carousel and gamelist text list,
a component only exists if the theme defines it: `GamelistView` [iterates the theme's
elements][esde-gamelistview] and creates one component per `type`, so
Art Book Next, which never defines `gamelistinfo`, shows no game-count
line.

Properties are typed by a static table of [16 element types and 472
properties][esde-map]: `carousel`, `grid`, `textlist` (primary);
`image`, `video`, `animation`, `badges`, `text`, `datetime`,
`gamelistinfo`, `rating` (secondary); `gameselector`, `helpsystem`,
`systemstatus`, `clock`, `sound` (special). Value types are
`NORMALIZED_PAIR` (`0.25 0.5`, fractions of screen width and height),
`NORMALIZED_RECT`, `PATH`, `STRING`, `COLOR` (6 or 8 hex digits, alpha
defaults to `FF`), `UNSIGNED_INTEGER`, `FLOAT` and `BOOLEAN`. A few
properties take an [attribute][esde-attributes] that becomes part of the
key, for example `<customIcon icon="icon_battery_full">` and
`<customBadgeIcon badge="favorite">`.

## Cascade and parse order

Configuration is parsed in a [fixed order][esde-docs-order]:
transitions, variables, color schemes, font sizes, languages, includes,
general configuration, variants, aspect ratios. An `<include>` is
processed completely before the next line. Later definitions of the
same element override earlier ones property by property.

Include rules matter for theme structure ([guide][esde-docs]): an
explicit path that doesn't exist is an error and leaves the system
unthemed, but an include built from a variable that resolves to a
missing file only logs a debug entry, which is how themes provide
fallbacks for systems they don't know. Include loops are not detected;
the application hangs.

Art Book Next relies on variable-built includes for its per-system data:
`<include>./_inc/systems/_metadata-global/${system.theme}.xml</include>`
at the root, and `<include>./_inc/systems/_coversize/${systemCoverSize}.xml</include>`
inside the grid variants.

## Variables

`${name}` is string substitution resolved once at load, usable in every
string value, including include paths and parts of values
(`${themeColor}c0`). Art Book Next defines 91 tokens and references 39,
layered like design tokens:

- [`colors.xml`][abn-colors]: one `<colorScheme>` block per palette
  group setting about 20 tokens — `artworkSource`, `logoSource`,
  background, text, list, metadata, help and status colors. This is the
  whole difference between "dark" and "light".
- Each `aspect-ratio-*.xml`: `<fontSize>` blocks (inside variant blocks)
  redefine size and spacing tokens and even which help prompts appear
  (`helpSystemViewEntries`).
- Each [`_metadata-global/<system>.xml`][abn-snes]: 14 tokens per system
  — name, description, manufacturer, release year and date, hardware
  type, cover size and type, cart size, and a five-color palette — plus
  21 `<language name="xx_XX"><variables>` blocks translating description
  and hardware type. The theme ships its own system data instead of
  using ES-DE's `systemdata` binding because the built-in exposes only
  name, fullname and counts.
- Root `<variables>`: the three fonts and a spacer image.

## Conditional blocks

Variants, aspect ratios, color schemes, font sizes and languages are
wrapper blocks at `<theme>` level, never inside a `<view>`. Only blocks
matching the user's selection are parsed ([`parseVariants`][esde-variants],
[`parseAspectRatios`][esde-aspect]). The reserved name `all` matches every
variant.

Art Book Next shows how far that goes:

- A block's `name` is a list. One `<variant name="gamelist-list-basic,
  gamelist-list-basic-nh, gamelist-list-metadata-…">` styles 14 variants
  at once; narrower blocks add deltas. That is a mixin by selector list.
- Blocks nest: each aspect file is `aspectRatio → variant → fontSize →
  variables`, a four-deep conditional stack producing tokens for every
  combination.
- Elements are declared once with `<visible>false</visible>` (16 in
  `theme.xml`) and switched on per aspect ratio once positioned (6
  `<visible>true</visible>` in `aspect-ratio-16-9.xml`).
- The `-nh` variants are the same layouts with the help system set to
  `<scope>none</scope>`.

## Data binding

Binding is by enumerated value, with no expressions. A `<text>` or
`<datetime>` names one field in `<metadata>` (`name`, `description`,
`rating`, `developer`, `publisher`, `genre`, `players`, `playtime`,
`releasedate`, `lastplayed`, `systemFullname`, …); an `<image>` or
`<video>` names media in `<imageType>` drawn from the
[supported media types][esde-media] (`marquee`, `cover`, `backcover`,
`3dbox`, `physicalmedia`, `screenshot`, `titlescreen`, `miximage`,
`fanart`, `none`), optionally as a fallback list such as `cover,screenshot`.
`defaultImage` and `defaultValue` supply fallbacks. On the system view a
`gameselector` element is needed before game metadata can be shown.

Art Book Next binds nine metadata fields plus `systemFullname`, with
`defaultValue` "Unknown", "Not Set" and "Never"; uses `cover`,
`screenshot`, `marquee` and `miximage`; and makes `video name="game-art"`
its media surface (`delay 3`, `iterationCount 1`, `onIterationsDone image`,
`interpolation nearest`): the static image shows, the video plays once,
the image returns.

## Element types Art Book Next uses

| Type | Instances | Use |
| --- | --- | --- |
| `image` | 170 | backgrounds, panels, metadata icons (`metadataElement`), marquee, cover, system logo |
| `grid` | 157 | gamelist grid; tile size per aspect ratio and per system cover shape |
| `helpsystem` | 145 | two instances: `scope view` and `scope menu`, styled as pills |
| `textlist` | 86 | the list gamelist |
| `text` | 84 | metadata fields, description (auto-scrolling `container`), game name |
| `video` | 71 | media surface |
| `datetime` | 22 | release date, last played (`displayRelative`) |
| `badges` | 20 | folder / favorite / completed / collection / alt-emulator icons on rows |
| `clock`, `systemstatus` | 14, 13 | status chrome, 8 custom status icons |
| `carousel` | 13 | system view: full-screen artwork cards (`staticImage`, `itemSize 1 1`) |
| `rating` | 13 | stars |
| `sound` | 7 | navigation sounds in the `all` view |

Not used: `animation` (GIF/Lottie media), `gameselector`, `gamelistinfo`.

## Layout and aspect ratios

Layout is absolute: `pos`, `size`, `origin`, `maxSize`, `rotation`,
`zIndex` in screen fractions. There is no flow, no constraints and no
computed values, so aspect ratios are discrete variants from a closed
engine list of 24 names (`16:9` … `1:1`, most with a `_vertical` twin).
With the _Automatic_ setting `loadFile` picks the nearest declared
variant; a screen that matches none gets the closest one stretched,
because x fractions scale by width and y by height independently
([`loadFile`][esde-load]).

Art Book Next ships 12 variants designed on an 853×480 grid; every value
is annotated with its pixel source (`<pos>0.41617819 0.69791667</pos><!-- 355 335 -->`)
because the engine has no pixel units. Grid tile size is a second-level
variant keyed by system: 17 [`_coversize` files][abn-coversize] give the
`itemSize` per cover shape per aspect ratio.

## What a theme can and cannot reach

Themeable: everything in the system and gamelist views, the help bar in
both its browsing and menu states (`helpsystem` `scope`), `clock` and
`systemstatus`, navigation sounds, and the six view transitions. The
clock and status indicators have no `zIndex`; they render on top of
everything and stay visible while a menu is open, as does the
`scope menu` help bar.

Not themeable, by design: every menu (main menu, UI Settings, the
metadata editor, filters, scrapers, the theme downloader), dialogs, the
on-screen keyboard, the splash screen and the empty-system state. A
theme cannot make the settings unusable.

## Strictness

The engine [rejects][esde-load] the legacy `<formatVersion>` and
`<feature>` tags, [rejects][esde-element] the legacy `extra` attribute
and blank property values, and fails any conditional block whose name
isn't declared in the manifest. An unknown element type or property
fails the theme; a missing asset file only warns. The guide records the
legacy engine's bugs that had to be preserved "for maximum backward
compatibility" — fractional `maxLogoCount` rounded up, font sizes
rounded to integers — as the reason for the rewrite
([differences][esde-differences]).

## Observations for a Retroflux design

These are upstream choices worth citing, not decisions.

- Normalization to screen fractions is shared by every EmulationStation
  engine. Retroflux's [design-height viewport](ui.md#layout-and-drawing)
  solves resolution independence with a logical height and lets width
  follow the window, which is the "aspect-flexible" model ES-DE lacks
  and replaces with hand-maintained aspect variants.
- A manifest lets the frontend build its settings UI from the theme's
  own declarations and validate the theme against them, instead of
  parsing everything to discover what it offers.
- Binding by enumerated field is enough for a complete theme: no
  evaluator, nothing to fail at runtime. The cost is that anything the
  enumeration lacks (here, system descriptions and palettes) gets
  shipped as theme data instead.
- The themable surface stops at browsing. The engine implements 16
  element types and no menu widgets, which bounds the cost of "making a
  theme render correctly" to lists, grids, carousels and media.
- Triggers give graceful degradation: a theme can declare a simpler
  variant for unscraped systems instead of showing empty slots.

## Provenance

Both checkouts were kept outside this repository; nothing was copied or
vendored. The engine's MIT notice covers `ThemeData.cpp` and `THEMES.md`;
Art Book Next's CC-BY-NC-SA covers its XML and assets, so load freely but
mind the non-commercial and share-alike terms before redistributing or
adapting it.

[esde-tree]: https://gitlab.com/es-de/emulationstation-de/-/tree/0b2897d7d266607cf239138e0a374a4f69a814ed
[esde-license]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/LICENSE
[esde-map]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L161-L657
[esde-load]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L659-L818
[esde-element]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L2233-L2421
[esde-variants]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L1907-L1953
[esde-aspect]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L2035-L2080
[esde-views]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L29-L33
[esde-media]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L34-L45
[esde-attributes]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L148-L159
[esde-capabilities]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L1199-L1230
[esde-valid]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/ThemeData.cpp#L933-L934
[esde-gamelistview]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-app/src/views/GamelistView.cpp#L352-L370
[esde-systemfile]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-app/src/SystemData.cpp#L1756-L1769
[esde-docs]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/THEMES.md
[esde-docs-order]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/THEMES.md#L1662-L1678
[esde-differences]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/THEMES.md#L107-L154
[abn-tree]: https://github.com/anthonycaccese/art-book-next-es-de/tree/d772d07109701d9bd7c9fda305bfef6601105ab8
[abn-readme]: https://github.com/anthonycaccese/art-book-next-es-de/blob/d772d07109701d9bd7c9fda305bfef6601105ab8/README.md
[abn-theme]: https://github.com/anthonycaccese/art-book-next-es-de/blob/d772d07109701d9bd7c9fda305bfef6601105ab8/theme.xml
[abn-capabilities]: https://github.com/anthonycaccese/art-book-next-es-de/blob/d772d07109701d9bd7c9fda305bfef6601105ab8/capabilities.xml
[abn-colors]: https://github.com/anthonycaccese/art-book-next-es-de/blob/d772d07109701d9bd7c9fda305bfef6601105ab8/colors.xml
[abn-snes]: https://github.com/anthonycaccese/art-book-next-es-de/blob/d772d07109701d9bd7c9fda305bfef6601105ab8/_inc/systems/_metadata-global/snes.xml
[abn-coversize]: https://github.com/anthonycaccese/art-book-next-es-de/blob/d772d07109701d9bd7c9fda305bfef6601105ab8/_inc/systems/_coversize/4-3.xml
