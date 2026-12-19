# Browse a game library

```sh
mise run ui -- "/path/to/Roms"
```

Point the [launcher](ui.md) at a directory of systems, a single
folder of games or a mounted share. With no argument it still runs the
self-contained demo. Open a folder to browse it, or a file to see its original
filename and emulator hint. **Browsing doesn’t launch a game or load a core.**
It reads folder metadata, M3U playlists and optional artwork, not the game
images. Back returns to the same selection and scroll position. The launcher
keeps parent listings in memory; reopen a child to
rescan it. An empty folder offers Refresh, and a failed read offers Retry.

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

To show cover art for `Pocket (first)/Moon Garden.gb`, place a still PNG
at `Pocket (first)/.res/Moon Garden.gb.png`. Include the full filename,
even for a playlist. Use up to 8 MiB and 2048 pixels per side. The launcher
looks up only the highlighted game after a short pause and scales the
image down to fit. Narrow layouts and missing or invalid images leave
the full width for the list. There's no downloader or artwork database.
Use a trusted library. As with folder browsing, symlink checks don't protect
against another writer replacing files or directories during a read.

## Favorites

Highlight a game and press **Y** to add or remove its star. **Favorites**
appears above Collections after the first star. It lists games by
name across systems. Removing a star never deletes a game or edits a
collection. The launcher saves relative paths per library in a local
`.retroflux/favorites-*.txt` file. A missing game stays on that list and
reappears when you reopen Favorites with the file available. If the list
can't be read, browsing still works but edits are disabled. Check local
permissions or move the damaged file aside and restart to start a new list.

## Collections

Use an existing LessUI layout or make a **Collections** directory beside
your ROM directory. Each visible text file is one list. For example,
`Collections/Weekend.txt` might contain:

```text
/Roms/Pocket (first)/Homebrew/Moon Garden (USA).gb
/Roms/Pocket (second)/Sea Glass.gbc
```

Start each line with the literal `/Roms/`, even if the chosen directory has
another name. Use the actual folders and filenames, including emulator IDs,
tags and extensions. The launcher reads only the listed paths, skips missing
or unsupported files and rejects traversal and symlink entries. It preserves
line order and repeated entries.

An optional shared `Collections/map.txt` maps an exact filename (including
extension) to a display name separated by a **tab**. It can rename both
`Weekend.txt` and games in any collection. A name beginning with a dot
hides the entry. As in LessUI, applying a visible game alias sorts that
collection by display name. Use UTF-8 files up to 1 MiB and aliases up to
1,024 bytes. Neither aliases nor hidden entries affect the original folders
or Favorites.

Both views use the original game's emulator, saves and resume point.
**Collections** appears only when a visible list exists. Reopen it to
refresh the lists; restart the launcher after adding the first one.

## Launch games

```sh
mise run ui -- "/path/to/Roms" --emulators "/path/to/Emulators"
```

**Only specify a local directory of trusted native libraries that you control.**
Keep it separate from ROMs and shared or writable-by-others folders. Games
run in the launcher process. Trust both the content and the cores: a crashing
or hung core can take down the application. Use cores that release resources,
stop callbacks and reset their state at deinit. The launcher keeps each loaded
library mapped until exit. Quit before updating a library, even if it failed
validation. In particular, avoid MAME 2015 and MAME 2016 builds that fail
on repeated initialization. A successful standalone launch doesn’t test reuse.

The folder suffix is the entire mapping. On Linux, `Game Boy (gb)/` uses
`Emulators/gb_libretro.so`. On macOS use `.dylib`; on Windows use `.dll`.
There's no extension-based fallback, settings file, download or plugin scan.
Only a direct regular file is accepted, not a symlink. Missing identifiers
or libraries produce an error; Back restores your selection. Install the file
and select the game again without restarting.

On Linux with [surfaceless EGL and desktop OpenGL Core](compatibility.md#flycast-on-linux),
`Dreamcast (flycast)/` uses `Emulators/flycast_libretro.so`. Leave the CHD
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
**X / Fresh**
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
mise run ui -- "/path/to/Roms" --emulators "/path/to/Emulators" --show-discs
```

Star the disc with **Y** to keep it accessible from Favorites when you go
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
mkdir -p "$demo/Emulators" "$demo/Roms/Test (pulse)"
cp target/release/libretroflux_pulse_libretro.so "$demo/Emulators/pulse_libretro.so"
printf '\002' > "$demo/Roms/Test (pulse)/Green Bar.pulse"
mise run ui -- "$demo/Roms" --emulators "$demo/Emulators"
```

## Folder conventions

```text
Roms/
  Pocket (first)/
    Homebrew/
      Moon Garden (USA).gb
      Moon Garden (USA) (Demo).gb
  Pocket (second)/
    Sea Glass.gbc
  Arcade/
    example.zip
```

- Only system directories directly under the chosen root interpret a final
  ` (identifier)` as an emulator hint. Identifiers use ASCII letters, digits,
  hyphens and underscores. A plain folder needs no hint. Subfolders inherit
  the source hint and keep their names, including parentheses.
- Identical folder labels merge, so `Pocket` contains both `Homebrew` and
  `Sea Glass`. Files keep their physical paths and source hints. Treat hints
  as untrusted identifiers, never as paths to native code.
- Folders precede files. Both sort by name ignoring case, with numbers in
  numeric order. Files lose their extension and trailing parenthesized or
  bracketed tags. For matching titles, differing tags remain: `Moon Garden`
  and `Moon Garden (Demo)`. Source hints distinguish copies from different
  emulators. Use paths for identity, not labels or row numbers.
- Game titles move a trailing `, The`, `, A` or `, An` to the front, including
  before a ` - ` subtitle. For example, `Moon Garden, The - Winter (USA).gb`
  displays as **The Moon Garden - Winter**. Sorting and shoulder jumps ignore
  the leading article, so look under **M**.
- Put an optional `map.txt` in the root, a system or any subfolder. On each
  line write an exact child name (including extension or emulator suffix),
  one **tab**, then the label. For example, `Pocket (first)` followed by a
  tab and `01) Handheld` renames the folder without changing the `first`
  hint. A label beginning with a dot hides that child. Use UTF-8 up to 1 MiB
  and labels up to 1,024 bytes. Unreadable folder maps are ignored. Favorites
  and recent games use the game's own directory map. Collections use their
  [separate map](#collections). All three show the visible root alias as
  the system label; hiding a folder doesn't hide explicit paths in lists.
- Start a folder, game or collection name with digits, `)` and a space to
  control the order: `02) Zoo` sorts before `10) Arcade` but displays as
  **Zoo**. An alias replaces the entire name, including any ordering prefix.
  Apart from the prefix and suffixes to distinguish duplicates, aliases
  display verbatim. Numbering doesn't reorder a hand-ordered list.
- Discovery skips dot names, `__MACOSX`, `.disabled` suffixes, symlink entries
  and special files. It doesn't look inside directories to predict whether
  they'll be empty. Choose a trusted root; directory filtering isn't a sandbox.
- The caller chooses file extensions. The [launcher allowlist](../crates/retroflux-frontend/src/menu.rs)
  includes ZIP for per-game archives. An entire system in a ZIP will also
  appear as one file, not a browsable directory.
- In folder listings, an existing visible `.m3u` stands in for its discs
  when it names at least two distinct images and every entry is an exact
  filename of an eligible sibling in the same physical directory. Use UTF-8
  up to 1 MiB, one name per line; blank lines and `#` comments are ignored.
  Recognized image types are CHD, CUE, ISO, PBP and GDI, subject to the
  allowlist. A broken list, a path with directories or an unsupported entry
  hides nothing. No playlist is generated or changed. This only groups rows:
  it doesn't check core compatibility, validate image contents or change
  explicit lists of games.

## Use without the launcher

For navigation without the stock UI, use [retroflux-browser](../crates/retroflux-browser/src/lib.rs).
Supply a ROM root, a separate trusted local base for preferences, extensions
and listing options. It reads pages asynchronously, remembers the selected
entry and exposes favorites, history and artwork. The application supplies
labels, layout, controls and the decision to launch a game. For lower-level
discovery, use the following API instead.

[`retroflux-library`](../crates/retroflux-library/src/lib.rs) uses only the
Rust standard library. Read one level at a time, without a database, content
hashes, network services or writes to the collection:

```rust
use retroflux_library::{Entry, read_root};

let extensions = ["gb", "gbc", "zip"];
let entries = read_root("Roms", &extensions)?;
if let Some(Entry::Folder(folder)) = entries.first() {
    let children = folder.read(&extensions)?;
    // Each child is another Folder or a Game with its original path.
}
```

To map directories explicitly, construct a `Folder` with a display name and
one or more `Source { path, emulator }` values and call `Folder::read`.
Extensions are case-insensitive and omit the dot; pass `&[]` for folders only.
Reads are blocking and return an I/O error if any source fails. The launcher
runs one read at a time off the window thread. Back returns immediately and
discards late results. If a mount stalls, the next folder waits for that read
to finish; navigating elsewhere doesn't create more blocked workers. The host
owns navigation, caching, threading and which emulators it trusts.
