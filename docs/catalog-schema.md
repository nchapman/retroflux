# Library database design

**SQLite owns the active library. ES-DE is the portable representation.**
Design the tables around facts Retroflux needs to maintain, not the shape of a
`<game>` element. Design indexes around the [windows the menus request](library-catalog.md#target-virtual-lists-backed-by-sqlite).
A new field or view shouldn't require an XML extension. A new XML spelling
shouldn't require a database migration.

The [working catalog](library-catalog.md) uses the [v2 relations](../schemas/es-de/catalog.sql)
plus the [v3 browse index](../schemas/es-de/browse.sql). The [player](library.md#saving-library-changes)
uses a persistent database on Windows and Unix. `Catalog::new` uses the same
schema and edit journal in memory.

## What changed in v3

The [All Games worker](library-catalog.md#use-the-virtual-all-games-worker)
reads cards from SQLite only. The index stores one derived key per eligible
entry: uppercase sort title, then physical directory and relative path
components separated by NUL. This matches Rust path ordering even when one
directory name is a prefix of another. The physical directory spelling can
differ from the canonical system ID.

[Blocks](../crates/retroflux-library/src/edits/working/browse/blocks.rs)
store a lower bound and size, not an absolute position. On open, accumulate
the sizes to get ranks. A jump binary-searches these anchors, skips at most
255 keys locally, then joins just the requested window. The reverse lookup
counts from the same anchor. Insertions, removals and title changes rebuild
the affected blocks, splitting large ones and combining small neighbors.
No shifting of the remaining library is required.

## What changed in v2

- **Inventory and identity.** The [v1 fixture](../crates/retroflux-library/src/edits/working/migration/v1.sql)
  used long path keys throughout. V2 uses local entry IDs for joins but keeps
  the portable identity and the one-present-kind constraint. A stale folder
  record cannot supply metadata to a game now at that path.
- **Typed, sparse data.** The [adapter](../crates/retroflux-library/src/metadata/projection.rs)
  maps XML names to columns explicitly. Metadata and activity are optional
  one-to-one rows, not another copy of every ROM. A play or favorite edit
  doesn't rewrite a description. Publishing a newly created or removed XML
  record can also change its stored name.
- **Relationships.** The [scanner](../crates/retroflux-library/src/edits/working/inventory.rs)
  records parent IDs, directory observations, flattening and playlist grouping.
  [Custom lists](../crates/retroflux-library/src/edits/working/memberships.rs)
  separate nominations from resolved, visible games. A missing ROM in a
  collection doesn't establish presence or gamelist membership.
- **Integrity.** V1 allowed NULL prior values that journal replay couldn't
  read, and multiple or incomplete library bindings. V2 requires a prior
  value even for a default, enforces a singleton binding with non-null roots
  and verifies it on open. Artwork receipts can outlive their published edits.

**Limits:** observations still come from successful file reads. Enumerating
custom lists records names; reading one reconciles its nominations. A playlist
edge describes grouping under the observed listing's filters. Directory rows
are not a certificate that all descendants or all filters were scanned. The
[folder reader](../crates/retroflux-library/src/discovery.rs) still walks
directories. Don't use these rows alone as visibility or launch authority.
The separate All Games maintenance pass uses the same eligibility checks
as physical browsing rather than inferring visibility from these rows.

## What belongs together

These are logical relations. V2 keeps the gamelist cursor on `systems` and
accepted membership on `entries`. Keep small one-to-one facts
together when they are read and written together. Split large, sparse or
independently updated data.

| Relation | Key and ownership |
| --- | --- |
| Library binding | One row per private database. Bind the ROM, data and state roots; never use a mount point alone as identity. |
| Systems | One per exact system directory. Keep the trusted registry separate from discovered directories. Store system-wide facts such as flattening once. |
| Entries | Local integer `entry_id`, unique `(system, relative_path, kind)`. Keep presence and the one-present-kind constraint. An absent entry can still own metadata. |
| Directory observations | System root or folder, last complete scan and exclusion state. Index immediate children by parent. A nested physical entry must have a folder parent in the same system matching its path. |
| Metadata | Optional row per entry for authored title, description, rating, release date, credits, category, players and flags. Scope game sort and launch overrides to games, folder links to folders. Keep long descriptions off the list read path. |
| Activity | Optional row keyed by entry. Own favorite and local last-played time here, and plays and elapsed seconds for games only. No second writable Favorites or Recent list. |
| Custom collections | One row per list and a membership relation unique on `(collection_id, game_id)`. A valid nomination may reference a missing game. Don't copy titles or activity into membership. |
| Playlist membership | Pairs of playlist and covered disc entries. Derive from validated eligible siblings. One disc can be covered by several playlists. Grouping changes display, not physical identity. |
| Gamelist state | One row per system: accepted file identity, document settings, publication cursor and optional prepared receipt. Track accepted document membership by entry, not by the presence of non-default metadata. |
| Pending edits | Unique `(system, revision, entry_id, field)`. One revision can update several entries. Record the previous logical value and a validated operation and operand. |
| Pending artwork | At most one receipt per game, including its fill revision. Reference the game, not an edit that will be retired before installation. |

Use foreign keys for ownership. Check target kinds and keep parents, playlist
members and journal targets within their system. For example, reference a
unique `(system, entry_id)` pair to prevent a valid game ID from being
journaled against another system's gamelist. Custom collections can span
systems.

Don't cascade a scan omission into lost curation or pending work. A parent
inferred from an XML path is not proof of a directory. Track completeness at the scope actually scanned;
a filtered view, skipped subtree or failed listing cannot establish absence.
Never collapse distinct physical names through lossy text conversion.

Use local IDs to keep secondary indexes and joins small. Never export them,
reuse them as durable selection across rebuilds, or infer a rename from a
matching title. A parent pointer is a deliberate shortcut: derive it from the
validated path in the same transaction, not from a second editable hierarchy.
An unresolved collection line must survive reconciliation even when there is
no eligible game to show. Keep unrecognized lines in the portable document.

Keep developer, publisher, genre and player ranges as supplied text. They
aren't authoritative entity IDs or even reliably delimited lists. Don't
invent studio tables, split strings on punctuation or deduplicate games by
title. Introduce a relationship when there are independent entities to relate,
as with collections. Don't use a generic field/value store for live metadata.

### Value rules

- Use checked 0/1 flags and a finite, bounded display rating. Keep an absent
  override distinct from a computed fallback. Never persist a display title
  as an authored name just because the UI needed a label.
- Preserve the full unsigned counter domain. V2 uses fixed eight-byte
  big-endian blobs for numeric order; SQLite signed integers don't
  cover `u64`. Parse and add with checked library arithmetic. `007` counts as
  played; malformed input doesn't authorize an increment from zero.
- Keep local timestamps and release dates independent of host time zones.
  Match [existing comparisons](../crates/retroflux-library/src/collections.rs),
  including missing last-played time and path ties. Retain exceptional source
  spellings where observable by themes, eligibility or replay. Invalidate
  them on replacement of that field; they are not a second editable value.
  Untouched markup stays in the source document.

## Read paths and deliberate duplication

Publish eligible rows and their order together. Keep a list's length, selection
lookup and windows on the same revision. A multi-system list must account for
changes in any contributing system, membership or filter. A publication counter
alone isn't a list revision. Reject stale worker replies; don't hold a read
transaction open while the player thinks.

| Request | Access path to measure |
| --- | --- |
| Systems and folders | Ready systems and counts; seek by parent, folders first, display sort key, path. Flattening changes the view, not parentage. |
| All Games and Favorites | Eligible games ordered by effective sort title and path; a partial favorite index only if it earns its write cost. |
| Recent | Eligible games with positive plays, descending last-played key then path. Apply the limit **after** eligibility. |
| Custom list | Join nominations by game ID, using `collectionsortname` before the normal game sort key. Preserve missing nominations outside the visible count. |
| Search | Match the requested fields and eligible scope, then page in stable order. Test prefix and substring queries separately before maintaining another index. |
| Selected game | Fetch details by ID. Resolve actual artwork separately; neither a description nor an image is needed to count or seek rows. |

`present`, visible in a folder, counted in a collection and safe to launch
are different predicates. Preserve ancestor exclusions, format policy,
`nogamecount` and [view-specific playlist handling](../crates/retroflux-library/src/playlists.rs).
Compute Unicode sort keys and path ties with the library's ordering rules.
A title index alone doesn't solve substring search or jumping to row 90,000.

Keep derived keys and counts disposable. Rebuild them from committed SQLite
facts and the active policy, not by opening XML in response to a query.
For common orders, compare indexed next/previous seeks plus sparse position
anchors against a compact position-to-ID map. Don't duplicate card text in
every order. Bound work on distant jumps **and** on insertions near the front.
Measure rows visited, not just rows returned. A favorite toggle should update
one activity row, the journal and affected views, not rewrite descriptions or
renumber All Games. Benchmark the [read and write costs](library-catalog.md#why-warm-browsing-still-costs-more)
on the Brick before adding indexes or materialized orders.

## Export without an XML-shaped database

Give the ES-DE adapter one [field mapping](library-catalog.md#xml-to-sql-contract)
for import, export and verification: kind, logical field, XML name, default,
parser and formatter. A system export yields the envelope once, then one
record per relevant entry in stable path/kind order. Join only one-to-one
facts. Never join collection or disc memberships into that stream: a game in
three lists is still one `<game>`. Collections remain `.cfg` files, images
remain files, and private indexes and receipts have no portable fields.

For normal handoff, reduce **only the unpublished prefix** against the accepted
document. Use the portable key to emit `./sub/A.gb` under system `gb`, format
`activity.favorite` as `<favorite>true</favorite>` or a default reset, and
map elapsed seconds to `playtime`. Never emit a fallback sort key, parent ID
or scan flag. For example, starting a ROM with no XML can add a game and update
its parent without exporting every other ROM. A later favorite toggle may
already be visible in SQLite but must not leak into that earlier export.
Patch only authored fields, preserving comments, unknown elements, explicit
defaults and untouched spellings. Reject ambiguous targets. A fresh export
can reconstruct known fields, not unknown source markup. A current-row dump
cannot replace [prepare, sync, acknowledge and suffix replay](library-catalog.md#refresh-and-publish).

## Upgrade a working database

[Migration](../crates/retroflux-library/src/edits/working/migration.rs) runs
under the private lock. Opening v2 adds empty browse tables without changing
entry IDs or pending work. No order is published until the first explicit
index pass. Opening v1 also performs the v2 conversion. It checks ownership and pending
references, translates the old text projection, remaps edits and artwork
receipts, validates journal chains and commits the new schema and version
together. No XML rewrite or ROM crawl is needed. Allow space for both sets
of tables during migration. Parent and directory observations populate on
subsequent scans.

**If v1 has a prepared publication, finish recovery with the v1 writer
first.** The upgrade refuses to guess whether a staged replacement reached
disk. An invalid binding, invalid pending work or migration error leaves
the old version in place. Keep the private state; don't delete it to bypass
an error. Older writers don't understand v3.

### Rules for future versions

Migrate under exclusive ownership. Verify binding and recover prepared output
with the version that wrote it. Preserve pending edits, receipts and revision
relationships transactionally or stop with the old state intact. Never treat
an unknown version as a disposable cache. Rebuild derived indexes separately.

Test old → new → flush → fresh import against the published files. Compare
identity, order, visibility, activity, membership and retained extensions, not
row IDs. Include mixed kinds, missing ROMs, malformed values, concurrent edits
during export and interrupted upgrades. Keep [field-coverage tests](../crates/retroflux-library/src/metadata/projection/tests.rs)
at the adapter so they check round trips, not equality of SQL and XML column names.
See the [full adoption gate](library-catalog.md#related-files-and-acceptance-gate).
