-- Executable design for one library, not a migration or the sqlite-bench fixture.
-- See docs/library-catalog.md. Enable foreign keys on EVERY connection.
PRAGMA foreign_keys = ON;

-- One portable gamelist per registered system. Only the publisher advances
-- published_through. A newer transaction may arrive while a file is staged.
CREATE TABLE systems (
    system TEXT PRIMARY KEY CHECK (system <> ''),
    xml_state TEXT NOT NULL DEFAULT 'unread' CHECK (xml_state IN ('unread', 'missing', 'present')),
    xml_hash BLOB,
    xml_size INTEGER CHECK (xml_size >= 0),
    xml_mtime_ns INTEGER,
    alternative_emulator_label TEXT,
    launch_on_other_screen TEXT,
    -- Import, prepare and acknowledge advance generation; local edits advance revision.
    generation INTEGER NOT NULL DEFAULT 0 CHECK (generation >= 0),
    revision INTEGER NOT NULL DEFAULT 0,
    published_through INTEGER NOT NULL DEFAULT 0 CHECK (published_through BETWEEN 0 AND revision),
    prepared_through INTEGER,
    prepared_hash BLOB,
    CHECK ((xml_state = 'present') = (xml_hash IS NOT NULL)),
    CHECK (length(xml_hash) = 32),
    CHECK (xml_state = 'present' OR (xml_size IS NULL AND xml_mtime_ns IS NULL
           AND alternative_emulator_label IS NULL AND launch_on_other_screen IS NULL)),
    CHECK ((prepared_through IS NULL) = (prepared_hash IS NULL)),
    CHECK (prepared_through IS NULL OR (xml_state <> 'unread' AND length(prepared_hash) = 32
           AND published_through < prepared_through AND prepared_through <= revision))
) STRICT;

-- Union of inventory and metadata. Only the physical scanner can set present.
-- path is the validated, system-relative key, not an XML literal or a host path.
-- Nullable TEXT retains spelling (including counters); NULL uses the ES-DE
-- default for this kind. Preserve original markup by patching the source file.
CREATE TABLE entries (
    system TEXT NOT NULL REFERENCES systems(system),
    path TEXT NOT NULL CHECK (path <> ''),
    kind TEXT NOT NULL CHECK (kind IN ('game', 'folder')),
    present INTEGER CHECK (present IN (0, 1)),
    in_xml INTEGER NOT NULL DEFAULT 0 CHECK (in_xml IN (0, 1)),

    name TEXT,
    sortname TEXT,
    collectionsortname TEXT,
    "desc" TEXT,
    rating TEXT,
    releasedate TEXT,
    developer TEXT,
    publisher TEXT,
    genre TEXT,
    players TEXT,
    favorite TEXT,
    completed TEXT,
    kidgame TEXT,
    hidden TEXT,
    broken TEXT,
    nogamecount TEXT,
    nomultiscrape TEXT,
    hidemetadata TEXT,
    playcount TEXT,
    playtime TEXT,
    screen TEXT,
    controller TEXT,
    altemulator TEXT,
    folderlink TEXT,
    lastplayed TEXT,

    PRIMARY KEY (system, path, kind),
    CHECK (kind = 'folder' OR folderlink IS NULL),
    CHECK (kind = 'game' OR (sortname IS NULL AND collectionsortname IS NULL
           AND nogamecount IS NULL AND playcount IS NULL AND playtime IS NULL
           AND screen IS NULL AND altemulator IS NULL))
) STRICT;

-- A stale XML entry of the opposite kind must not shadow a physical entry.
CREATE UNIQUE INDEX physical_path ON entries(system, path) WHERE present = 1;
-- Candidate sets only: apply library visibility and collection rules before LIMIT.
CREATE INDEX favorites ON entries(system, path) WHERE kind = 'game' AND favorite = 'true';
CREATE INDEX recent ON entries(coalesce(lastplayed, '0') DESC, system, path)
    WHERE kind = 'game' AND playcount IS NOT NULL;

-- Private receipt, committed with a fill. Ready only after publication through
-- fill_revision, then subject to the normal description and media rechecks.
-- It outlives the edits it refers to. No SQL value selects a local destination.
CREATE TABLE pending_art (
    system TEXT NOT NULL,
    path TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'game' CHECK (kind = 'game'),
    fill_revision INTEGER NOT NULL CHECK (fill_revision > 0),
    description_hash BLOB NOT NULL CHECK (length(description_hash) = 32),
    remote TEXT NOT NULL CHECK (length(CAST(remote AS BLOB)) BETWEEN 1 AND 2048),
    PRIMARY KEY (system, path),
    FOREIGN KEY (system, path, kind) REFERENCES entries(system, path, kind)
) STRICT, WITHOUT ROWID;

-- Immutable unpublished operations, not snapshots of entire games. One
-- transaction can touch many entries; combine like edits within that revision.
-- Only operations the library actually authors belong here, not arbitrary SQL
-- column names or arbitrary XML supplied by an importer.
CREATE TABLE edits (
    system TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    path TEXT NOT NULL,
    kind TEXT NOT NULL,
    field TEXT NOT NULL,
    operation TEXT NOT NULL,
    before_value TEXT,
    value TEXT NOT NULL,
    PRIMARY KEY (system, revision, path, kind, field),
    FOREIGN KEY (system, path, kind) REFERENCES entries(system, path, kind),
    CHECK ((operation = 'set' AND field = 'lastplayed')
        OR (kind = 'game' AND (
               (operation = 'set' AND field = 'favorite' AND value IN ('true', 'false'))
            OR (operation = 'add' AND field IN ('playcount', 'playtime'))
            OR (operation = 'fill' AND field IN ('name', 'desc', 'developer', 'publisher',
                                                  'genre', 'players', 'rating', 'releasedate')))))
) STRICT, WITHOUT ROWID;
