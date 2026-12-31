# Library database design

**SQLite owns the active library. ES-DE is the portable representation.**
Design the tables around facts Retroflux needs to maintain, not the shape of a
`<game>` element. Design indexes around the [windows the menus request](library-catalog.md#target-virtual-lists-backed-by-sqlite).
A new field or view shouldn't require an XML extension. A new XML spelling
shouldn't require a database migration.

This is the **target**, not a deployed migration. The player still uses the
[direct reader and writer](library.md). The opt-in [v1 schema](../schemas/es-de/catalog.sql)
is an inventory, metadata projection and publication journal. The
[viewport experiment](library-catalog.md#how-fast-is-a-sqlite-only-viewport)
adds one disposable order table, not a production schema.

## Review of v1

- **Keep the identity and recovery rules.** `(system, path, kind)` distinguishes
  a stale folder record from a game now at that path. The partial unique index
  permits only one present kind. Presence, XML membership and a pending edit
  are independent. The journal and artwork receipts survive different events;
  an image can still be pending after its text edit has been published.
- **Don't use `present` as a browse index.** The [scanner](../crates/retroflux-library/src/edits/working/inventory.rs)
  records observations of visited directories, not a complete, eligible tree.
  There's no parent lookup, record of scan coverage, playlist grouping or
  custom membership. The [folder reader](../crates/retroflux-library/src/discovery.rs)
  still walks directories. Neither `favorites` nor `recent` proves visibility.
- **Decouple metadata from the XML vocabulary.** The [projection](../crates/retroflux-library/src/metadata/projection.rs)
  generates SQL identifiers from the XML field list. It loads all populated
  records for a system and rewrites all fields even for one counter. The wide
  row isn't inherently unnormalized: one description belongs to one entry.
  The problems are coupling, unrelated writes and converting text to answer
  questions such as “has this game been played?”
- **Tighten two persisted invariants.** `edits.before_value` allows NULL but
  [replay](../crates/retroflux-library/src/edits/working/journal.rs) requires text,
  even for a default. The [runtime-created `binding`](../crates/retroflux-library/src/edits/working.rs)
  allows multiple rows and NULL roots; open reads one row. Both states pass
  SQLite integrity and foreign key checks. Require a non-null prior value and
  one binding with non-null identities (fixed primary key, check presence at
  open). Verify these in the [schema fixtures](../tools/library-oracle/test_catalog.py)
  and recovery tests. Do not guess missing values during upgrade.

## What belongs together

These are logical relations, not final DDL. Keep small one-to-one facts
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
- Preserve the full unsigned counter domain. For example, use eight-byte
  big-endian keys for numeric order if needed; SQLite signed integers don't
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

## Before changing the on-disk version

Migrate under exclusive ownership. Verify binding and recover prepared output
with the version that wrote it. Preserve pending edits, receipts and revision
relationships transactionally or stop with the old state intact. Never treat
an unknown version as a disposable cache. Rebuild derived indexes separately.

Test old → new → flush → fresh import against the direct reader. Compare
identity, order, visibility, activity, membership and retained extensions, not
row IDs. Include mixed kinds, missing ROMs, malformed values, concurrent edits
during export and interrupted upgrades. Move the field-coverage tests to the
adapter so they check round trips, not equality of SQL and XML column names.
See the [full adoption gate](library-catalog.md#related-files-and-acceptance-gate).
