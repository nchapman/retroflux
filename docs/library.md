# Browse a game library

```sh
mise run ui -- "/path/to/Roms"
```

Point the [launcher example](ui.md) at a directory of systems, a single
folder of games or a mounted share. With no argument it still runs the
self-contained demo. Open a folder to browse it, or a file to see its original
filename and emulator hint. **Browsing doesn't launch a game, inspect its
contents or load a core.** Back returns to the same selection and scroll
position. The example keeps parent listings in memory; reopen a child to
rescan it. An empty folder offers Refresh, and a failed read offers Retry.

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
  as untrusted identifiers, never as instructions to load native code.
- Folders precede files. Both sort by name ignoring case, with numbers in
  numeric order. Files lose their extension and trailing parenthesized or
  bracketed tags. For matching titles, differing tags remain: `Moon Garden`
  and `Moon Garden (Demo)`. Source hints distinguish copies from different
  emulators. Use paths for identity, not labels or row numbers.
- Discovery skips dot names, `__MACOSX`, `.disabled` suffixes, symlink entries
  and special files. It doesn't look inside directories to predict whether
  they'll be empty. Choose a trusted root; directory filtering isn't a sandbox.
- The caller chooses file extensions. The [example allowlist](../crates/retroflux-ui/examples/launcher/menu/browser.rs)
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
Reads are blocking and return an I/O error if any source fails. The example
runs one read at a time off the window thread. Back returns immediately and
discards late results. If a mount stalls, the next folder waits for that read
to finish; navigating elsewhere doesn't create more blocked workers. The host
owns navigation, caching, threading and which emulators it trusts.
