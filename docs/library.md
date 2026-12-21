# Browse a game library

Retroflux reads an ES-DE library without importing, rewriting or launching
anything. Pass the **ROM directory**, not an individual system folder.
With no directory the [launcher](ui.md) runs its generated demo.

```sh
mise run ui -- "$HOME/ROMs"
mise run ui -- "/mnt/card/ROMs" --es-de "$HOME/ES-DE" --theme "$HOME/ES-DE/themes/mytheme-es-de"
```

## Library layout

By default `ES-DE` is beside `ROMs`. Use `--es-de DIR` for a different data
root. The names under `ROMs` are system IDs. For example:

```text
ROMs/
  gb/Homebrew/Moon Garden.gb
  gba/Glass.gba
ES-DE/
  gamelists/gb/gamelist.xml
  downloaded_media/gb/covers/Homebrew/Moon Garden.png
  collections/custom-Weekend.cfg
```

The [registry](../crates/retroflux-library/src/systems/data.rs) covers the
195 systems in the pinned Unix definitions. It separates IDs, full names,
theme directories and extensions. Desktop browsing accepts those extensions
case-insensitively, not necessarily playable by your core. An unregistered
system keeps its literal directory name and uses the host's explicit format
list. Loose files under the ROM root don't belong to a system and are ignored.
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

Recently Played, Favorites and custom collections skip systems whose
gamelists couldn't be read and show a warning. They never expose games from
those systems without their visibility metadata. Repair the gamelist and
reopen the page to include that system again.

On restart the launcher reopens the last folder and highlights the last
selection, without starting a game. It matches opaque IDs from a local
`.retroflux/library-*.txt` file against discovered entries. A missing folder
stops restoration at its parent. Delete the file to forget this position.
If local storage is unavailable or a write fails, the launcher warns in the
header. You can still browse and adjust UI size for the current session.

## Recently Played

Once a game produces a frame, **Recently Played** appears first in the
library. It keeps up to 24 distinct games in last-played order. Opening
details or failing to start a game doesn't count. Playing the same file
from another list moves it to the front without creating another save.
Use **A** to resume or **X** to start fresh, just as in the original folder.

The launcher stores relative paths in a local `.retroflux/recent-*.txt`
file per library. Missing games are skipped. Delete the file with the
launcher closed to clear the list without losing any saves.

## Artwork

Mirror the ROM's subdirectories under the media type. Match the **original
filename stem**, not a display name or a filename including its game extension.
The stock browser and the theme property `imageType=image` try miximages,
screenshots, title screens and covers in that order. Themed folder art uses
the complete physical folder name: `Series.v2` looks up `Series.v2.png`.
As in ES-DE, use lowercase media extensions on case-sensitive filesystems:
`.png`, `.jpg` or `.webp` for images. Use PNG for the stock preview. The
[theme engine](emulationstation-themes.md#using-a-theme) also handles JPEG;
not every format discovered by the library can be rendered yet.

## Favorites

Highlight a game and open **Actions** (Y) → **Favorite** or **Unfavorite**. The shortcut
follows the systems. When the gamelists directory exists it stays available,
even if empty: imported favorites are resolved when you open the shortcut,
not by parsing every XML file at startup. Stars on individual games are
available immediately. Imported favorites must have `favorite=true` and
not `nogamecount=true`. Explicit additions and exclusions in the local
`.retroflux/favorites-*.txt` override imported values without editing them.
While a change saves, you can browse other systems. Opening Favorites or
refreshing the root waits for that save to finish. Missing games are skipped,
not deleted from your lists. An unreadable local file disables editing
instead of overwriting it.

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

```sh
mise run ui -- "/path/to/ROMs" --emulators "/path/to/Emulators"
```

**Only specify a local directory of trusted native libraries that you control.**
Keep it separate from ROMs and shared or writable-by-others folders. Games
run in the launcher process. Trust both the content and the cores: a crashing
or hung core can take down the application. Use cores that release resources,
stop callbacks and reset their state at deinit. The launcher keeps each loaded
library mapped until exit. Quit before updating a library, even if it failed
validation. In particular, avoid MAME 2015 and MAME 2016 builds that fail
on repeated initialization. A successful standalone launch doesn’t test reuse.

The launcher checks a trusted Retroflux preferences file (optional), then
[installed defaults](../apps/retroflux/src/launcher/player.rs) for the system.
A game setting overrides a system setting. Keys under `games` are exact
ROM-relative paths, including the system directory and filename extension.

```toml
[systems]
gb = "gambatte"

[games]
"gb/Homebrew/Moon Garden.gb" = "sameboy"
```

```sh
mise run ui -- "$HOME/ROMs" --emulators "$HOME/Emulators" --emulator-preferences "$HOME/retroflux.toml"
```

For this game, install `sameboy_libretro.so` directly in the chosen directory
(on macOS use `.dylib`; Windows `.dll`). IDs contain only ASCII letters,
digits, underscores and hyphens. No symlinks, plugin scans or downloads.
A missing explicit choice fails without fallback. Unknown systems require a
mapping. XML commands, shortcuts and alternative emulator labels cannot
select native code or start external processes.

On Linux with [surfaceless EGL and desktop OpenGL Core](compatibility.md#flycast-on-linux),
`dreamcast/` uses `Emulators/flycast_libretro.so`. Leave the CHD
intact. Flycast's default shared memory card for player one lives under
`.retroflux/system/dc/`, not beside the game.

For multi-disc games, launch an existing `.m3u` supported by your core.
If the core reports multiple images, use **Options → Disc** in the game
menu. Highlight the new disc and confirm with **A**.
**B** cancels. The menu numbers discs from 1 in the order reported by
the core. A change affects this session, not the playlist or preferences.
If the core refuses a change, check the current disc before retrying.
When the tray is open or empty, the picker stays available as long as the
core offers at least one image. Highlighting an image doesn't insert it.

Press **F1** or **L3 + R3** in the player for the [game menu](cli.md#windowed-shortcuts),
or **Esc** to quit directly. The game, menu and library share one window.
Quitting a game returns to the same row and scroll position after saving;
closing the window exits the application. The player uses its normal local
`.retroflux/saves` and `.retroflux/system` directories relative to the working
directory, not the ROM tree.

**Play** automatically resumes the last clean exit for cores that support
persistent states. MAME 2003 (0.78) and MAME 2003-Plus start fresh because
restoring before the first frame can crash or fail. Manual slots remain
available, but support varies by game. Only use a trusted local save directory.
**Actions → Start Fresh** (or X)
starts at power-on with battery data intact; playing and quitting replaces
the resume point. The launcher reserves `.state255` for this, separate from
manual slots 0–9. A newer battery file takes priority. Damaged or incompatible
snapshots are skipped and preserved until you launch fresh. If the core itself
rejects a restore, the launch stops rather than continuing with partially
restored memory. Use Fresh to recover. Standalone `run` never auto-resumes.

### Recover multi-disc progress

**Previously launched a disc directly?** Launch that same image to use its
existing saves and resume point. A playlist is a different launch target.
To see individual images alongside their playlists without editing the library:

```sh
mise run ui -- "/path/to/ROMs" --emulators "/path/to/Emulators" --show-discs
```

Star the disc under **Actions** to keep it accessible from Favorites when you go
back to the default grouped view. Explicit lists still launch the exact file.

**Previously launched a playlist?** Two games can have identical playlist
text. Retroflux now keeps frontend saves for each M3U path in a separate
`playlist-*` directory under the save directory. Moving or renaming a
playlist changes that directory; editing its contents changes the filenames.
The old files are left alone. Retroflux never guesses which game owns them.

To recover a **trusted** set for the same game, core and unchanged playlist:

1. Back up your local saves. Launch the playlist and note the **Playlist
   saves** directory printed in the terminal. Quit Retroflux.
2. Look for the corresponding filenames in the old save directory. Older
   versions stored them directly in `.retroflux/saves`. If the playlist
   moved, look in its previous `playlist-*` directory instead.
3. Only if you know the files belong to this game, copy the matching
   `.srm`, `.rtc` and `.stateN` files you want to recover into the new
   directory, keeping their names. Back up any progress there first. Don't
   copy lock files or rename a direct-disc save to match a playlist. A newer
   battery save still takes precedence over automatic resume.

### Try the Pulse test core

On Linux, use the repository's diagnostic core and a one-byte file:

```sh
mise exec -- cargo build --locked --release -p retroflux-pulse-libretro
demo=$(mktemp -d)
mkdir -p "$demo/Emulators" "$demo/ROMs/pulse"
cp target/release/libretroflux_pulse_libretro.so "$demo/Emulators/pulse_libretro.so"
printf '\002' > "$demo/ROMs/pulse/Green Bar.pulse"
printf '[systems]\npulse = "pulse"\n' > "$demo/preferences.toml"
mise run ui -- "$demo/ROMs" --emulators "$demo/Emulators" --emulator-preferences "$demo/preferences.toml"
```

## Use without the launcher

[retroflux-library](../crates/retroflux-library/src/lib.rs) has no window,
controller, player or emulator dependency. Create a `Catalog` from the ROM
root and `ListingOptions`. Use `read_root`, `read_folder`, `discover_collections`,
`read_collection`, `favorites` and `resolve` on a worker. To detect partial
results, use `read_collection_report`, `favorites_report` or `resolve_report`
and inspect `skipped_systems`. Clones share one parsed system index, invalidated
by a change in file size or modification time. Both `Game::media` and
`Folder::media` create deferred lookups; `Media::resolve` does I/O.
See the [window example](../crates/retroflux-window/examples/library_browser.rs)
and [asynchronous browser](../crates/retroflux-browser/src/lib.rs).

## Contracts and verification

The reference is [ES-DE at 0b2897d](https://gitlab.com/es-de/emulationstation-de/-/tree/0b2897d7d266607cf239138e0a374a4f69a814ed)
([MIT notice](../crates/retroflux-library/NOTICE)). This is **data compatibility**,
not a port of its launcher or every configuration option. Retroflux doesn't
load custom system XML, execute scripts, expand arcade names, interpret
directories as games or write back play statistics. It uses the same
Unix registry across hosts rather than copying platform launch rules.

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
generation and use a warm OS cache, not real device latency. To measure peak
RSS on Linux, run `/usr/bin/time -v target/release/examples/library_bench`
with the same flags after building, not around Cargo. RSS includes fixture
generation but excludes the UI, artwork decoding and emulator.

The Linux oracle uses the
[same prerequisites as the theme oracle](emulationstation-themes.md#comparing-the-compilers).
It checks the generated registry against upstream XML and builds the actual
pinned C++ folder scanner, gamelist parser, sorting and file methods with a
minimal host. The [shared fixtures](../crates/retroflux-library/tests/oracle.rs)
compare discovery, sorted order, metadata, visibility, nested and flattened
paths, counts and media precedence on NES, SNES, Game Boy and PlayStation.
They check collection eligibility, not the complete collection manager,
ES-DE UI, configuration discovery or launch commands.
