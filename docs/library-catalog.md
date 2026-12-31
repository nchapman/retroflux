# An ES-DE library with a SQLite working catalog

**Design decision, not a storage migration.** Keep the [ES-DE layout](library.md#library-layout)
as the portable library. No conversion wizard, second collection format,
private favorites list or periodic full XML export. Someone can add ROMs,
use an external scraper between sessions and return to ES-DE after a successful
flush. As with [today's writer](library.md#saving-library-changes), close
Retroflux before editing the library elsewhere.

Today the library reads and patches XML directly. The [storage sweep](library.md#contracts-and-verification)
is a flat, disposable experiment, not an importer. The executable
[catalog schema](../schemas/es-de/catalog.sql) specifies the proposed inventory,
gamelist projection and pending writes. It doesn't switch on SQLite in the player.

## Ownership lasts for the application session

Assume **Retroflux has exclusive use of the active library while it runs**.
This covers the ROM tree, gamelists, collections, playlists and media, not
the whole device. It's a usage contract, not a claim that the OS locks out
ES-DE, a file manager or a scraper. External changes belong between sessions.

- **Open:** Verify the roots and volume, resolve interrupted publications,
  then reconcile changes made while closed. Do this progressively by system,
  before trusting its old snapshot, not as a blocking full-library startup scan.
- **Run:** Route all changes through the shared library service. Advance its
  revisions and invalidate affected listings and media, including cached misses.
  No external file watcher, polling, repeated XML hashing on navigation or
  live merge. Starting a game, changing views or suspending and resuming with
  the same storage and ownership doesn't start a new session.
- **Close or switch libraries:** Stop admitting work for the old session,
  fence late worker results, drain accepted edits and flush dirty systems.
  Release ownership only after its writers have stopped. A successful flush
  while still running does not invite another writer.
- **Loss of continuity:** If storage disappears, ownership becomes uncertain
  or a read reveals unexpected changes, stop affected writes. Preserve pending
  work and use the open path again. A process restart is always a new session.

## One library, not two inventories

`retroflux-library` owns discovery, the working catalog and publication. Browser,
Clean, themed views, activity saves and the [metadata service](metadata-service.md)
use the same catalog, not host-specific mirrors. Hosts supply trusted roots and
lifecycle signals. No SQL, parsing, scanning or file replacement on the UI thread.

Use a private database per physical library. Bind it to the ROM and ES-DE roots
and verify the volume before resuming writes. A reused mount point is not proof
of identity. Don't silently start a new database over pending edits, discard an
unreadable journal or move unflushed work to a different card. Make pending,
failed and **portable** (flushed) states distinguishable to callers. Never treat
an ordinary copy of an open SQLite file as a backup.

A row is keyed by **system ID, system-relative path and kind**. Preserve case,
subdirectories and extension. Use exactly the scanner's physical spelling, not a
lowercased filename, display name, content hash, playlist position or database ID.
Only the scanner establishes presence. The accepted XML establishes membership
in that document. Local transactions change the working values, not those facts.

| Inventory | XML | Behavior |
| --- | --- | --- |
| Present | No entry or no file | Browse with filename fallback; resolve existing media and collections. Discovery alone never dirties XML. |
| Present | Matching kind | Apply metadata and visibility rules. A favorite, play or eligible lookup edits this same row. |
| Missing | Entry | Keep metadata, artwork and nominations. Don't list, launch, fetch or prune. Reattach on return. |
| Missing | No entry | No browse result. Don't cascade-delete unresolved collection lines or pending work. |
| Unknown or failed scan | Either | Not evidence of deletion. Retain the last complete snapshot; don't authorize access from stale rows. |

`entries.present` is nullable (not yet observed), `in_xml` describes the last
accepted document, and `systems.xml_state` distinguishes unread from confirmed
absence. An offline root, I/O error or malformed XML is **not** an empty list.
Fence reads on a valid current system snapshot; skip affected systems with a
warning rather than revealing hidden games. Respect ancestors, `noload.txt`,
flattening, supported extensions, playlist grouping and physical path checks
before returning results, even from search. Recheck before launch or acquisition.
A kind mismatch can't transfer folder metadata to a game. Treat a rename as
missing plus new unless identity has been explicitly resolved.

For example, dropping in `gb/sub/A.gb` creates a present game with `in_xml=0`.
Playing it commits `playcount`, `lastplayed` and the non-root parent timestamp
together. A later flush can add `./sub/A.gb` and `./sub` with the writer's
usual default `<name>` on new records, without writing every other discovered
game. Unfavoriting a game can remove its last meaningful XML field without
removing the physical game.

## XML to SQL contract

Audited against ES-DE [0b2897d][pin], the [library oracle](library.md#contracts-and-verification)
revision. `MetaData.cpp`, `GamelistFileParser.cpp`, `SystemData.cpp`, `FileData.cpp`,
`CollectionSystemsManager.cpp` and `INSTALL-DEV.md` also match the acquisition
reference [6cfa6f8][acquisition]. ES-DE supplies code and documentation, not an
XSD. Our [authoring profiles](xml-contracts.md) are intentionally stricter than
runtime reads. Don't reject a whole library for an unknown field.

### Document and path

- [ES-DE's reader and writer][parser] use one
  `ES-DE/gamelists/<system>/gamelist.xml`, with one `gameList` containing
  `game` and `folder` records. No required gamelist for a system. No legacy
  in-ROM shadow file. `<path>` identifies the record; it's not metadata.
- Write `./sub/A.gb` relative to the **system directory**. ES-DE also reads
  absolute paths. Match only inside that root. Retroflux additionally accepts
  bare relative spellings; don't emit them. Normalize separators and dot
  components for lookup, not by rewriting the source. Reject traversal, path
  aliases for writes, links and outside-root targets. `%ROMPATH%/gb/...` is a
  collection convention, not the gamelist spelling. See [path resolution][paths].
- `<alternativeEmulator><label>…</label></alternativeEmulator>` can be a sibling
  of `gameList` or its child. ES-DE prefers the sibling and normally creates it
  there. Preserve placement and raw label, even when unrecognized. Don't persist
  an internal invalid-label marker. `systems.alternative_emulator_label` is not
  the game's `altemulator`, a command or permission to launch anything.
- `gameList/launchOnOtherScreen` maps to `systems.launch_on_other_screen`.
  ES-DE defaults to true; Android interprets case-insensitive `false` as off
  and writes the false exception. Preserve it on all platforms. Don't conflate
  absence with explicit false, or this setting with per-game `screen`.
  Both system settings are read/preserve only in this design. Today's Rust
  display parser skips them; projecting them requires reading the envelope too.

### Field coverage

The [declarations and defaults][fields] give **17 shared fields, seven game-only
and one folder-only** (24 game, 18 folder, excluding `path`). Column names match
XML exactly. The table groups fields by meaning, not serialization order.

| Scope | XML children / `entries` columns | Default | Interpretation |
| --- | --- | --- | --- |
| Both | `name`, `desc` | empty | Fallback title is derived; description may be multiline. |
| Both | `rating` | `0` | Decimal 0–1 for display. Keep `0.80` as written. |
| Both | `releasedate` | `19700101T000000` | Date, possibly with time; don't convert through UTC. |
| Both | `developer`, `publisher`, `genre`, `players` | `unknown` | Strings, including player ranges such as `1-4`. |
| Both | `favorite`, `completed`, `kidgame`, `hidden`, `broken`, `nomultiscrape`, `hidemetadata` | `false` | Only literal `true` sets an entry flag. Folder `kidgame` is a badge in ES-DE. |
| Both | `controller` | empty | Controller identifier, not a host binding. |
| Both | `lastplayed` | `0` | Local `YYYYMMDDTHHMMSS` on write. Preserve folder activity separately. |
| Game | `sortname`, `collectionsortname` | empty | System sort override; custom collection override takes precedence there. |
| Game | `nogamecount` | `false` | Exclude from counts and collections, not physical discovery. |
| Game | `playcount`, `playtime` | `0` | Nonnegative plays and elapsed seconds. Validate before checked addition. |
| Game | `altemulator`, `screen` | empty | Command label and Android `primary` / `other` override. |
| Folder | `folderlink` | empty | A target **inside** the folder. Resolve through the same physical checks. |

Two differences from the [manual][manual] matter: `players` is `MD_STRING`,
not an integer, and `folderDecls` includes `kidgame`. ES-DE can also treat a
directory with a matching extension as a game. Retroflux doesn't launch those;
retain unmatched XML rather than reclassifying it. [Play metadata][play] can
update folders, including an ES-DE linked cursor. Preserve those records even
where Retroflux only authors the immediate non-root parent timestamp.

Store decoded field **text** in nullable columns, not a blob, a key/value table
or SQLite's lossy numeric casts. Missing/empty reads use the declared default;
`NULL` means no override. Keep non-default spellings, including leading zeros.
Use the library's typed conversions for filtering and arithmetic. Index candidate
sets, then apply eligibility, order and limits. Recent candidates require a
stored `playcount`, **not** a timestamp. Filter for a positive `u64` before
limiting; `007` qualifies even with no `lastplayed` (sort as `0`), unlike
`000` or malformed counts. Don't sort counts as strings or
assume a title index solves substring search. Add derived search keys only with
measured queries; never write them back as metadata.

The row isn't a lossless XML document. Read the first direct child for each
field, even if empty. The Rust listing uses the last matching record per kind.
**Never infer edit safety from that collapsed view.** Recheck the actual source
for duplicate targets, ambiguous fields, suppression and legacy media tags.
Patch supported fields only with the [sparse writer](../crates/retroflux-library/src/metadata/write.rs).
Preserve unrelated entries, attributes, comments, unknown elements, explicit
defaults on retained fields and extension data. Removing the last meaningful
field may remove a default-only record, never one with extra content to protect.
Refuse unsafe edits, including mixed markup that would be lost. Preserve stale
opposite-kind records alongside the new kind as the runtime does, even though
cross-kind path duplicates fail the strict XSD. Keep parser and verification limits.

## File freshness

Hash only files the library writes, not every file the OS lets us modify.
Use full BLAKE3 for gamelists we may patch, including the original bytes
before our first edit. Apply the same rule when adding collection writes.
For newly acquired artwork, hash during publication, not on every open.
The pending artwork description hash checks metadata, not image bytes.

For files we only reference (ROMs, CHDs, M3U playlists, existing media),
compare modification time and size on discovery. Don't open them for full
or sampled hashes, even on coarse-timestamp cards. A same-size replacement
with the same timestamp can escape detection; an explicit rescan must bypass
cached observations and refresh derived data without hashing the library.

## Refresh and publish

Use a per-system transition guard in the shared writer. `generation` tracks
changes of accepted base or publication state; `revision` tracks local edits.
Guard each transition in SQL, require one matching system row or roll back,
and discard crossed scans. Do not reuse the current global writer lock across
XML parsing, directory walks or artwork staging. Recheck eligibility and the
physical target under the publication guard before installation.

| Transition | Required | Change |
| --- | --- | --- |
| Scan, import or rebase | Same generation and local revision, no preparation | Apply complete results, advance generation. |
| Local edit | Current working snapshot and eligible target | Advance revision only; may append after a prepared prefix. |
| Prepare through *N* | Same generation and source, no preparation, unchanged prefix | Record output receipt, advance generation. |
| Acknowledge | Same prepared generation, prefix and verified durable output | Retire through *N*, clear receipt, advance generation. |

**While prepared, no refresh or second publisher can change the base**, even
in a live session. Otherwise a scan between rename and acknowledgement could
read count 5 as a new base and add the play that just took it from 4 to 5.
Exclusive access rules out competing applications, not stale work from our
own threads.

1. **Refresh on open.** Prioritize the selected system and visible
   folders. Enumerate changed directories, not just XML paths. A top-level
   timestamp cannot cover a nested change. Stage complete per-directory results
   before marking absences. Follow the [file freshness policy](#file-freshness);
   verify gamelist hashes on coarse or suspect volumes even if stamps match.
   Report bytes read separately from parsing. Apply changed
   XML, including removals and settings, without clearing discovery or marking
   imported fields dirty. Reconcile outstanding edits here, not on each save.
2. **Commit locally.** One serialized writer per library. In one transaction
   advance the system revision, update affected working rows and append matching
   `edits`. Record the previous logical value, not the display fallback. Use
   `set` for explicit activity, `add` for a checked positive decimal delta and
   `fill` for an eligible descriptive batch. Validate names, values, scope,
   revision and source on input and recovery; never execute field names as SQL.
   Commit foreground activity promptly. Batch ready acquisition work without
   waiting for a full batch. Notify readers after commit. No transaction spans
   HTTP, file staging or a UI wait. Enable foreign keys and `synchronous=EXTRA`
   on each connection; test both WAL and rollback journaling on supported
   local storage. Don't silently fall back to weaker durability.
3. **Coalesce per system.** On idle, a bounded dirty age, job checkpoints,
   explicit flush and orderly handoff, snapshot an immutable prefix through
   revision *N*. Work from the accepted file plus those operations, not the
   latest rows (they may already include *N+1*). No per-game XML rewrite loop.
   Reduce in revision order to **one patch per target**, in stable key order.
   For start then finish, compute both checked counters from the verified base
   (today's writer accepts only one increment per patch); supply final field
   values. Fold favorite toggles in order and combine shared parent timestamps.
   Bound outstanding work and apply backpressure to bulk jobs if storage fails.
4. **Prepare, replace, acknowledge.** While streaming the source to patch it,
   check its 32-byte BLAKE3 against `xml_hash` (or confirm expected absence).
   Stop on mismatch rather than trying a live merge. Verify and sync a
   same-directory temporary replacement. Durably record *N* and the expected
   output hash before rename, keeping the accepted base unchanged. Recheck
   session and generation, not a second full source read. Replace atomically
   and sync the directory, including newly created parent
   links. Only after successful durability barriers, acknowledge in one SQL
   transaction: install the verified output projection, stamps and membership,
   replay the remaining suffix onto it, retire the prefix and clear preparation.
   For a verified no-op retire directly against the unchanged base. A directory
   sync failure after rename means **visible, durability unconfirmed**. Keep the
   receipt, unlike today's log-only directory sync. On SQL acknowledgement error,
   reread durable state before retrying. Never repeat an increment on error.

### Recovery and between-session changes

On open **resolve a prepared publication before importing external changes**:

| Observed destination | Action |
| --- | --- |
| Expected output | Finish durability checks and acknowledge *N* without applying deltas again. |
| Original base (including verified absence) | Retry that exact prefix and verify its hash only with uninterrupted exclusion or proof rename never ran. Otherwise require reconciliation: another writer could have restored the original bytes or removed the new file. |
| Neither, unreadable or wrong volume | Keep both evidence and pending work. Block and report; the file could have been edited *after* a successful rename. |

With no preparation outstanding, a changed document and pending local edits
can coexist after an unclean exit. Reapply pending operations in order to the
new base. Keep unrelated external changes. Combine deltas only against valid
counters; keep the later valid play timestamp. Recheck each acquisition group;
retire a superseded fill and its artwork receipt together with the rebase.
For a divergent explicit edit, deletion or ambiguous target, leave the accepted
base and journal unchanged, stop publication for that system and report the
conflict. Never resolve by replacing the entire document.

This extends the dirty-until-rename rule in [RetroArch's playlist writer][ra]
with a durable receipt. Test filesystem and SQLite durability on each storage
backend; exclude unsupported ones from durable publication. Neither reacquiring
a lease nor two hashes prove exclusive access across a crash. If the existing
two-second shutdown budget expires, report outstanding work, preserve the
journal and resume recovery next session. Only a completed flush authorizes a
portable handoff or rebuild after closing. Private job state is separate.

### Artwork across delayed publication

Commit `pending_art` with the game's fill group (system, path, revision),
normalized description hash excluding activity, and bounded provider path.
While `fill_revision > published_through`, don't discard the receipt against
old XML and don't install art that would disqualify its own fill. Flush before
receipt capacity stalls progress. After acknowledgement, resume only authorized
work and recheck the provider path, description, ancestors and existing media.
Never derive a destination from the receipt. Stage outside the writer lock,
revalidate before no-clobber publication and retire completed receipts in
batches. An existing image after interruption satisfies the request without
overwrite. An invalidated description cancels it. This is private recovery
state, not a new media format.

## Related files and acceptance gate

- [Custom collections][lists] remain `ES-DE/collections/custom-*.cfg`, one
  `%ROMPATH%/system/path` per new line. Preserve accepted absolute paths under
  the ROM root and missing nominations on edits.
  Index membership separately from display order; favorites and recents come
  from game metadata. M3U is one launch target, not a custom collection.
- [Media][media] remain ordinary files in the default `downloaded_media`
  layout (ES-DE also allows a configured root), resolved by system,
  subdirectory, stem and media kind. Never turn a missing XML entry into
  permission to overwrite an image. Invalidate hits and misses on replacement.
  Keep receipt recovery, eligibility, no-clobber and bounded batching. Media,
  playlist and collection indexes are rebuildable; this DDL doesn't implement
  them or change their formats. System definitions, capabilities and theme XML
  are [separate contracts](xml-contracts.md), not game columns.
- Run `mise run xml:check` with `ESDE` set to a checkout containing the pin.
  This checks vocabulary, defaults, scope and SQL storage, not synchronization.
  Before adoption, compare the actual reader and writer with `library:oracle`,
  and rebuild from published files. Test mixed and empty systems, orphaned
  entries, missing roots, edits between sessions, hidden ancestors, interrupted scans,
  full disks, failures of each sync and SQL acknowledgement, stale refresh,
  crashes on either side of rename, external restoration and pending artwork.
  Combine start, finish, favorite and shared parent updates with another play
  during publication. Assert no lost or doubled activity. Exercise both menus,
  local-only use, shutdown and reopen. Verify that ordinary resume doesn't
  rescan unchanged storage and that old workers cannot write after a root switch.
- On desktop and the stock Brick SD card, compare the complete path to today's
  buffered writer. Include cold and warm discovery, first usable page, single
  system refresh, foreground save tail latency during bulk work, search, realistic
  artwork, peak memory and disk use, bytes read/written, transactions, checkpoints
  and **time to portable flush and close**, not just time to local commit.

[pin]: https://gitlab.com/es-de/emulationstation-de/-/tree/0b2897d7d266607cf239138e0a374a4f69a814ed
[acquisition]: https://gitlab.com/es-de/emulationstation-de/-/tree/6cfa6f8d830fe913e30112e9041d62bb185d4741
[parser]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-app/src/GamelistFileParser.cpp#L179-L540
[fields]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-app/src/MetaData.cpp#L20-L150
[paths]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-core/src/utils/FileSystemUtil.cpp#L679-L720
[manual]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/INSTALL-DEV.md#L2187-L2315
[play]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-app/src/FileData.cpp#L139-L166
[lists]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-app/src/CollectionSystemsManager.cpp#L150-L210
[media]: https://gitlab.com/es-de/emulationstation-de/-/blob/0b2897d7d266607cf239138e0a374a4f69a814ed/es-app/src/FileData.cpp#L309-L485
[ra]: https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/playlist.c#L3054-L3088
