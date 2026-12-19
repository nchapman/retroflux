# Browse a game library

```sh
mise run ui -- "/path/to/Roms"
```

Point the [launcher](ui.md) at a directory of systems, a single
folder of games or a mounted share. With no argument it still runs the
self-contained demo. Open a folder to browse it, or a file to see its original
filename and emulator hint. **Browsing doesn't launch a game, inspect its
contents or load a core.** Back returns to the same selection and scroll
position. The launcher keeps parent listings in memory; reopen a child to
rescan it. An empty folder offers Refresh, and a failed read offers Retry.

On restart the launcher reopens the last folder and highlights the last
selection, without starting a game. It matches opaque IDs from a local
`.retroflux/library-*.txt` file against discovered entries. A missing folder
stops restoration at its parent. Delete the file to forget this position.

## Favorites

Highlight a game and press **Y** to add or remove its star. **Favorites**
appears at the top of the library after the first star. It lists games by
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
validation.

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

Try it on Linux with the repository's Pulse test core and a one-byte file:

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
  the leading article, so look under **M**. Explicit aliases display verbatim.
- Discovery skips dot names, `__MACOSX`, `.disabled` suffixes, symlink entries
  and special files. It doesn't look inside directories to predict whether
  they'll be empty. Choose a trusted root; directory filtering isn't a sandbox.
- The caller chooses file extensions. The [launcher allowlist](../apps/retroflux/src/launcher/menu/browser.rs)
  includes ZIP for per-game archives. An entire system in a ZIP will also
  appear as one file, not a browsable directory. Disc images and playlists
  appear separately. A listing is not a compatibility check.

## Use without the launcher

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
