# Browse a game library

Pass the **parent of ROMs** to the [desktop launcher](ui.md). For Game Boy,
put a cartridge at `~/Retroflux/ROMs/gb/Game.gb` and install the
[Retroflux GB core](#launch-games) under `~/Retroflux/Cores/`. In Clean, open **Nintendo Game Boy** and press Enter on the game. No BIOS, gamelist or theme is needed.

```sh
mise run ui -- "$HOME/Retroflux"
```

**Only play from a trusted local root you control.** This command authorizes
in-process code from its `Cores/` directory and known core IDs beside the
executable, plus emulator choices from the library’s
`retroflux.toml`. To disable playback and ignore both, use
`mise run ui -- "$HOME/Retroflux" --browse-only`. **Browsing can update your
shared library**, even with playback disabled: the launcher can
[fetch missing data for the entire library](#automatic-game-information). Favorites and play history
also use the shared gamelist. Without a root, the launcher runs its generated demo; on macOS it
opens the folder you chose in the app.

## Set up your Retroflux folder

Games, saves and BIOS files live together in **one Retroflux folder**. On first
launch, the [macOS app](macos.md) and [Android app](android.md) offer to:

- **Set up a new folder.** In the system's folder picker, go where you want to
  keep your games, make a folder called `Retroflux` and choose it. The app adds
  `BIOS/`, `Saves/`, `States/` and `ROMs/`, with the same system folders
  as ES-DE. `ROMs/systems.txt` lists them, and `systeminfo.txt` in each folder
  says which files go there. Then add your games.
- **Use one you already have.** An existing folder opens as is, including one
  copied from another device. Only missing folders are
  added, and system folders only if `ROMs/` is empty.

Setup never replaces files. If you pick a folder with other things in it, such as
`Documents`, the app asks to create `Retroflux` inside. It doesn't use a folder of
games on its own: copy those games into `ROMs/`. After reinstalling, the app finds
`Retroflux` if it is in your home folder or at the top of internal storage.
If it is anywhere else, choose it again.

**The app loads only the cores installed with it.** Unlike `retroflux ui ROOT`,
choosing a folder doesn't authorize its `Cores/` or `retroflux.toml`. To use
another folder, open App Settings → **General** → **Retroflux Folder**. This changes
where Retroflux looks; it doesn't move your files.

## Library layout

Only `ROMs/` is required. The names inside it are system IDs. Retroflux
imports ES-DE gamelists automatically. No conversion or setup step is needed.
For example, under the root:

```text
ROMs/
  gb/Homebrew/Moon Garden.gb
  gba/Glass.gba
ES-DE/
  gamelists/gb/gamelist.xml
  downloaded_media/gb/covers/Homebrew/Moon Garden.png
  collections/custom-Weekend.cfg
BIOS/
  dc/
Cores/
  retroflux_gb_libretro.so
  flycast_libretro.so
Theme/
  capabilities.xml
Themes/
  modern-es-de/capabilities.xml
Saves/
  gb/Homebrew/Moon Garden.srm
States/
  gb/retroflux_gb/Homebrew/Moon Garden.state1
.retroflux/
retroflux.toml
```

Top-level names are ASCII case-insensitive (`roms`, `bios`, `cores` work).
Use direct directories, not links; avoid duplicates like `ROMs` and `roms`.
Use `Theme/` for an optional default and put additional unpacked
[themes](emulationstation-themes.md#using-a-theme) in separate folders under
`Themes/`. Press **S** → **Theme** to switch. Keep the root stable while
Retroflux is running.

The [registry](../crates/retroflux-library/src/systems/data.rs) covers the
195 systems in the pinned Unix definitions. It separates IDs, full names,
theme directories and extensions. All launchers accept those extensions
case-insensitively. An unregistered system keeps its literal directory name
and uses the [shared format list](../crates/retroflux-frontend/src/environment/catalog.rs),
including bundled formats and any explicitly authorized extra extensions.
Loose files under the ROM root don't belong to a system and are ignored.

A visible game need not have a compatible core installed. **Browse-only**
uses the same catalog but opens details instead of requesting playback.
Discovery never takes core paths, mappings or format declarations from ROMs.
Preferences such as UI size stay with the launcher's data directory, even
when several installations browse the same ROMs.
See [Android](android.md), [Linux handhelds](handheld.md) and [Miyoo Mini](miyoo-mini.md)
for their narrower playback formats and storage locations.

For the example above, a minimal `ES-DE/gamelists/gb/gamelist.xml` is:

```xml
<gameList>
  <folder><path>./Homebrew</path><name>Independent games</name></folder>
  <game>
    <path>./Homebrew/Moon Garden.gb</path>
    <name>The Moon Garden</name><sortname>Moon Garden</sortname>
    <genre>Puzzle</genre><rating>0.8</rating><favorite>true</favorite>
  </game>
</gameList>
```

Paths are relative to the **system**, not the XML file. A missing gamelist
uses filename stems. A hidden game or folder is omitted. Folders come first;
game order uses `sortname`, then the display name as a fallback. A system's
`flatten.txt` shows games across its subfolders in one listing. A directory
containing `noload.txt` is skipped. No display label changes the launch path.

Discovery probes each system for an eligible file or visible subfolder;
it does not recursively index the library. A system can therefore turn out
to be empty. Opening a system streams XML on a worker. The index retains
paths and non-default metadata, not the document tree or indentation. Each
gamelist is limited to 96 MiB, 100,000 game and folder records, 32 levels of
nesting and 1 MiB per XML token or field. DTDs are rejected. Malformed or
over-limit gamelists fail that system's listing. Back restores the cached
parent; reopening a folder rescans it. An empty folder offers Refresh and a
failed read offers Retry. Keep the roots stable during use. Symlinks below
them are skipped, not a sandbox against concurrent replacement.

All Games, Recently Played, Favorites and custom collections skip systems whose
gamelists couldn't be read and show a warning. They never expose games from
those systems without their visibility metadata. Repair the gamelist and
reopen the page to include that system again.

On restart the launcher reopens the last folder and highlights the last
selection, without starting a game. It matches opaque IDs from a local
`.retroflux/library-*.txt` file against discovered entries. A missing folder
stops restoration at its parent. Delete the file to forget this position.

The launcher saves the cursor position after half a second without movement.
**UI Size** changes take effect immediately and are saved after a separate
half-second delay, so scrolling won't postpone the save. Suspension or exit
requests an earlier save of both. Favorites and play history don't wait
for these timers.

If local storage is unavailable or a write fails, the launcher displays a
warning. You can still browse and adjust UI size for the current session.
Ignored actions, such as pressing Back at the root, leave the warning visible.

## All Games and browsing

Clean shows a grid of systems, along with [Recently Played](#recently-played),
[Favorites](#favorites) and [Collections](#collections) when available.
Move with the D-pad or arrow keys, change pages with L/R or Q/E and press
Enter or A to open a system. Back returns to that tile. Resizing keeps it selected.

Clean uses [short names and controller icons](../crates/retroflux-frontend/src/menu/systems/tiles.rs)
for registered systems. For example, `mastersystem` shows **Master System**
and its two-button pad. Regional variants such as **Mega Drive JP** have
distinct labels. Custom folders keep their names. These labels don't change
discovery order, theme IDs or emulator selection.

Game counts appear as the library reads each visible tile in the background.
A missing count doesn't mean zero. System totals include games in subfolders;
Collections counts playlist entries, so a game in two lists counts twice.

**All Games** is the last tile. The launcher
indexes visible games (including those without XML records) by title in its
[working catalog](library-catalog.md#browse-the-index-in-either-menu).
It respects playlist grouping, hidden folders and `nogamecount`. The first
library-wide view can take longer than opening a single folder. Subsequent
scrolls and jumps read windows of the same order.

Highlight a game and choose **Actions → Sort & filter**. Sort favorites first,
by last played, play count, play time or rating. Show only completed or
unplayed games, or use **Search titles** to enter letters, digits and spaces
with the controller. Choose **Search**, tap **Results** or press Start to match part of a display name.
Filters apply to games on the current page, not its subfolders; use All Games
for a library-wide search. Back clears the temporary view. The launcher also
remembers the selected path for up to 32 pages during the session.

With playback enabled, a folder's `folderlink` can launch a game beneath it.
The link must name an actual visible descendant with a supported extension,
not a command, absolute path or symlink. Play history belongs to that game.
Choose **Actions → Open folder** to browse instead. Invalid links and
browse-only launches open the folder normally.

## Recently Played

The first presented game frame counts as a launch. Opening details or failing
to start a game doesn't count. Retroflux increments the play count and records
the local last-played time. Returning normally or closing the application
after successful play adds elapsed whole seconds (including pauses) and
updates the timestamp again, including on the immediate parent folder.

**Recently Played** appears first after a launch. When a gamelists directory
already exists, Recently Played and Favorites are both available at startup,
even if empty. Opening Recently Played resolves up to 50 visible games with
a play count, newest first. Timestamps have second precision; ties use path
order. Missing files are skipped without erasing their metadata.

## Automatic game information

The launcher automatically checks for missing information across the
**whole library**, even for games you haven't opened. After scrolling
settles for 300 ms, it prioritizes the selected game, other visible games
and adjacent rows. Clean and themed lists, grids and carousels share the
same queue. The background pass runs once per library session. Gameplay
and suspension pause new requests; outstanding work can finish.

For each game, **a custom title, descriptive metadata, artwork or a video
is enough to skip the whole lookup**, wherever it came from. A filename as
the title, a favorite or play history alone doesn't stop it. Retroflux also
respects hidden entries, `hidemetadata` and `nomultiscrape` on games and
parent folders.

For an eligible game the launcher checks the supported systems and sends
**the system ID and filename stem** (including any tags in the name) to
[Retroflux DB](https://db.retroflux.io) over HTTPS. It doesn't send the
directory path, game contents, hashes, saves or play history. This happens
automatically in Clean and ES-DE themes, including in `--browse-only`.
Browsing and playing still work offline. There's no setup step and no
video download.

Only an unambiguous name match for that system is saved. Retroflux rechecks
the library before adding the title and available details to the system's
`gamelist.xml`. It saves up to one small WebP in
`ES-DE/downloaded_media/<system>/miximages/`, keeping subfolders and the
original filename stem. It prefers a miximage, then a screenshot, title
screen or front cover. You can move these files with the library.
The downloader checks WebP structure and size limits without expanding
the pixels. Damage inside the compressed image may only become apparent
when the launcher tries to display it. Even unreadable artwork is never
automatically replaced.
Text can appear before the artwork. A private pending record under
`.retroflux/` lets a later pass finish a missing image without overwriting
your edits or media. The preview updates in place without re-sorting the
list. If you're using **Search titles**, games can appear or disappear as
their titles change. If the selected game drops out, its Details or Actions
panel closes rather than switching to another game.

## Artwork

Clean shows the selected game beside the list, or above it on narrow screens.
The preview includes available gamelist details and play history. Clean starts
loading local artwork immediately. After the selection is resolved it can
read both neighbors, or just the one ahead on a step through the list.
It keeps up to 16 recent covers (4 MiB of pixels) beyond the live selection
and neighbors. Hiding the preview or reloading clears this cache. When
you launch a game, Clean keeps only that game's already loaded cover for
the launch and return transitions. It won't start a new decode during play.

The preview reserves space without moving rows or touch targets and shows a
placeholder only if it finds no usable local image. The system and collection
directories still use the full width.

Themed menus queue the focused game's media ahead of other new requests
without changing which tile is drawn on top. The worker skips queued reads
that a new layout no longer needs. A decode already underway can finish;
its result cannot replace the new selection.

Mirror the ROM's subdirectories under the media type. Match the **original
filename stem**, not a display name or a filename including its game extension.
Clean and the [theme](emulationstation-themes.md#using-a-theme) property
`imageType=image` try miximages, screenshots, title screens and covers in
that order. Clean fits the image without cropping and skips images over
2048 pixels on either side. Themed folder art uses the complete physical folder
name: `Series.v2` looks up `Series.v2.png`. As in ES-DE, use lowercase media
extensions on case-sensitive filesystems: `.png`, `.jpg` or `.webp` for images.
The theme engine skips corrupt or oversized candidates. Use files no larger
than 8 MiB and images no larger than 4,194,304 pixels.

## Favorites

Highlight a game and open **Actions** (Y) → **Favorite** or **Unfavorite**.
Favorites follows the systems. A heart marks favorite games outside that list.
As in ES-DE, games with `nogamecount=true` don't appear in automatic
collections. Opening a shortcut reads the relevant games on demand; startup
doesn't parse every system to count them.

## Saving library changes

On Windows and Unix (including Android and the handhelds), the launcher
saves edits to a private SQLite database in `.retroflux/catalog-…` under the preferences
directory. **Quit normally before moving the card or opening ES-DE.** Keep
that directory if publication fails: it can contain changes not yet in XML.
The next open checks the library binding and attempts recovery. If private
storage can't be created, the launcher can still browse with an in-memory
catalog, but disables edits and automatic downloads. An existing catalog
that fails recovery or no longer matches the library blocks opening.

The launcher queues updates to `ES-DE/gamelists/<system>/gamelist.xml`,
including changes made from virtual pages. On a fresh library, only games
and folders with data to save need entries. Unfavoriting an otherwise
unchanged game can remove its entry; the ROM remains visible. These files,
not local favorites or recent-path overrides, carry changes between frontends.
Navigation and zoom remain private to Retroflux.

Use a trusted writable data root outside the ROM tree. **Use one writer at
a time**: close ES-DE before making changes here, and vice versa. Retroflux
preserves unrelated records, extension fields and comments. It refuses
ambiguous edits, including two registered system directories like `gb/` and
`GB/` that would write to the same gamelist.

- **Apply deltas.** Play counts and elapsed seconds advance from committed
  values, not a cached listing. The local commit can precede XML by a batch.
- **Replace once.** Retroflux verifies and syncs a temporary file in the
  same directory before replacing the original. It checks both the edited
  fields and a checksum of all bytes read back, including unrelated games.
  The rename publishes the change. If durability is uncertain, keep the
  private database for recovery rather than repeating a play.
- **Refresh from the commit.** The browser updates the game and its affected
  parent folder in retained pages. It waits for pending favorite toggles to
  settle before removing a row. Failed writes leave the last committed data
  in place and show a warning while browsing.

Affected pages wait for pending changes; unrelated systems can still load.
A full queue reports a save failure rather than blocking input. Shutdown
allows two seconds to drain accepted edits and publish outstanding batches.
A timeout means handoff failed. A forced exit may lose uncommitted changes.

## Collections

Put one file per custom collection in `ES-DE/collections`. For example,
`custom-Weekend.cfg` contains one game path per line:

```text
%ROMPATH%/gb/Homebrew/Moon Garden.gb
%ROMPATH%/gba/Glass.gba
```

Absolute paths under the ROM root also work. Use the portable form to move
between devices. Missing, hidden, unsupported and `nogamecount` entries
are skipped. Entries use `collectionsortname` ahead of their usual sort
key. Reopen Collections to rediscover lists. These lists and M3U playlists
are distinct: an M3U is one launch target.

## Launch games

The launcher looks for separate libretro libraries, including Pulse, in
`Cores/` under your trusted library root and beside the desktop executable.
To add a core, download the matching desktop ZIP from a trusted release,
verify it against its published `SHA256SUMS`, and unpack the library directly
into your library's `Cores/`. Keep the original filename: `<id>_libretro.so` on Linux,
`.dylib` on macOS or `.dll` on Windows. No configuration or `.info` file
is required for automatic selection of these cores in the current launcher:

| System | Release and core ID |
| --- | --- |
| Game Boy / Color | [retroflux_gb](https://github.com/nchapman/retroflux-gb/releases/tag/v0.3.0) |
| Game Boy Advance | [retroflux_gba](https://github.com/nchapman/retroflux-gba/releases/tag/v0.3.0) |
| NES / Famicom | [retroflux_nes](https://github.com/nchapman/retroflux-nes/releases/tag/v0.3.0) |
| SNES / Super Famicom | [retroflux_snes](https://github.com/nchapman/retroflux-snes/releases/tag/v0.3.0) |
| Dreamcast | [retroflux_dc](https://github.com/nchapman/retroflux-dc/releases/tag/v0.1.0) (technical preview; standalone CHD only) |
| PlayStation | [retroflux_psx](https://github.com/nchapman/retroflux-psx/releases/tag/v0.3.0) (requires a compatible US `scph5501.bin` in `BIOS/`) |
| Genesis / Master System / Game Gear | [retroflux_md](https://github.com/nchapman/retroflux-md/releases/tag/v0.3.0) (noncommercial; falls back to the older `retroflux_genesis` ID, which v0.3.0 uses; automatic selection excludes Sega CD) |
| PICO-8 cartridge PNGs | [retroflux_p8](https://github.com/nchapman/retroflux-p8/releases/tag/v0.2.0) (falls back to the older `retroflux_pico` ID) |

Explicit mappings below take precedence. Otherwise, for matching cartridges
and ZIP or 7z archives, the launcher checks these IDs and then [ES-DE's libretro emulators](../crates/retroflux-frontend/src/emulators/es_de.rs)
for the system, in its order for your platform,
in your library first. A Zstandard file such as `Game.gb.zst` is treated as
its original format for discovery, titles, artwork and core selection. Keep the
original extension: `Game.zst`, compressed archives and compressed `.cue`, `.gdi`
or `.m3u` files are not listed. Large games need enough memory or temporary disk
space; see [content handling](architecture.md#content). Beside the executable, only
Retroflux's own IDs and the [emulators its apps include](android.md#bundled-emulators) are tried.
For automatic selection, a trusted library may supply an optional sibling
`<id>_libretro.info` with, for example, `supported_extensions = "gb|gbc"`.
A known mismatch skips that candidate without loading it. Missing or ambiguous
metadata does not disqualify a core. Archives are checked by the loader, not
filtered by the container suffix. Automatic choices are checked against the
opened core before content is loaded. Explicit game and system mappings
override extension hints. The launcher does not retry after a load failure. Back up any
saves from earlier built-in cores before switching. State formats and save
identities can differ, and the launcher does not convert them automatically.
Review licenses, notices and corresponding source obligations before
redistributing any build or core.

Install other trusted libretro libraries directly under `Cores/`
and put their firmware under `BIOS/`, keeping any required subdirectories.
No cores are downloaded. A missing core only blocks the affected game.
Games run in the launcher process. Trust both the content and the cores: a crashing
or hung core can take down the application. Use cores that release resources,
stop callbacks and reset their state at deinit. The launcher keeps each loaded
library mapped until exit. Quit before updating a library, even if it failed
validation. In particular, avoid MAME 2015 and MAME 2016 builds that fail
on repeated initialization. A successful standalone launch doesn’t test reuse.

**PlayStation 2:** Put your dumped BIOS in `BIOS/pcsx2/bios/`. The apps
prefer PCEE2 for ISO and CHD, with ParaLLEl PS2 still selectable. Bundled
CISO games use ParaLLEl PS2.

**Original Xbox:** The pinned ES-DE list has no libretro Xbox entry, so
Retroflux looks for `xemu` for games under `ROMs/xbox/`. Use Xbox-format
`.iso` or `.xiso` images or `.chd`. Put your own `mcpx_1.0.bin` and
`Complex_4627v1.03.bin` dumps in `BIOS/xemu/`. Keep the folder writable:
[xemu](https://github.com/WizzardSK/xemu-libretro#setup) stores the virtual
hard disk and EEPROM there. Desktop users must supply a trusted build in
`Cores/` with its dependencies. See [Android limitations](android.md#bundled-emulators).

Open **Game Actions → Emulator** to check what would launch without
opening native code. Choose a game override or a system default. The list
contains installed candidates for this system and format, not every file in
a plugin directory. The picker marks missing firmware; you can still save
a preference before installing it. Choose **Default** to clear a menu choice. A missing or
incompatible saved choice stops launch until you change it. The frontend
stores IDs in `.retroflux/settings/emulators.toml`; editing that file
cannot authorize an arbitrary library. Browse-only mode has no chooser.

A trusted desktop core's optional sibling `.info` can declare required
firmware. Before launch the frontend checks complete, unambiguous numbered
tables with explicit optional flags. Install required regular files relative
to `BIOS/`, without symlinks. Automatic selection skips candidates with
known missing firmware before opening any core. An explicit choice reports
the missing file instead. Passing this check does not verify file contents
or prove a core will load. Unknown requirements still belong to the core.

To supply explicit desktop mappings, create `retroflux.toml` at the root.
Menu choices win at the same scope; a game mapping beats a system menu choice.
A game setting overrides a system setting. Keys under `games` are exact
ROM-relative paths, including the system directory and filename extension.

```toml
[systems]
gb = "gambatte"

[games]
"gb/Homebrew/Moon Garden.gb" = "sameboy"
```

For this game, install `Cores/sameboy_libretro.so` and for other GB games
install `Cores/gambatte_libretro.so` (on macOS use `.dylib`; Windows `.dll`). IDs contain only ASCII letters,
digits, underscores and hyphens. No symlinks, plugin scans or downloads.
A missing explicit choice fails without fallback. Unknown systems require a
mapping. XML commands, shortcuts and alternative emulator labels cannot
select native code or start external processes.

Flycast remains an optional Dreamcast core. On Linux with
[surfaceless EGL and desktop OpenGL Core](compatibility.md#flycast-on-linux),
install `Cores/flycast_libretro.so` in your library. If both cores are in
that folder, Retroflux DC comes first for CHDs. Flycast's default shared
memory card for player one lives under
`BIOS/dc/`, not beside the game.

For multi-disc games, launch an existing `.m3u` supported by your core.
If the core reports multiple images, use **Options → Disc** in the game
menu. Highlight the new disc and confirm with **A**.
**B** cancels. The menu numbers discs from 1 in the order reported by
the core. If the core can start with another disc, **Play** begins with the
one that was last in the drive. **Start Fresh** begins with the first.
If the core refuses a change, check the current disc before retrying.
When the tray is open or empty, the picker stays available as long as the
core offers at least one image. Highlighting an image doesn't insert it.

Press **F1** or **L3 + R3** in the player for the [game menu](cli.md#windowed-shortcuts),
or **Esc** to quit directly. The game, menu and library share one window.
The [shared worker](../crates/retroflux-frontend/src/playback/worker.rs) runs
the core and receives keyboard and controller input from the desktop host.
Quitting a game returns to the same row and scroll position after saving;
closing the window exits the application. [Saves](#find-and-move-saves) go in
`Saves/` and `States/`. Preferences, UI history and appearance go in
`.retroflux/` in the selected root.

**Play** automatically resumes the last clean exit for cores that support
persistent states. The state loads after one hidden frame, because some cores
finish starting up only then. MAME 2003 (0.78) always starts fresh, since it can
crash on a restore. Manual slots remain
available, but support varies by game. Only use trusted local save files.
**Actions → Start Fresh** (or X)
starts at power-on with battery data intact; playing and quitting replaces
the resume point. The launcher keeps it in `.state.auto`, separate from
manual slots 0–9. It belongs to the battery save it was made with: if you replace
that file, even with an older one, the game starts from your file instead.
If the state is damaged or the emulator refuses it, for example after an
update, a message says so and the game starts from its battery save. The next
exit keeps the old state as `.state.auto.prev`. Headless `run` never auto-resumes.

Two emulators have special startup behavior in the player:

- **ProSystem 1.3e** boots directly into the cartridge, even with an optional
  Atari 7800 BIOS installed. If an old resume still hangs at the logo, choose
  **Start Fresh**, then play and quit to replace it.
- **MAME 2003-Plus** defaults to **Skip Disclaimer** so the copyright box
  doesn't cover a resumed game. To see it again, disable that option under
  **Emulator** and save the setting before relaunching. **Skip Warnings**
  is unchanged.

If you overwrite a slot by mistake, choose **Undo Save State** in the pause
menu before saving again, loading a state or quitting. Choosing it again
reverses the undo. Loading a state in play first writes the battery save.

### Find and move saves

Files use the game's name and keep its folders under `ROMs/<system>/`. For
`ROMs/gb/Homebrew/Moon Garden.gb`:

| File | Contents |
| --- | --- |
| `Saves/gb/Homebrew/Moon Garden.srm` | Battery save |
| `Saves/gb/Homebrew/Moon Garden.srm.prev` | [Previous version](autosaves.md#recovery-at-launch) of the battery save |
| `Saves/gb/Homebrew/Moon Garden.srm.recovered` | Progress that couldn't be [saved normally](autosaves.md#recovered-saves) |
| `States/gb/retroflux_gb/Homebrew/Moon Garden.rtc` | Clock, for games that have one |
| `States/gb/retroflux_gb/Homebrew/Moon Garden.state` | State slot 0 |
| `States/gb/retroflux_gb/Homebrew/Moon Garden.state1` … `.state9` | State slots 1–9 |
| `States/gb/retroflux_gb/Homebrew/Moon Garden.state.auto` | Automatic resume |

**Battery saves belong to the system**, so progress can follow a game between
emulators. Some emulators use different save formats. If the size doesn't
match, the game doesn't start and the file is left alone. A matching size
can't prove that the format matches, so back up before switching emulators.
**States and clocks belong to one emulator** and can't be used by another.
Some cores write their own files, such as memory cards, beside the game's battery
save or in `BIOS/`. Games in one folder share a card if the core uses one name
for all of them.

**Renaming or moving a game?** Quit first, then rename or move its save files
the same way. **Bringing a save from elsewhere?** Copy the battery save to the
path above. RetroArch `.srm` files work when both cores use the same raw
format, including the shorter files that mGBA and Genesis Plus GX write.
RetroArch states can't be loaded. A `.rtc` file from elsewhere is ignored, since
every emulator has its own clock format.

Two games in one folder can share a name, such as `Tetris.gb` and
`Tetris.zip`. Retroflux remembers which game the saves belong to and asks
before another one uses them. Choose **Back** to leave them alone, then rename
one of the games to give it its own saves. **Use These Saves** keeps the battery
save for the new game and starts it from power-on. You'll see the same
question after replacing a game with a different version, but not after editing
a playlist or disc sheet such as `.m3u` or `.cue`. Saves copied from
elsewhere belong to the first game that opens them. This check doesn't cover
files that a core writes itself: keep separate names for games whose core
names its own memory cards after them.

### Launch multi-disc games

Every launcher lists a complete multi-disc set once, under its M3U. Its saves
use the playlist's name. The
playlist must name at least two distinct, visible sibling images by exact
filename (CHD, CUE, ISO, PBP or GDI). Missing files or paths outside that
folder prevent grouping. The launcher doesn't rename files or merge saves.

An existing Favorite or [custom collection](#collections) still opens the
exact image. To reach a grouped disc directly, add its path to a collection,
for example `%ROMPATH%/psx/Game (Disc 1).chd`. A disc launched directly uses
saves under its own name.

### Try the Pulse test core

Try the separate Pulse library with a one-byte cartridge:

```sh
demo=$(mktemp -d)
mkdir -p "$demo/ROMs/pulse"
printf '\002' > "$demo/ROMs/pulse/Green Bar.pulse"
mise run ui -- "$demo"
```

## Use without the launcher

[retroflux-library](../crates/retroflux-library/src/lib.rs) has no window,
controller, player or emulator dependency. Create a `Catalog` from the ROM
root and `ListingOptions`. Use it on a worker. Each game is an owned snapshot
with its display title, metadata and media lookups, whether or not it has
stored metadata. No parsing or merging is required by the caller:

```rust
for game in catalog.games(&["*"]) {
    let game = game?;
    if game.is_favorite() {
        println!("{}: {} plays", game.name, game.play_count());
    }
}
```

Iteration follows browsing order and reads each folder only when reached.
Sorting requires a folder listing, and visibility requires the current
system's index. A read error skips that subtree if the caller continues.
For paged browsing use `read_root` and `read_folder`. For virtual pages use
`favorites_report`, `recent_report`, `read_collection_report` or
`resolve_report` and inspect `skipped_systems`.

`catalog.set_favorite(&game, true)?`, `record_play` and `finish_play` return
the committed game snapshot. They update the physical game even when given
a collection entry. Use `catalog.commit(&game, change)?` when you also
need the updated parent folder. Catalog clones serialize edits and share
one system index. A commit discards that system's index; the next read
rebuilds it. Between commits, reads check file size and modification time.
After external edits, call `catalog.invalidate()` and refresh the listing
before starting another sweep. With the same size and modification time,
an old populated listing can still suppress a lookup until refreshed.
No listing snapshot can authorize a download or publication.
Both `Game::media` and `Folder::media` create deferred lookups;
`Media::resolve` does I/O.
See the [window example](../crates/retroflux-window/examples/library_browser.rs)
and [asynchronous browser](../crates/retroflux-browser/src/lib.rs).

The catalog itself never uses the network. Embedders can call
`Browser::request_metadata(visible)` for just the selected game or
`Browser::request_nearby_metadata(visible)` to include adjacent rows.
Call when selection or visibility changes. Only
`Browser::request_library_metadata(visible, indices)` opts the browser
into the background sweep and restores durable jobs. Report current visible
row indices after layout. Poll for updates and observe `metadata_deadline`.
`Browser::metadata_error()` reports service failures and invalid saved jobs.

The [metadata service](metadata-service.md) also supports explicit downloads
without the UI. Use `Mode::Jobs` to restore and accept explicit jobs without
the sweep, or `Mode::Scoped` for viewport requests alone. Pass clones of one
catalog, not separate writers. `download(Scope::System("gb".into()))`
returns a receiver for the durable job ID. Use `progress` to inspect the
current pass and `pause`, `resume` or `cancel` with that ID. On restart,
unfinished jobs rediscover their scope, skipping completed files. The
lookup follows Retroflux DB's v1 contract at `1544218` and the
[ES-DE field and media conventions at 6cfa6f8](https://gitlab.com/es-de/emulationstation-de/-/tree/6cfa6f8d830fe913e30112e9041d62bb185d4741/es-app/src).

## Contracts and verification

The reference is [ES-DE at 0b2897d](https://gitlab.com/es-de/emulationstation-de/-/tree/0b2897d7d266607cf239138e0a374a4f69a814ed)
([MIT notice](../crates/retroflux-library/NOTICE)). This is **data compatibility**,
not a port of its launcher or every configuration option. Retroflux doesn't
load custom system XML, execute scripts, expand arcade names, interpret
directories as games or use alternative emulator labels for launching. It uses the same
Unix registry across hosts rather than copying platform launch rules.

The [working catalog](library-catalog.md) keeps this layout and
separates inventory from metadata. The [database design](catalog-schema.md)
describes the [SQLite-only All Games worker](library-catalog.md#use-the-virtual-all-games-worker).
Both menus share [indexed navigation](library-catalog.md#browse-the-index-in-either-menu).
The private database is not part of the portable library. Try
`mise run library:catalog -- 1000` for a disposable import, edit, flush and
reopen. For a full offline download with synthetic artwork through publication
and close, run `mise run metadata:catalog -- empty 1000`. See the
[acquisition results](library-catalog.md#sustained-acquisition).

For [strict XML validation](xml-contracts.md) and headless checks:

```sh
mise run library:check
mise run library:bench
mise run library:bench -- --games 20000
mise run library:bench -- --games 10000 --systems 5 --media
ESDE=/path/to/emulationstation-de PUGIXML=/path/to/pugixml mise run library:oracle
```

The benchmark defaults to 10,000 empty files and a pretty-printed gamelist
with multiline descriptions and 16 or more fields per game. Use `--compact`
for the smaller baseline, `--games` for 1–50,000 games per system, `--systems`
for 1–5 systems and `--media` for cover lookups. Timings exclude fixture
generation and use a warm OS cache, not real device latency. They include
SQLite import, iteration, favorite and play commits, recent-game resolution
and a separate XML publication and close timing. To measure peak
RSS on Linux, run `/usr/bin/time -v target/release/examples/library_bench`
with the same flags after building, not around Cargo. RSS includes fixture
generation but excludes the UI, artwork decoding and emulator.

To benchmark acquisition **offline**, run `mise run metadata:sweep -- curated 10000`
or `mise run metadata:sweep -- empty 10000` (100–10,000 games). Each run creates
a disposable SQLite catalog, uses a local provider with tiny images and
verifies the resulting titles, descriptions, artwork count and activity.
The timed job includes a selection, favorite and play save after a quarter
of the games have been discovered.
The sweep times database open through publication and close, excluding
fixture setup, final validation and cleanup. Selection
measures time to settle, including storage contention; for a new match the
benchmark also reports when text and artwork reach the observer. XML passes
and parsed bytes count completed parser walks. Output counts calls and bytes
to the staging file; coarse stamp hashing counts separate fingerprint reads.
None of these count physical I/O. This is not a network or rendering test.

For a handheld, run the release `metadata_sweep` executable directly. Set
`TMPDIR` to an empty writable directory on the **library volume**, not a RAM
disk. For example, on a stock TrimUI Brick with a mounted microSD:

```sh
scratch=$(mktemp -d /mnt/SDCARD/rf-sweep.XXXXXX) || exit 1
TMPDIR="$scratch" /usr/bin/time -v /tmp/metadata_sweep curated 10000
rmdir "$scratch"
```

Check the mount and available space first. Keep stock mount flags (notably
`sync`), record the filesystem and power state and run one job per process.
Wall time and peak RSS include setup and verification. Creating and deleting
10,000 separate files on FAT can take longer than the sweep. A disconnected
shell can leave synthetic files behind; inspect only that run's scratch
directory before cleanup.

To measure **live Retroflux DB** performance rather than disk access, run
`mise run metadata:bench -- --live`. Without `--live` it prints usage
and sends nothing. It uses ten fixed public Game Boy titles and never
opens your library. It compares metadata batch sizes, gzip versus
uncompressed JSON, and one versus three image workers sharing a pool.
HTTP bytes include headers and framing before decompression but exclude
TLS. Initial passes and warm timings include parsing and WebP validation,
not storage. The separate system-job timing includes creation of a
disposable library, discovery, publishing and verification of saved titles
and image hashes. Server caches and network conditions can vary.

The library tests interrupt child processes just before and after replacement
and reopen the library. They also simulate truncated or altered temporary
files, conflicting destination changes and failed renames. These tests cover
process interruption, not power loss or a device that falsely reports data
as synced.

The Linux oracle uses the
[same prerequisites as the theme oracle](emulationstation-themes.md#comparing-the-compilers).
It checks the generated registry against upstream XML and builds the actual
pinned C++ folder scanner, gamelist parser, sorting and file methods with a
minimal host. The [shared fixtures](../crates/retroflux-library/tests/oracle.rs)
compare discovery, sorted order, metadata, visibility, nested and flattened
paths, counts and media precedence on NES, SNES, Game Boy and PlayStation.
They also load Retroflux-written game and folder metadata in ES-DE. They
check collection eligibility, not the complete collection manager,
ES-DE UI, configuration discovery or launch commands.
