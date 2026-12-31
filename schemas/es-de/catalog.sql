-- Private working catalog v2. Set foreign_keys on every connection before BEGIN.
-- See docs/catalog-schema.md. XML names and defaults belong to the adapter.
PRAGMA foreign_keys = ON;

CREATE TABLE binding (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    roms BLOB NOT NULL,
    data BLOB NOT NULL,
    state BLOB NOT NULL
) STRICT;

-- One portable gamelist per registered system. Only the publisher advances
-- published_through. A newer transaction may arrive while a file is staged.
CREATE TABLE systems (
    system TEXT PRIMARY KEY CHECK (system <> ''),
    flatten INTEGER NOT NULL DEFAULT 0 CHECK (flatten IN (0,1)),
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

-- IDs are local join keys. A stale XML entry of the opposite kind may coexist.
CREATE TABLE entries (
    entry_id INTEGER PRIMARY KEY,
    system TEXT NOT NULL REFERENCES systems(system),
    path TEXT NOT NULL CHECK (path <> ''),
    kind TEXT NOT NULL CHECK (kind IN ('game','folder')),
    present INTEGER CHECK (present IN (0,1)),
    in_xml INTEGER NOT NULL DEFAULT 0 CHECK (in_xml IN (0,1)),
    parent_id INTEGER REFERENCES entries(entry_id),
    UNIQUE (system,path,kind),
    UNIQUE (system,entry_id)
) STRICT;
CREATE UNIQUE INDEX physical_path ON entries(system,path) WHERE present=1;
CREATE INDEX children ON entries(system,parent_id) WHERE present=1;
CREATE TRIGGER immutable_identity BEFORE UPDATE OF entry_id,system,path,kind ON entries
WHEN (old.entry_id,old.system,old.path,old.kind) IS NOT (new.entry_id,new.system,new.path,new.kind)
BEGIN SELECT RAISE(ABORT,'entry identity changed'); END;

-- An observation records a completed directory read (root = empty path)
-- or an explicit exclusion. No row means unknown, not an empty directory.
CREATE TABLE directories (
    system TEXT NOT NULL REFERENCES systems(system),
    path TEXT NOT NULL,
    excluded INTEGER NOT NULL CHECK (excluded IN (0,1)),
    PRIMARY KEY (system,path)
) STRICT, WITHOUT ROWID;

CREATE TABLE metadata (
    entry_id INTEGER PRIMARY KEY REFERENCES entries,
    title TEXT,
    sort_title TEXT,
    collection_sort_title TEXT,
    description TEXT,
    rating REAL CHECK (rating BETWEEN 0 AND 1),
    release_date TEXT,
    developer TEXT,
    publisher TEXT,
    genre TEXT,
    players TEXT,
    completed INTEGER CHECK (completed IN (0,1)),
    kid_game INTEGER CHECK (kid_game IN (0,1)),
    hidden INTEGER CHECK (hidden IN (0,1)),
    broken INTEGER CHECK (broken IN (0,1)),
    exclude_from_counts INTEGER CHECK (exclude_from_counts IN (0,1)),
    skip_scrape INTEGER CHECK (skip_scrape IN (0,1)),
    hide_metadata INTEGER CHECK (hide_metadata IN (0,1)),
    controller TEXT,
    emulator TEXT,
    screen TEXT,
    folder_link TEXT
) STRICT;

-- Fixed-width, unsigned big-endian counters sort numerically across all u64.
CREATE TABLE activity (
    entry_id INTEGER PRIMARY KEY REFERENCES entries,
    favorite INTEGER CHECK (favorite IN (0,1)),
    plays BLOB CHECK (length(plays)=8),
    seconds BLOB CHECK (length(seconds)=8),
    last_played TEXT
) STRICT;
CREATE INDEX favorites ON activity(entry_id) WHERE favorite=1;
CREATE INDEX recent ON activity(coalesce(last_played,'0') DESC,entry_id)
    WHERE plays > x'0000000000000000';

-- Exceptional source literals only, never an independently authored field.
CREATE TABLE spellings (
    entry_id INTEGER NOT NULL REFERENCES entries,
    field TEXT NOT NULL,
    literal TEXT NOT NULL,
    PRIMARY KEY (entry_id,field)
) STRICT, WITHOUT ROWID;

CREATE TABLE collections (
    collection_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE CHECK (name <> '')
) STRICT;
CREATE TABLE collection_members (
    collection_id INTEGER NOT NULL REFERENCES collections ON DELETE CASCADE,
    entry_id INTEGER NOT NULL REFERENCES entries,
    PRIMARY KEY (collection_id,entry_id)
) STRICT, WITHOUT ROWID;
CREATE TABLE playlist_discs (
    playlist_id INTEGER NOT NULL REFERENCES entries,
    disc_id INTEGER NOT NULL REFERENCES entries,
    PRIMARY KEY (playlist_id,disc_id),
    CHECK (playlist_id <> disc_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX disc_playlists ON playlist_discs(disc_id);
CREATE TRIGGER retire_discs AFTER UPDATE OF present ON entries
WHEN new.present=0 AND new.kind='game'
BEGIN
    DELETE FROM playlist_discs WHERE playlist_id=new.entry_id;
    DELETE FROM playlist_discs WHERE disc_id=new.entry_id;
END;

-- Receipts outlive the edit that originated them.
CREATE TABLE pending_art (
    entry_id INTEGER PRIMARY KEY REFERENCES entries,
    fill_revision INTEGER NOT NULL CHECK (fill_revision > 0),
    description_hash BLOB NOT NULL CHECK (length(description_hash) = 32),
    remote TEXT NOT NULL CHECK (length(CAST(remote AS BLOB)) BETWEEN 1 AND 2048)
) STRICT;

-- Rebase can repair prior values, but a prepared prefix is frozen.
CREATE TABLE edits (
    system TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    entry_id INTEGER NOT NULL,
    field TEXT NOT NULL,
    operation TEXT NOT NULL,
    before_value TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (system,revision,entry_id,field),
    FOREIGN KEY (system,entry_id) REFERENCES entries(system,entry_id),
    CHECK ((operation = 'set' AND field = 'lastplayed')
        OR (operation = 'set' AND field = 'favorite' AND value IN ('true','false'))
        OR (operation = 'add' AND field IN ('playcount','playtime'))
        OR (operation = 'fill' AND field IN ('name','desc','developer','publisher',
                                             'genre','players','rating','releasedate')))
) STRICT, WITHOUT ROWID;
CREATE INDEX pending_fill ON edits(entry_id) WHERE operation='fill';

-- Cross-table scope checks. Updating an entry's identity is forbidden above.
CREATE TRIGGER entries_insert BEFORE INSERT ON entries
WHEN new.parent_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM entries p WHERE p.entry_id=new.parent_id AND p.kind='folder'
    AND p.system=new.system AND substr(new.path,1,length(p.path)+1)=p.path||'/'
    AND instr(substr(new.path,length(p.path)+2),'/')=0
)
BEGIN SELECT RAISE(ABORT,'invalid entries scope'); END;
CREATE TRIGGER entries_update BEFORE UPDATE OF parent_id ON entries
WHEN new.parent_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM entries p WHERE p.entry_id=new.parent_id AND p.kind='folder'
    AND p.system=new.system AND substr(new.path,1,length(p.path)+1)=p.path||'/'
    AND instr(substr(new.path,length(p.path)+2),'/')=0
)
BEGIN SELECT RAISE(ABORT,'invalid entries scope'); END;

CREATE TRIGGER metadata_insert BEFORE INSERT ON metadata
WHEN CASE (SELECT kind FROM entries WHERE entry_id=new.entry_id)
    WHEN 'game' THEN new.folder_link IS NOT NULL
    WHEN 'folder' THEN coalesce(new.sort_title,new.collection_sort_title,
        new.exclude_from_counts,new.emulator,new.screen) IS NOT NULL END
BEGIN SELECT RAISE(ABORT,'invalid metadata scope'); END;
CREATE TRIGGER metadata_update BEFORE UPDATE ON metadata
WHEN CASE (SELECT kind FROM entries WHERE entry_id=new.entry_id)
    WHEN 'game' THEN new.folder_link IS NOT NULL
    WHEN 'folder' THEN coalesce(new.sort_title,new.collection_sort_title,
        new.exclude_from_counts,new.emulator,new.screen) IS NOT NULL END
BEGIN SELECT RAISE(ABORT,'invalid metadata scope'); END;

CREATE TRIGGER activity_insert BEFORE INSERT ON activity
WHEN coalesce(new.plays,new.seconds) IS NOT NULL AND
    (SELECT kind FROM entries WHERE entry_id=new.entry_id)='folder'
BEGIN SELECT RAISE(ABORT,'invalid activity scope'); END;
CREATE TRIGGER activity_update BEFORE UPDATE ON activity
WHEN coalesce(new.plays,new.seconds) IS NOT NULL AND
    (SELECT kind FROM entries WHERE entry_id=new.entry_id)='folder'
BEGIN SELECT RAISE(ABORT,'invalid activity scope'); END;

CREATE TRIGGER edits_insert BEFORE INSERT ON edits
WHEN new.field <> 'lastplayed' AND
    (SELECT kind FROM entries WHERE entry_id=new.entry_id)='folder'
BEGIN SELECT RAISE(ABORT,'invalid edits scope'); END;
CREATE TRIGGER edits_update BEFORE UPDATE OF entry_id,field ON edits
WHEN new.field <> 'lastplayed' AND
    (SELECT kind FROM entries WHERE entry_id=new.entry_id)='folder'
BEGIN SELECT RAISE(ABORT,'invalid edits scope'); END;

CREATE TRIGGER pending_art_insert BEFORE INSERT ON pending_art
WHEN (SELECT kind FROM entries WHERE entry_id=new.entry_id)='folder'
BEGIN SELECT RAISE(ABORT,'invalid pending_art scope'); END;
CREATE TRIGGER pending_art_update BEFORE UPDATE OF entry_id ON pending_art
WHEN (SELECT kind FROM entries WHERE entry_id=new.entry_id)='folder'
BEGIN SELECT RAISE(ABORT,'invalid pending_art scope'); END;

CREATE TRIGGER collection_members_insert BEFORE INSERT ON collection_members
WHEN (SELECT kind FROM entries WHERE entry_id=new.entry_id)='folder'
BEGIN SELECT RAISE(ABORT,'invalid collection_members scope'); END;
CREATE TRIGGER collection_members_update BEFORE UPDATE OF entry_id ON collection_members
WHEN (SELECT kind FROM entries WHERE entry_id=new.entry_id)='folder'
BEGIN SELECT RAISE(ABORT,'invalid collection_members scope'); END;

CREATE TRIGGER playlist_discs_insert BEFORE INSERT ON playlist_discs
WHEN NOT EXISTS (
    SELECT 1 FROM entries p JOIN entries d ON p.system=d.system AND p.parent_id IS d.parent_id
    WHERE p.entry_id=new.playlist_id AND d.entry_id=new.disc_id AND p.kind='game' AND d.kind='game'
)
BEGIN SELECT RAISE(ABORT,'invalid playlist_discs scope'); END;
CREATE TRIGGER playlist_discs_update BEFORE UPDATE ON playlist_discs
WHEN NOT EXISTS (
    SELECT 1 FROM entries p JOIN entries d ON p.system=d.system AND p.parent_id IS d.parent_id
    WHERE p.entry_id=new.playlist_id AND d.entry_id=new.disc_id AND p.kind='game' AND d.kind='game'
)
BEGIN SELECT RAISE(ABORT,'invalid playlist_discs scope'); END;
