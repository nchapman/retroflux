# SQLite browsing and ES-DE interchange

**Portable layout unchanged.** Keep the [ES-DE layout](library.md#library-layout)
as the portable library. No conversion wizard, second collection format,
private favorites list or periodic full XML export. Someone can add ROMs,
use an external scraper between sessions and return to ES-DE after a successful
flush. [Close Retroflux](library.md#saving-library-changes) before editing
the library elsewhere.

SQLite is bundled in every build. **ES-DE gamelists are for interchange,
not a catalog backend.** The Windows and Unix player defaults to a private,
persistent working catalog. It uses the [v2 relations](../schemas/es-de/catalog.sql)
for inventory, gamelist projection and pending writes. Version 3 adds a
persistent [All Games index](../schemas/es-de/browse.sql) and a browser worker.

See the [database design](catalog-schema.md) for how v2 separates activity,
metadata, relationships and publication. [Opening a v1 database](catalog-schema.md#upgrade-a-working-database)
upgrades it transactionally unless recovery is needed first. The field table below describes the
**ES-DE adapter**, not a required list of database columns.

## Target: virtual lists backed by SQLite

**SQLite is the source of truth for browsing.** Design it for the questions
on screen, not as a transcription of `gamelist.xml`. Filesystem discovery,
XML and collection import publish complete revisions. They don't run as a
side effect of scrolling, opening a folder, changing sort or pressing Back.
The physical files still matter at import, launch, media read and export.
The [virtual All Games reader](#use-the-virtual-all-games-worker) implements
this boundary. [Clean](../crates/retroflux-frontend/src/menu/browser_view.rs)
and [themed views](../crates/retroflux-frontend/src/menu/theme/data.rs) now
share an [indexed browser](#browse-the-index-in-either-menu). Windowing
bounds what crosses to the UI, not the storage cost of every view. The
following goals also apply to the remaining discovery and ordering work:

- A list has an order, revision, length and selected identity. The layout
  requests a range, not every `Game`. Give it titles and card fields first;
  fetch the selected details and visible artwork separately. A theme survey
  should read counts from the catalog, not walk the ROM tree.
- Keep a small window either side of the viewport. Reuse overlapping rows,
  prefetch on the worker before crossing an edge and discard obsolete replies
  after a jump. A frame must never wait for a query. On Back, restore by
  identity and viewport, not by retaining every parent list in memory.
- Support jumps as well as sequential scrolling. Seek directly to the target;
  don't walk from row zero with a deep `OFFSET`. Use a stable tiebreaker for
  equal titles. A position is meaningful only within one ordered revision;
  never launch a different game that moved into a stale position.
- Update changed cards in place. Requery membership or order only when an
  edit affects that view. Don't rewrite every position after a favorite toggle
  or keep a separate copy of the library for every possible filter.

[RetroArch Ozone at 4e43908](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/menu/drivers/ozone.c#L5902-L5944)
likewise captures just visible rows for transitions. Extending that idea to
storage is a Retroflux choice, not a libretro requirement.

## Try it on a disposable library

Run `mise run library:catalog -- 1000` for two synthetic systems, one without
XML, one partially curated. It verifies edits with an independent XML reader
after closing the database, then reopens, changes one system externally and
reattaches a missing game. `mise run library:check` includes the catalog tests.

For short-lived tools, `Catalog::new` opens SQLite lazily in memory with the
same schema and edit journal. Edits export synchronously. Successful XML
replacement commits the edit; the caller gets the verified result without a
second read that could fail and invite a duplicate increment. A failed export
discards the in-memory snapshot rather than replaying unexported edits later.
The batch metadata API stages private image receipts after XML verification
and rolls them back on failure. After a crash, recovery checks them against
the description on disk.

For a persistent session, call `Catalog::open_working` on a worker with
existing, disjoint ROM, ES-DE and dedicated private state directories.
Use **clones of that catalog** for browsing, activity and metadata. SQLite
uses WAL and `synchronous=EXTRA`. A private lock guards the database; it
cannot exclude other applications editing the portable files.

- A successful edit means a **local** commit. `publication_pending()` reports
  outstanding XML. `checkpoint()` exports a prefix; concurrent activity may
  append a suffix. Stop producers, call `flush_working()`, check its result,
  then drop all clones before handoff. Drop alone does **not** promise a flush.
  Keep the state on any error. An ambiguous prepared file needs manual
  reconciliation; there is no automatic discard or force-overwrite.
- Use the batch metadata API for artwork. The one-shot `enrich` API accepts
  text only with deferred publication. The coordinator checkpoints on startup and
  orderly exit. It groups background fills until idle, suspension, 64 saved
  games or a one-second deadline, checked between operations even if a
  provider stalls. A foreground fill triggers publication without waiting
  for another batch. Neither artwork dispatch nor text-only completion
  precedes acknowledgement. The caller still owns final handoff, including
  activity.
- [Managed sessions](../crates/retroflux-browser/src/session.rs) start on
  the first poll. The opener checks the physical directory identities and
  recovers pending changes before root discovery. Activity commits start a
  500 ms publication batch independent of metadata. Library switches drain
  the previous session on a worker. Normal application shutdown drains even
  unpolled edits and flushes with a two-second handoff budget. A timeout
  is a failure, not permission to move the card. A lock, recovery or binding
  error stops opening; don't delete the database to clear it. Remounts
  that change directory identities can require manual recovery. Power-loss
  and cross-remount durability have not been verified on every device.

### Browse the index in either menu

The shared `Menu::catalog` path uses `Browser::managed` by default on
Windows and Unix. If private storage is unavailable, the managed session can
browse with a read-only in-memory catalog, not a second writer.
The first library-wide view or All Games survey reconciles the index.
If a complete index can't be built, the worker can still assemble a partial
report from readable systems. Close via `Application::shutdown` or, for a
standalone menu, `Menu::shutdown` off the UI thread.

- All Games uses the sparse title index. Favorites, Recent, temporary
  filters, searches and alternate sorts use [`AllGamesView::query`](../crates/retroflux-library/src/edits/working/browse/query.rs)
  with a `GameScope` and `GameOrder`. The active reader builds a temporary
  rank-to-ID table proportional to matching entries. Search streams display
  titles for Unicode case conversion. Recent applies its limit **before**
  filtering or sorting. Grouping discs under a playlist in All Games does
  not redirect activity: Favorites and Recent keep the nominated disc when
  it is still present and visible.
- Reads are revision-checked. To keep a live list stationary during automatic
  downloads, the browser calls [`refresh_descriptions`](../crates/retroflux-library/src/edits/working/browse/live.rs).
  It advances card data, **not** positions. Derived queries keep their private
  ranks; the sparse title order remembers only the original keys of moved
  games. Search rechecks membership in the same read transaction, even for
  catalog edits whose notifications haven't arrived. A changed result set,
  structural edit or gap in the log requires a new order. The shared log holds
  at most 1,024 revisions and 4,096 changed entries, and each sparse reader
  can retain at most 4,096 original keys. On fallback the browser restores by
  physical identity. If a title edit removes a search match, focus can advance,
  but an open Actions menu cannot follow it to another game.
- Systems, folders, collection menus, playlists and partial reports keep
  [one ordered discovery snapshot](../crates/retroflux-browser/src/indexed/view.rs)
  on the worker. Up to 64 rows (256 for a partial report) fit in a resident
  page. Larger parents keep only the selected breadcrumb on the UI and are
  rediscovered on Back. This still costs a full read on open or refresh,
  not on each scroll. The read-only fallback and `Browser::new` still use
  resident lists.

For **caller-owned** sessions use the same
[policy](../crates/retroflux-frontend/src/environment/catalog.rs) for index
maintenance and [menu construction](../crates/retroflux-frontend/src/menu.rs):

1. On a worker, open a working catalog and call
   `catalog.index_all_games(policy.extensions())`.
2. Pass `Menu::indexed(catalog.clone(), storage, &policy)?` to the ordinary
   layout, navigation and polling loop. Keep the owner for publication.
   Clean, grid, text list and wrapped carousel use the same logical offsets.
3. Maintain the index explicitly. Retry reopens the published view, not the
   ROM tree. A missing or incompatible index fails closed. Use the shutdown
   and flush protocol above; this API does not own the host lifecycle.

For a UI-independent embedder, use
[`Browser::indexed`](../crates/retroflux-browser/src/indexed.rs).
`Listing::count()` includes nonresident rows. Draw `Listing::get(index)`
when present, otherwise an inert placeholder. Report visible logical indices
with `request_rows` after layout, including wrapped tiles. Each call replaces
the previous viewport; pass an empty slice to withdraw it. A pending fill
will reconcile the latest rows without a second layout. Moving the cursor
clears the old viewport, not the selection's navigation halo.

On the owner thread, call `Browser::drain_updates` at startup, after input
and on each [wake](architecture.md#application-tasks-and-wakes). A
`set_waker` callback should only notify the owner, never poll the browser
itself. With or without a callback, honor `history_deadline()` and
`metadata_deadline()` and poll periodically while `needs_tick()` is true.
Don't use `loading()` alone: a save can finish after the page is ready.

In the `drain_updates` callback, inspect `metadata_changes()` as soon as
you receive `Update::Metadata`; the next event can replace the paths.
`Update::Rows` fills gaps without changing offsets. `Update::Listing`
can change identities: discard old targets. A missing row cannot be opened;
the host must still validate the actual file and authorize launch.

The worker resolves cards to full games for visible rows and a halo of up to
16 on each side, so previews, media, actions and metadata use ordinary game
snapshots. This costs more than the card-only measurements below. In-session
restoration seeks by system and path. Cold history restoration streams paths
once to match the existing opaque key without saving filenames. Title jumps
scan initials from the cursor, not full game records. Theme counts use SQL;
explicit media overrides can still probe files across the collection.

Run a synthetic 2,000-game input-to-settled-layout probe (includes worker
delivery and local history, excludes index construction and rasterization):

```sh
cargo run --locked --release -p retroflux-frontend --no-default-features --example theme_bench -- --indexed --clean
```

Replace `--indexed` with `--managed` to include startup and the first
All Games reconciliation in separate timings. Replace `--clean` with a
trusted theme directory to exercise its primary. The probe parks between
notifications and deadlines rather than spinning while a worker is busy.
It counts callbacks separately from owner turns: notifications can coalesce,
and a timer can wake the owner without a callback. The two-second idle
window includes the deferred cursor save. Active owner wall time excludes
parking; Linux process CPU ticks include workers when `/proc` is available.

After idle the probe forces 500 unchanged updates, then 500 layouts. The
[allocation counters](../crates/retroflux-frontend/examples/theme_bench/heap.rs)
include concurrent Rust workers, not native allocations or allocator overhead.
Net bytes are the signed change in requested storage over the loop, not
peak RSS or a leak detector. Freeing a pre-existing allocation counts
negatively; a new allocation freed later counts positively. Counters are
off during navigation. Use the same probe on both revisions.

On a fresh 2,000-game library on the Brick's synchronous FAT SD card,
`--managed` at 640×480 measured the following (milliseconds, no artwork).
Root includes private database creation. First All Games includes discovery,
index construction and the first viewport. The two columns on the right
measure 100 inputs each, not rendering or display latency.

| Menu | Root | First All Games | Scroll median / p95 | Jump median / p95 |
|---|---:|---:|---:|---:|
| Clean | 317 | 924 | 0.79 / 3.17 | 4.32 / 5.47 |
| Four-column grid | 344 | 804 | 2.24 / 3.78 | 3.66 / 4.93 |

The wake-driven probe on the same mount, two fresh runs per menu (ms):

| Menu | Root | First All Games | Scroll median / p95 | Jump median / p95 |
|---|---:|---:|---:|---:|
| Clean | 323 | 910 | 0.92 / 2.92 | 4.14 / 5.78 |
| Clean repeat | 287 | 855 | 1.08 / 3.46 | 4.47 / 6.43 |
| Four-column grid | 314 | 836 | 1.93 / 3.51 | 3.01 / 3.77 |
| Grid repeat | 309 | 787 | 2.10 / 3.64 | 3.17 / 4.68 |

At `09f8cfc` the busy-polling probe measured 0.84–0.85 ms median Clean
scroll and 2.18–2.72 ms grid scroll. Parking trades some Clean latency
for not spinning. With per-row transactions the first wake-driven run
measured 5.94 / 5.34 ms median jumps (Clean / grid). Resolving each
screen's missing rows in one revision-checked transaction brought both
below the previous busy-polling medians (4.63–4.76 / 3.74–4.41 ms).
Peak RSS stayed below 48 MiB; the ARM64 musl probe grew from 17.69 to
18.23 MiB. These short runs include scheduler and storage variation,
not an idle power measurement or a test of gameplay frame pacing.

For comparison, an earlier **prebuilt** index run on that mount gave:

| Menu | First settled layout | Scroll median / p95 | Jump median / p95 |
|---|---:|---:|---:|
| Clean | 52.69 ms | 12.97 / 15.81 ms | 16.67 / 18.46 ms |
| Four-column grid | 59.53 ms | 12.50 / 14.82 ms | 16.47 / 17.79 ms |

Each run took 100 downward steps then alternated between the ends 100 times,
waiting for pending work including history writes after each input. These
measurements predate cursor debouncing. With the debounce, median scroll /
jump times on the Brick were 0.87 / 4.76 ms for Clean and 2.76 / 4.45 ms for
the grid. The new timings wait for active writes but exclude the half-second
idle timer, so they measure when navigation settles, not when the cursor is
saved. The fixture has **no artwork**. These are not frame times.

#### Batching browser updates and borrowing cache keys

Two paired runs of the managed probe on the Brick’s synchronous SD card
used the same 2,000-game fixture and probe on both revisions, reversing
run order on the second pair. Ranges are the two per-run medians in ms.
Calls count Rust allocations and reallocations per unchanged layout.

| Menu | Revision | Scroll | Jump | Calls | Wake callbacks per 100 scrolls / jumps |
|---|---|---:|---:|---:|---:|
| Clean | `2fdd356` | 1.05–1.08 | 4.41–4.45 | 75 | 107–108 / 302–306 |
| Clean | Batched | 0.96–0.99 | 3.94–4.04 | 18 | 108 / 300 |
| Grid | `2fdd356` | 2.26–2.40 | 3.19–4.00 | 35 | 100 / 200 |
| Grid | Batched | 2.02–2.06 | 2.94–3.18 | 16 | 50 / 100 |

Both revisions had zero allocations on unchanged updates. Each two-second
idle window had one callback, one owner turn, no redraws and 0–1 process
CPU ticks. Fewer layout allocations did **not** lower peak RSS: Clean rose
from 44.8 to 46.7 MiB and grid from 48.2 to 48.8 MiB. Clean’s first All
Games layout also varied from 848–852 ms before to 868–963 ms after.

### Measure real artwork

Use a trusted local Retroflux DB release with at least 2,000 paired small
and large box fronts. Stage outside the checkout; don't redistribute the
fixtures. The [stager](../tools/artwork_fixture.py) reads only the release
catalog and local images. It uses anonymous game numbers and refuses an
existing destination. The optional mixed set requires Pillow with WebP.

```sh
scratch=$(mktemp -d)
python3 -B tools/artwork_fixture.py ../retroflux-db/data "$scratch/webp"
python3 -B tools/artwork_fixture.py ../retroflux-db/data "$scratch/mixed" --mixed
for set in webp mixed; do
  for menu in clean grid; do
    cargo run --locked --release -p retroflux-frontend --no-default-features \
      --features artwork-bench --example artwork_bench -- "$scratch/$set" "$menu"
  done
done
```

Remove the private scratch directory after measuring. The two sets model
different libraries, not a controlled codec comparison. WebP preserves the
small files (up to 512 pixels, as requested by the metadata client). Mixed
keeps 60% of those files, converts 30% from the large version to JPEG at
quality 85 and 10% from small to PNG. All use the usual `miximages` lookup
with actual box-front content. The 2,000 synthetic ROMs and index are built
before timing. Only a subset of covers is visited.

The [probe](../crates/retroflux-frontend/examples/artwork_bench.rs) runs the
real menu workers and draws RGB565 frames at 640×480. Each process starts
with empty application caches, **not** a flushed OS cache. It polls at 5 ms
intervals while loading. It measures first artwork and the focused image
through software draw, not display scanout. A settled frame must have the
right focus and real media on the Clean preview or all 12 grid tiles.
Settling also waits for active history writes and prefetch, not a pending
cursor timer. Redraw time includes update, layout and software rendering,
not idle waits. Decoder counts include
abandoned work; repeats mean a path was decoded again within that phase.

After opening All Games, advance 100 times (one title in Clean, a four-title
row in the grid), reverse 16 times, alternate ends 20 times, then advance
60 times at a target 33 ms interval without waiting for every load. The last
move always drains. Burst percentiles cover only completed samples; check
the completion counts and tail too.

#### Baseline before focused scheduling (20584cb)

Desktop release run, milliseconds. Each set had 2,000 distinct files:
91.24 MB WebP or 224.04 MB mixed. The first two columns time entry from the
root. The last three are p95 over the 100 forward steps, not the burst.

| Desktop | First image | First selected | Selected p95 | Settled p95 | Redraw p95 |
|---|---:|---:|---:|---:|---:|
| Clean, WebP | 35.54 | 35.54 | 0.88 | 9.11 | 0.88 |
| Grid, WebP | 23.53 | 84.39 | 0.38 | 30.47 | 0.36 |
| Clean, mixed | 35.10 | 35.10 | 0.86 | 9.07 | 0.86 |
| Grid, mixed | 22.74 | 61.61 | 0.38 | 30.32 | 0.37 |

Brick release run on the sync-mounted SD card, same timing columns. Peak
RSS is for the whole process, including fixture setup, not just artwork.

| Brick | First image | First selected | Selected p95 | Settled p95 | Redraw p95 | Peak RSS (MiB) |
|---|---:|---:|---:|---:|---:|---:|
| Clean, WebP | 116.34 | 116.34 | 26.06 | 76.80 | 26.06 | 62.8 |
| Grid, WebP | 123.45 | 815.05 | 14.62 | 270.99 | 8.11 | 88.0 |
| Clean, mixed | 91.41 | 91.41 | 27.40 | 77.66 | 27.40 | 75.8 |
| Grid, mixed | 74.11 | 488.29 | 17.51 | 264.95 | 8.98 | 87.0 |

Warm navigation hides the cost of filling a new grid. On the Brick the
16 reverse steps needed no grid decodes, versus 16 in Clean. Alternating
ends needed 24 grid decodes (no repeats) versus 40 in Clean (36 repeats)
for either fixture. Grid jump medians were about 13 ms to selected artwork,
but p95 reached 732 ms on WebP and 488 ms on mixed. Clean jump p95 was
98 and 90 ms respectively.

| Brick burst | Selected shown / 60 | Settled / 60 | Final input to settled (ms) |
|---|---:|---:|---:|
| Clean, WebP | 3 | 1 | 136.52 |
| Grid, WebP | 3 | 2 | 766.38 |
| Clean, mixed | 5 | 2 | 129.90 |
| Grid, mixed | 4 | 2 | 658.28 |

These counts include the final input. The baseline requested media in
paint order, with the selected tile last. On a fresh page its cover arrived
alongside the last tile, hundreds of milliseconds after the first image.
These are single runs, not evidence that one codec is faster than another.

#### Focused scheduling

The shared theme worker now takes new requests after layout so the selected
game's media can go first, even when the waiting queue fills. Like RetroArch
4e43908 (`ozone_update_covers`, `gfx_thumbnail_cancel_pending_requests`),
cancel stale work rather than just ignoring its results. Here the queue
holds weak references: a change of view drops ownership of obsolete work
before decoding, without interrupting a decoder or blocking the menu.
Clean retains its one outstanding request and adds a bounded recent-cover
cache. Adjacent steps prefer prefetching ahead over reloading the row left
behind.

On desktop the first focused grid tile took 23.54 ms (WebP) and 21.48 ms
(mixed), down from 84.39 and 61.61 ms. The full grid still took 78.19 and
65.75 ms to settle. All four runs showed the focused cover for all 60 burst
inputs and stayed under 1 ms p95 to the selected cover on forward steps.

Brick SD rerun, milliseconds to the selected cover through software draw.
The final column includes all remaining work, not just the focused cover.

| Brick | First selected | Forward p95 | Jump p95 | Last burst selected | Last burst settled |
|---|---:|---:|---:|---:|---:|
| Clean, WebP | 105.62 | 27.67 | 81.07 | 84.57 | 120.39 |
| Grid, WebP | 99.79 | 16.58 | 70.04 | 103.22 | 730.82 |
| Clean, mixed | 92.01 | 22.90 | 62.28 | 66.43 | 97.40 |
| Grid, mixed | 85.18 | 18.08 | 44.22 | 69.13 | 493.12 |

Grid peak RSS was 87.7 MiB (WebP) and 89.4 MiB (mixed). Each grid burst
showed 4 of 60 selections and fully settled twice, including the final
input. The change helps most when stopping or jumping to uncached covers.
It does not keep up with every intermediate input or guarantee faster
ordinary scrolling: grid forward p95 increased by 1.96 and 0.57 ms in
these runs while the median changed by less than 0.1 ms.

Clean decoded four covers with no repeats across 20 jumps, down from 40
with 36 repeats on both fixtures. Median time to the focused cover dropped
from 90.66 to 24.51 ms for WebP and from 66.86 to 28.00 ms for mixed.
Reversing 16 steps took 12 rather than 16 decodes. Clean displayed 3 and
4 selections during the two bursts, including the last.

The memory tradeoff is real: whole-process peak RSS for Clean rose from
62.8 to 74.4 MiB (WebP) and 75.8 to 89.7 MiB (mixed). The 4 MiB budget
bounds only the extra retained pixels, not total allocations. Halving it
to 2 MiB lowered Brick peaks to 67.0 and 80.8 MiB but brought back all
36 repeated decodes on both desktop and Brick. An indexed jump can park
both the selection and its neighbor at each end while waiting for the new
window.

#### Artwork after batching browser updates

The paired Brick runs against `2fdd356` used **synthetic** 256×256 WebPs
on SD, not the real covers above. Clean’s median forward settle time fell
from 30.5–30.6 to 23.7–23.9 ms. Grid results depended on run order:
95.7 → 104.5 ms, then 121.8 → 111.2 ms when running the new build first.
Both revisions decoded 396 covers with no repeats over 100 forward steps.
In both pairs the new grid displayed just 4 of 60 burst selections, and
settled twice. The last input took 255–293 ms to settle versus 284–334 ms
before. Batching does not make cover decoding keep up with fast scrolling.

On macOS with real WebP and mixed fixtures, median forward settle times
were about 8.4 ms in Clean and 22–24 ms in the grid on both revisions.

### Use the virtual All Games worker

For card-only consumers that don't need browser navigation, use the same
worker directly with a persistent catalog:

1. **Maintain separately.** Call `catalog.index_all_games(extensions)` on a
   maintenance worker for the initial build, a changed filter or a full
   refresh. For a known ROM or playlist change, use
   `catalog.index_game_system("gba", extensions)`. This enumerates roots and
   walks only the named system, including removal. External XML changes
   need a new session or `invalidate()` followed by a full pass (required
   for same-stamp replacements). Don't walk the tree for each page.
2. **Request screens.** Start [`VirtualList::new(catalog.clone(), extensions, 16)`](../crates/retroflux-browser/src/virtual_list.rs)
   and call `request(Request::Show(first))`. Poll while `loading()`. One
   request can run and one can wait; newer requests supersede unpolled
   results. A `Screen` carries its revision, length, first position and
   visible cards only. Use `Request::Detail(card)` for full metadata.
   Revalidate physical files for launch. Never launch by offset.
3. **Restore by identity.** After a change or `WouldBlock`, use
   `reopen(Request::Restore { system, path })` with the selected card's
   system ID and relative path. `Missing` means it is no longer eligible.
   `NotFound` on open means no matching complete index: schedule maintenance,
   not a fallback to unfiltered paths.
4. **Stop before handoff.** Call `shutdown()` off the UI thread, stop
   maintenance and producers, then follow the flush protocol above. Dropping
   the handle disconnects it without waiting for the worker.

The [SQL reader](../crates/retroflux-library/src/edits/working/browse.rs)
also works directly on a worker via `catalog.all_games_view(extensions, screen)`.
Opening reads the last published snapshot, **not a fresh validation of files**.
It works across sessions without reimport. The owner must schedule maintenance
for external changes before relying on current visibility. An accepted import
or changed inventory fences the affected source. A failed index pass keeps
the old keys but blocks the view until a successful full pass. No view
holds a transaction while waiting for input.

[Maintenance](../crates/retroflux-library/src/edits/working/browse/index.rs)
uses the normal walker for eligibility, compares one system's keys at a time,
and commits the order delta and affected blocks together. A new order needs
a key for every visible game. The changed-system pass is still linear in
that system, not a filesystem watcher. Activity invalidates card snapshots
without writing the order. A title fill moves its key in the same transaction
as its journal entry. There's one active extension policy.

### How fast is a SQLite-only viewport?

Run `mise run library:catalog -- 10000 viewport` (games per system, two
systems). The [benchmark](../crates/retroflux-library/examples/catalog_bench/viewport.rs)
now exercises the public API instead of creating its own dense order table.
It closes and reopens the catalog, restores by identity and times a full
All Games listing from the working catalog. It checks every card against a
fresh in-memory import outside the timer, changes a favorite and inserts a
ROM at the front.

Historical release runs with warm OS cache, milliseconds. First view includes
opening the separate read-only connection, loading sparse anchors and reading
16 rows plus overscan **after** working catalog open. Jump p95 is from 100
alternating distant requests. The XML column used the former direct
reader for a full All Games read and sort.
These numbers exclude thread delivery, rendering, artwork and player startup.

| Machine / games | Catalog reopen | First view | 256 one-row moves, total | Jump to end | Jump p95 | XML full list |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Brick / 2,000 | 30.182 | 5.855 | 13.866 | 1.491 | 1.569 | 77.633 |
| Desktop / 20,000 | 0.659 | 0.349 | 0.834 | 0.050 | 0.120 | 58.650 |
| Desktop / 100,000 | 0.695 | 0.470 | 0.420 | 0.048 | 0.145 | 356.032 |

Each run retained at most 48 cards between requests. The first screen plus
256 steps needed 15 card range reads and decoded 286 cards. Uncontended
cache hits with no writes skip SQL. The v2 immutable benchmark on the Brick
took 1.779 ms for the first view on an already-open connection and 5.008 ms
for the same moves; it had no revision checking or incremental updates.

| Machine / games | Initial import, order and close | Reconcile GBA: add one ROM | Repeat unchanged |
| --- | ---: | ---: | ---: |
| Brick / 2,000 | 2,017 | 132 | 66 |
| Desktop / 20,000 | 288 | 44 | 40 |
| Desktop / 100,000 | 2,497 | 238 | 240 |

One new ROM wrote one order key; the repeat wrote none. The initial build
is still expensive. The Brick used its synchronous FAT microSD, including
the database. These are not frame-time or power-loss tests.

## What blocks the first page?

**Not a full import on every launch.** Opening verifies the private database
and roots. The system picker probes physical directories, not gamelists.
On first use of a system in a session:

- If the clean gamelist still has the same size and modification time (or
  is still absent), reuse the SQL metadata. Browsing still reads the physical
  folder. Dropping in a ROM doesn't require reimporting the XML.
- For a new or changed system, parse the whole gamelist before showing
  anything in it: a hidden folder can appear at the end. Browse directly
  from that snapshot instead of writing and rereading it first. A forced
  refresh, pending edits or interrupted publication still requires synchronous
  validation. Use `Catalog::invalidate` for changes that preserve both stamps.
- Keep just one system's listing and at most two complete folder observations
  (12,288 paths combined). Persist them together before eviction, exceeding
  the bound, using that system's SQL rows or completing a checkpoint. There's
  no timer or extra thread. Losing this derived work only costs a reimport.
  It doesn't set `publication_pending()`. A failed index write is retryable;
  checkpoint attempts outstanding publication first. If a failed import
  holds the cache slot, other systems can still be read without caching.
  Further observations beyond the bound are skipped on index failure;
  a successful forced reload can supersede the failed clean snapshot.

The benchmark times **complete sorted pages** from before open, not a first
row or a rendered frame. GB contains a visible Shelf subfolder. Full listing
includes the other system and drains deferred writes. Warm means reopening
after a successful flush. Changed means reopening after editing GB XML and
adding a ROM. Run `mise run library:catalog -- 10000`. The XML comparisons below
are historical; the benchmark now measures only the persistent SQLite catalog.

Historical **v1** release runs, warm OS cache, milliseconds. The Brick used its stock
synchronous FAT microSD for everything. Before is the working catalog at
`91aa2a0`. Each pair is **playable Shelf / complete listing**; changed
includes GB only.

| Machine / games per system | Backend | Fresh root | Fresh GB | Fresh | Warm | Changed |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Brick / 1,000 | XML | 6 | 26 | 48 / 70 | 42 / 64 | 46 / 47 |
| Brick / 1,000 | Before | 124 | 345 | 592 / 892 | 92 / 143 | 299 / 299 |
| Brick / 1,000 | Working | 123 | 147 | 175 / 668 | 89 / 140 | 85 / 281 |
| Desktop / 10,000 | XML | <1 | 9 | 20 / 32 | 21 / 33 | 20 / 20 |
| Desktop / 10,000 | Before | 11 | 40 | 78 / 108 | 32 / 57 | 61 / 62 |
| Desktop / 10,000 | Working | 16 | 26 | 42 / 101 | 29 / 52 | 26 / 63 |

**Some latency moved.** Without a checkpoint in between, switching from
fresh GB to the GBA folder took 261 ms on the Brick and 33 ms on desktop.
In a separate reopen after changing GB again, an immediate favorite edit
took 207 and 35 ms respectively (direct XML: 71 and 29 ms). After indexing,
ten working edits plus flush and close took 274 + 373 ms on the Brick versus
473 ms for direct XML including publication. First-page and local commit
timings alone don't capture the cost of publication.

**V2 on the Brick.** A repeat with 1,000 games per system on the same
synchronous card measured these times from open (ms):

| Backend | Fresh root | Fresh GB | Fresh Shelf / full | Warm Shelf / full | Changed Shelf / GB |
| --- | ---: | ---: | ---: | ---: | ---: |
| XML | 6 | 26 | 47 / 69 | 42 / 64 | 43 / 44 |
| Working v2 | 195 | 218 | 246 / 1,274 | 101 / 151 | 85 / 539 |

Switching to GBA during import took 625 ms. Ten working edits took 218 ms
plus 450 ms for publication and close, against 478 ms with direct XML.
The [viewport timings](#how-fast-is-a-sqlite-only-viewport) don't include
this work. Keep import and maintenance off the interactive path.

### Why warm browsing still costs more

Both paths in the comparison enumerated physical folders and sorted the results. The working
catalog also builds an ordered map of physical paths and compares it with
stored presence. That presence is currently used for inventory maintenance,
not to answer the next browse. SQLite uses the `(system, path, kind)` key,
but the [inventory query](../crates/retroflux-library/src/edits/working/inventory.rs)
walks a whole subtree. In the warm desktop fixture, opening GB examined
10,004 rows to list a single visible folder; entering Shelf examined 10,001
more. A faster seek doesn't eliminate either traversal.

In an isolated diagnostic build, 11 warm reopens of the same two-system
fixture (10,000 games each) had median complete listing times of 31.9 ms
for XML and 55.5 ms for working. Reading the metadata itself took about
8.3 ms from XML versus 7.2 ms from SQL. Suppressing **only the extra physical
inventory tracking after the initial import** brought working to 31.5 ms.
That's a diagnostic, not equivalent functionality or a shipping option.
A separate covering-index experiment still visited the same rows and grew
the closed database by about a quarter. Investigate which reads actually
need reconciliation before adding indexes. Keep physical visibility checks,
removed-subtree handling and protection against incomplete or crossed scans.

V1 also had to scan inventory-only rows to find populated metadata and could
seek only by system for pending fills. In v2, the [metadata load](../crates/retroflux-library/src/metadata/projection.rs)
still starts at the system's entries. The [acquisition](../crates/retroflux-library/src/edits/working/acquisition.rs)
fill check now seeks by entry ID using the partial `pending_fill` index.

## Sustained acquisition

Run `mise run metadata:catalog -- empty 1000` for the current SQLite path.
Use `curated` instead of `empty` to measure a pass with no missing data.
On a device, use the [same disposable setup](library.md#contracts-and-verification)
with the release `metadata_sweep` built with `metadata-bench` and arguments
`--full empty 1000`.

The clock starts before opening the working database. It includes discovery,
the local provider, selection after one quarter of discovery, a favorite and a
play, 1,000 new descriptions and 1,000 synthetic WebPs (43,170 bytes each),
worker drain, XML publication and database close. Fixture setup, checking
every image byte and reimporting the published gamelists into a fresh
in-memory catalog are outside the timer. WAL frames count appended pages,
not distinct pages or physical writes. The benchmark hook preserves SQLite's passive auto-checkpoint
threshold on the fresh, single-connection database. XML bytes count staged
output, not filesystem traffic. No network or rendering.

**Historical v1 baseline.** These release runs on an empty system included
the final drain. “Before” is the original working catalog with the same
instrumentation. The direct XML writer is no longer available.
The Brick used its stock synchronous FAT microSD for everything, including
private state. MB are decimal.

| Machine | Writer | Through close | WAL commits / frames | XML replacements / MB | Selected text / art |
| --- | --- | ---: | ---: | ---: | ---: |
| Brick | Direct XML | 85.89 s | — | 66 / 32.15 | 290 / 500 ms |
| Brick | Working before | 80.87 s | 1,197 / 5,257 | 64 / 31.66 | 209 / 491 ms |
| Brick | Working after | 67.13 s | 132 / 1,813 | 31 / 16.04 | 215 / 540 ms |
| Desktop | Direct XML | 21.35 s | — | 66 / 32.13 | 65 / 105 ms |
| Desktop | Working before | 10.93 s | 1,197 / 5,330 | 64 / 31.66 | 30 / 72 ms |
| Desktop | Working after | 10.26 s | 102 / 1,823 | 16 / 8.27 | 2 / 33 ms |

Grouping publication and receipt cleanup cut commits. Inserting inventory
in path order also kept adjacent fills on fewer pages: without that change,
the grouped desktop run still wrote 4,248 frames. The one-second deadline
fires more often on the Brick. Automatic WAL checkpoints fell from five
to one on both machines. Neither the durability setting nor per-image sync
changed.

A later Brick check (same 1,000-image fixture) measured 67.71 s working /
84.53 s XML at `f258411`. Omitting both image syncs gave 67.30 / 85.54 s,
not a consistent gain. Keep syncing before retiring the pending record.
Reusing media directory checks among siblings within one inspection,
avoiding a duplicate system scan in the working catalog and skipping
immediate XML receipt readback gave 61.10 / 77.47 s **with syncs**. These
are single runs. The synthetic provider supplies ready-made bytes, so these
times exclude the real client's WebP validation.

On the Brick, the working catalog's final drain and close took 339 ms.
Favorite and play commits took 23 and 31 ms versus 104 and 455 ms for
direct XML, which includes publication. Peak process RSS including setup
and verification was 23.3 versus 13.2 MiB. The throughput improvement
didn't guarantee faster selected artwork. These are individual observations,
not latency percentiles.

Reversing the order gave 85.58 s for XML versus 67.25 s for the working
catalog on the Brick (selected art 519 versus 540 ms), and 22.59 versus
10.03 s on desktop. Both working runs repeated the frame and commit counts
above. The desktop result reversed for a fresh import of **10,000 already
curated games**: XML took 189 ms versus 384 ms for the working catalog.
There were no images to install or bulk fills to amortize the import.

Those acquisition numbers predate deferred browse indexing. With it and
SQLite's main page-cache target reduced to 768 KiB, a repeat of the Brick
working run took 67.96 s (131 commits, 1,812 frames, 31 replacements), with
21.5 MiB peak RSS. The desktop curated repeat took 328 ms for working and
185 ms for XML. This measures a fresh **full acquisition pass**, not the
cost to open a menu or reopen a previously indexed system.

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
  No polling, pre-save check for outside edits or live merge. Edits made by
  another application during the session are unsupported and may be lost. Starting a game, changing views or suspending and resuming with
  the same storage and ownership doesn't start a new session.
- **Close or switch libraries:** Stop admitting work for the old session,
  fence late worker results, drain accepted edits and flush dirty systems.
  Release ownership only after its writers have stopped. A successful flush
  while still running does not invite another writer.
- **Loss of continuity:** If storage disappears or ownership is relinquished,
  stop affected writes. Preserve pending work and use the open path again. A process restart is always a new session.

## One library, not two inventories

`retroflux-library` owns discovery, the working catalog and publication. Browser,
Clean, themed views, activity saves and the [metadata service](metadata-service.md)
use the same catalog, not host-specific mirrors. Hosts supply trusted roots and
lifecycle signals. No SQL, parsing, scanning or file replacement on the UI thread.

Use a private database per physical library. Verify the ROM, ES-DE and private
state directories before resuming writes. The platform adapter
binds each path to its device and inode on Unix. On Windows it combines the
canonical path with the volume serial number and file index from a directory
handle. It rejects a reparse point at any of the three supplied directory
roots before canonicalization and rejects zero file indexes. As on Unix,
the host must trust the parent paths and keep them stable during use. These
identity checks do not protect against concurrent directory substitution.
A reused mount point is not proof of identity. Don't silently start a new
database over pending edits, discard an unreadable journal or move unflushed
work to a different card. Make pending,
failed and **portable** (flushed) states distinguishable to callers. Never treat
an ordinary copy of an open SQLite file as a backup.

The portable entry key is **system ID, system-relative path and kind**.
Local joins can use integer IDs. Preserve case,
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
when building the eligible snapshot. Browse and search that snapshot without
reopening the tree. Recheck physical targets before launch or acquisition.
A kind mismatch can't transfer folder metadata to a game. Treat a rename as
missing plus new unless identity has been explicitly resolved.

For example, dropping in `gb/sub/A.gb` creates a present game with `in_xml=0`.
Playing it commits `playcount`, `lastplayed` and the non-root parent timestamp
together. A later flush can add `./sub/A.gb` and `./sub` with the writer's
usual default `<name>` on new records, without writing every other discovered
game. Unfavoriting a game can remove its last meaningful XML field without
removing the physical game.

## XML to SQL contract

This is the import and export boundary. The [adapter](../crates/retroflux-library/src/metadata/projection.rs)
maps these XML names to [internal relations](catalog-schema.md#what-belongs-together).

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
  display parser skips them; the working importer reads the envelope too.

### Field coverage

The [declarations and defaults][fields] give **17 shared fields, seven game-only
and one folder-only** (24 game, 18 folder, excluding `path`). The table
groups fields by meaning, not serialization order.

| Scope | XML children | Default | Interpretation |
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

V2 stores non-default values in `metadata` and `activity`. Flags are checked
integers and ratings are finite normalized numbers. Unsigned counters sort as
eight-byte big-endian blobs. `spellings` retains exceptional literals (including
malformed and zero-padded counters) for exact theme reads and edit validation.
The adapter supplies defaults. A positive play count, **not** a timestamp,
qualifies a game for Recent. `007` counts even without `lastplayed` (sort as
`0`), unlike `000` or malformed counts. Check eligibility before limiting.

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

## Refresh and publish

The working catalog implements the gamelist journal and publication steps.
It still observes inventory and relationships during file-based browsing;
moving reconciliation out of the read path is a separate step.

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
| Prepare through *N* | Same generation, no preparation, unchanged prefix | Record output receipt, advance generation. |
| Acknowledge | Same prepared generation, prefix and verified durable output | Retire through *N*, clear receipt, advance generation. |

**While prepared, no refresh or second publisher can change the base**, even
in a live session. Otherwise a scan between rename and acknowledgement could
read count 5 as a new base and add the play that just took it from 4 to 5.
Exclusive access rules out competing applications, not stale work from our
own threads.

1. **Refresh as needed.** Discover ROMs from directory listings. Only mark
   absences after a complete listing. Import collection nominations and resolve
   playlist grouping as part of reconciliation. Resolve media on demand.
   Don't maintain a parallel file index or hash ROM contents.
   Use gamelist size and modification time to reuse unchanged metadata; an
   explicit refresh bypasses that shortcut for edits that preserve both.
   Reconcile pending edits before trusting the affected system. Compute XML
   recovery hashes while already reading or writing the document.
2. **Commit locally.** One serialized writer per library. In one transaction
   advance the system revision, update affected working rows and append matching
   `edits`. Record the previous logical value, not the display fallback. Use
   `set` for explicit activity, `add` for a checked positive decimal delta and
   `fill` for an eligible descriptive batch. Validate names, values, scope,
   revision and source on input and recovery; never execute field names as SQL.
   Commit foreground activity promptly. Batch ready acquisition work without
   waiting for a full batch. Notify readers after commit. No transaction spans
   HTTP, file staging or a UI wait. Enable foreign keys and `synchronous=EXTRA`
   on the persistent writer; verify WAL on supported local storage. Don't
   silently fall back to weaker durability.
3. **Coalesce per system.** On idle, a bounded dirty age, job checkpoints,
   explicit flush and orderly handoff, snapshot an immutable prefix through
   revision *N*. Work from the accepted file plus those operations, not the
   latest rows (they may already include *N+1*). No per-game XML rewrite loop.
   Reduce in revision order to **one patch per target**, in stable key order.
   For start then finish, compute both checked counters from the verified base
   (today's writer accepts only one increment per patch); supply final field
   values. Fold favorite toggles in order and combine shared parent timestamps.
   Bound outstanding work and apply backpressure to bulk jobs if storage fails.
4. **Prepare, replace, acknowledge.** Patch the document and verify and sync
   the same-directory temporary replacement. Durably record *N* and the
   expected output hash before rename. Use `xml_hash` and `prepared_hash`
   for recovery only. Check our own session and generation, then replace atomically
   and sync the directory on Unix, including newly created parent links.
   Windows has no unprivileged directory sync. Validate directory handles
   and use file sync plus `MoveFileExW` with `MOVEFILE_WRITE_THROUGH`;
   request `MOVEFILE_REPLACE_EXISTING` only for replacements. Only after
   successful durability barriers, acknowledge in one SQL
   transaction: install the verified output projection, stamps and membership,
   replay the remaining suffix onto it, retire the prefix and clear preparation.
   For a verified no-op retire directly against the unchanged base. A directory
   sync failure after rename means **visible, durability unconfirmed**. Keep the
   prepared receipt. On SQL acknowledgement error,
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
a lease nor two hashes prove exclusive access across a crash. If shutdown fails,
report outstanding work, preserve the journal and resume recovery next session. Only a completed flush authorizes a
portable handoff or rebuild after closing. Private job state is separate.

### Artwork across delayed publication

Commit `pending_art` with the game's fill group (entry ID and revision),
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

The working catalog keeps only completed keys in a connection-local temporary
table. Delete matching durable receipts by entry ID and fill revision
with the next fill or publication, at 64 completions or on checkpoint. A
rollback preserves the batch. Losing the temporary table leaves the original
receipts in place; rechecking the files is safe. No transaction spans an
image write.

## Related files and acceptance gate

- [Custom collections][lists] remain `ES-DE/collections/custom-*.cfg`, one
  `%ROMPATH%/system/path` per new line. Preserve accepted absolute paths under
  the ROM root and missing nominations on edits.
  Cache names and nominations on successful reads. A failed cache write
  rolls back without hiding a readable list; the next read tries again.
  Membership is separate from display order; favorites and recents come
  from activity. M3U is one launch target, not a custom collection.
- [Media][media] remain ordinary files in the default `downloaded_media`
  layout (ES-DE also allows a configured root), resolved by system,
  subdirectory, stem and media kind. Never turn a missing XML entry into
  permission to overwrite an image. Invalidate hits and misses on replacement.
  Keep receipt recovery, eligibility, no-clobber and bounded batching.
  System definitions, capabilities and theme XML
  are [separate contracts](xml-contracts.md), not game columns.
- Run `mise run xml:check` with `ESDE` set to a checkout containing the pin.
  This checks vocabulary, defaults, scope and v2 SQL storage, not synchronization.
  Compare the actual reader and writer with `library:oracle`,
  and rebuild from published files. Test mixed and empty systems, orphaned
  entries, missing roots, edits between sessions, hidden ancestors, interrupted scans,
  full disks, failures of each sync and SQL acknowledgement, stale refresh,
  crashes on either side of rename, external restoration and pending artwork.
  Combine start, finish, favorite and shared parent updates with another play
  during publication. Assert no lost or doubled activity. Exercise both menus,
  local-only use, shutdown and reopen. Verify that ordinary resume doesn't
  rescan unchanged storage and that old workers cannot write after a root switch.
- On desktop and the stock Brick SD card, measure the complete path through
  portable publication. Include cold and warm discovery, first usable page, single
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
