-- Private working catalog v3: add a single derived All Games order to v2.
-- A NULL policy means no complete index. A stale source fences every reader
-- until maintenance can publish eligibility, keys and anchors together.
CREATE TABLE browse_state (
    id INTEGER PRIMARY KEY CHECK(id=1),
    revision INTEGER NOT NULL DEFAULT 0 CHECK(revision>=0),
    policy BLOB
) STRICT;
INSERT INTO browse_state(id) VALUES(1);

CREATE TABLE browse_systems (
    system TEXT PRIMARY KEY REFERENCES systems,
    directory TEXT NOT NULL,
    dirty INTEGER NOT NULL DEFAULT 0 CHECK(dirty IN (0,1))
) STRICT, WITHOUT ROWID;

CREATE TABLE browse_order (
    sort_key BLOB PRIMARY KEY,
    entry_id INTEGER NOT NULL UNIQUE REFERENCES entries
) STRICT, WITHOUT ROWID;
CREATE TABLE browse_blocks (
    start_key BLOB PRIMARY KEY,
    size INTEGER NOT NULL CHECK(size>0)
) STRICT, WITHOUT ROWID;

-- Activity and enrichment affect cards, but normally not the ordering. A
-- publication may materialize or remove the previously implicit ROM title.
CREATE TRIGGER browse_cards AFTER UPDATE OF revision,published_through ON systems
WHEN new.revision<>old.revision OR new.published_through<>old.published_through
BEGIN
    UPDATE browse_state SET revision=revision+1 WHERE policy IS NOT NULL;
END;
