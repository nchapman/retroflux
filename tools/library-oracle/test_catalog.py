"""Exercise the working catalog's storage and publication invariants."""

import sqlite3
import unittest

from test_schemas import SCHEMAS


class CatalogTests(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.executescript((SCHEMAS / "catalog.sql").read_text())
        self.db.execute("INSERT INTO systems(system) VALUES ('gb')")

    def assert_rejected(self, *statements):
        for statement in statements:
            with self.subTest(statement=statement), self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(statement)

    def test_binding_is_a_singleton_with_three_required_roots(self):
        self.db.execute("INSERT INTO binding(id, roms, data, state) VALUES (1, x'01', x'02', x'03')")
        self.assert_rejected(
            "INSERT INTO binding(id, roms, data, state) VALUES (2, x'04', x'05', x'06')",
            "UPDATE binding SET roms=NULL",
            "UPDATE binding SET data=NULL",
            "UPDATE binding SET state=NULL",
        )

    def test_edits_always_have_a_replayable_prior_value(self):
        self.db.execute("INSERT INTO entries(entry_id, system, path, kind) VALUES (1, 'gb', 'A.gb', 'game')")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO edits(system, revision, entry_id, field, operation, value) "
                            "VALUES ('gb', 1, 1, 'playcount', 'add', '1')")

    def test_system_settings_are_distinct_from_game_overrides(self):
        self.db.executescript("""
            UPDATE systems SET xml_state='present', xml_hash=zeroblob(32),
                alternative_emulator_label='System', launch_on_other_screen='false';
            INSERT INTO entries(entry_id, system, path, kind, in_xml) VALUES (1, 'gb', 'A.gb', 'game', 1);
            INSERT INTO metadata(entry_id, emulator, screen) VALUES (1, 'Game', 'other');
        """)
        saved = self.db.execute("SELECT alternative_emulator_label, launch_on_other_screen, emulator, screen "
                                "FROM systems JOIN entries USING(system) JOIN metadata USING(entry_id)")
        self.assertEqual(saved.fetchall(), [('System', 'false', 'Game', 'other')])

    def test_metadata_activity_and_journal_scope(self):
        self.db.executescript("""
            INSERT INTO entries(entry_id, system, path, kind) VALUES
                (1, 'gb', 'A.gb', 'game'), (2, 'gb', 'sub', 'folder');
        """)
        self.assert_rejected(
            "INSERT INTO metadata(entry_id, folder_link) VALUES (1, 'A.gb')",
            "INSERT INTO metadata(entry_id, sort_title) VALUES (2, 'A')",
            "INSERT INTO activity(entry_id, plays) VALUES (2, zeroblob(8))",
            "INSERT INTO edits(system, revision, entry_id, field, operation, before_value, value) "
            "VALUES ('gb', 1, 2, 'favorite', 'set', 'false', 'true')",
            "INSERT INTO pending_art(entry_id, fill_revision, description_hash, remote) "
            "VALUES (2, 1, zeroblob(32), 'image.webp')",
        )
        self.db.executescript("""
            INSERT INTO metadata(entry_id, folder_link) VALUES (2, 'sub/A.gb');
            INSERT INTO metadata(entry_id, sort_title) VALUES (1, 'A');
            INSERT INTO activity(entry_id, favorite, last_played) VALUES (2, 1, '20241231T235959');
            INSERT INTO edits(system, revision, entry_id, field, operation, before_value, value)
                VALUES ('gb', 1, 2, 'lastplayed', 'set', '0', '20241231T235959');
        """)
        self.assert_rejected(
            "UPDATE metadata SET folder_link='A.gb' WHERE entry_id=1",
            "UPDATE metadata SET emulator='Game' WHERE entry_id=2",
            "UPDATE metadata SET rating=1.5 WHERE entry_id=1",
            "UPDATE activity SET seconds=zeroblob(8)",
            "UPDATE activity SET favorite=2",
            "UPDATE edits SET field='playtime', operation='add', value='1'",
        )

    def test_parent_is_the_immediate_folder_in_the_same_system(self):
        self.db.executescript("""
            INSERT INTO systems(system) VALUES ('nes');
            INSERT INTO entries(entry_id, system, path, kind) VALUES
                (1, 'gb', 'sub', 'folder'), (2, 'nes', 'sub', 'folder'), (3, 'gb', 'A.gb', 'game');
            INSERT INTO entries(entry_id, system, path, kind, parent_id)
                VALUES (4, 'gb', 'sub/A.gb', 'game', 1);
        """)
        insert = "INSERT INTO entries(system, path, kind, parent_id) VALUES "
        self.assert_rejected(
            insert + "('gb', 'sub/B.gb', 'game', 2)",
            insert + "('gb', 'other/B.gb', 'game', 1)",
            insert + "('gb', 'sub/deeper/B.gb', 'game', 1)",
            insert + "('gb', 'A.gb/B.gb', 'game', 3)",
            "UPDATE entries SET parent_id=2 WHERE entry_id=4",
            "UPDATE entries SET path='other' WHERE entry_id=1",
        )

    def test_collections_span_systems_but_playlists_and_edits_do_not(self):
        self.db.executescript("""
            INSERT INTO systems(system) VALUES ('nes');
            INSERT INTO entries(entry_id, system, path, kind, parent_id, present) VALUES
                (1, 'gb', 'sub', 'folder', NULL, 1), (2, 'gb', 'sub/A.gb', 'game', 1, 1),
                (3, 'gb', 'A.m3u', 'game', NULL, 1), (4, 'gb', 'A.gb', 'game', NULL, 1),
                (5, 'gb', 'B.m3u', 'game', NULL, 1), (6, 'nes', 'C.nes', 'game', NULL, 0);
            INSERT INTO collections(collection_id, name) VALUES (1, 'Mix');
            INSERT INTO collection_members(collection_id, entry_id) VALUES (1, 4), (1, 6);
            INSERT INTO playlist_discs(playlist_id, disc_id) VALUES (3, 4), (5, 4);
        """)
        self.assert_rejected(
            "INSERT INTO collection_members(collection_id, entry_id) VALUES (1, 4)",
            "INSERT INTO collection_members(collection_id, entry_id) VALUES (1, 1)",
            "UPDATE collection_members SET entry_id=1 WHERE entry_id=6",
            "INSERT INTO playlist_discs(playlist_id, disc_id) VALUES (3, 6)",
            "INSERT INTO playlist_discs(playlist_id, disc_id) VALUES (3, 2)",
            "INSERT INTO playlist_discs(playlist_id, disc_id) VALUES (3, 3)",
            "INSERT INTO playlist_discs(playlist_id, disc_id) VALUES (1, 4)",
            "UPDATE playlist_discs SET disc_id=1 WHERE playlist_id=3",
            "INSERT INTO edits(system, revision, entry_id, field, operation, before_value, value) "
            "VALUES ('gb', 1, 6, 'playcount', 'add', '0', '1')",
        )

    def test_discovery_and_xml_membership_are_independent(self):
        self.db.executescript("""
            UPDATE systems SET xml_state='present', xml_hash=zeroblob(32);
            INSERT INTO entries(entry_id, system, path, kind, present, in_xml) VALUES
                (1, 'gb', 'New.gb', 'game', 1, 0), (2, 'gb', 'Gone.gb', 'game', 0, 1),
                (3, 'gb', 'New.gb', 'folder', 0, 1);
            INSERT INTO activity(entry_id, favorite) VALUES (2, 1), (3, 1);
        """)
        self.assertEqual(self.db.execute("SELECT path, kind FROM entries WHERE present=1").fetchall(),
                         [('New.gb', 'game')])
        self.db.execute("UPDATE entries SET present=1 WHERE path='Gone.gb'")
        self.assertEqual(self.db.execute("SELECT path, in_xml, favorite FROM entries LEFT JOIN activity "
                                         "USING(entry_id) WHERE present=1 ORDER BY path").fetchall(),
                         [('Gone.gb', 1, 1), ('New.gb', 0, None)])
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE entries SET present=1 WHERE path='New.gb' AND kind='folder'")

    def test_recent_index_and_unsigned_counter_order(self):
        rows = [('Z', 7, None), ('A', 2**64 - 1, '0'), ('B', 0, '20241231T235959'),
                ('C', 2**63, '20240101T000000'), ('D', 2**63 - 1, '20240201T000000'),
                ('E', None, '20241231T235959')]
        for entry_id, (path, plays, timestamp) in enumerate(rows, 1):
            self.db.execute("INSERT INTO entries(entry_id, system, path, kind) VALUES (?, 'gb', ?, 'game')",
                            (entry_id, path))
            self.db.execute("INSERT INTO activity(entry_id, plays, last_played) VALUES (?, ?, ?)",
                            (entry_id, plays.to_bytes(8, 'big') if plays is not None else None, timestamp))
        recent = self.db.execute("SELECT path FROM activity INDEXED BY recent JOIN entries USING(entry_id) "
                                 "WHERE plays > x'0000000000000000' ORDER BY coalesce(last_played,'0') DESC, path")
        self.assertEqual(recent.fetchall(), [('D',), ('C',), ('A',), ('Z',)])
        ordered = self.db.execute("SELECT path FROM activity JOIN entries USING(entry_id) "
                                  "WHERE plays IS NOT NULL ORDER BY plays")
        self.assertEqual(ordered.fetchall(), [('B',), ('Z',), ('D',), ('C',), ('A',)])
        self.assert_rejected("UPDATE activity SET plays=zeroblob(7)", "UPDATE activity SET seconds=zeroblob(9)")

    def test_artwork_waits_for_its_text_revision_not_a_later_activity_save(self):
        self.db.executescript("""
            UPDATE systems SET xml_state='missing', revision=1;
            INSERT INTO entries(entry_id, system, path, kind) VALUES
                (1, 'gb', 'A.gb', 'game'), (2, 'gb', 'sub', 'folder');
            INSERT INTO metadata(entry_id, title) VALUES (1, 'Example');
            INSERT INTO edits(system, revision, entry_id, field, operation, before_value, value)
                VALUES ('gb', 1, 1, 'name', 'fill', '', 'Example');
            INSERT INTO pending_art(entry_id, fill_revision, description_hash, remote)
                VALUES (1, 1, zeroblob(32), 'image.webp');
            UPDATE systems SET revision=2;
            INSERT INTO activity(entry_id, favorite) VALUES (1, 1);
            INSERT INTO edits(system, revision, entry_id, field, operation, before_value, value)
                VALUES ('gb', 2, 1, 'favorite', 'set', 'false', 'true');
        """)
        self.assert_rejected("UPDATE pending_art SET entry_id=2", "UPDATE pending_art SET description_hash=x'00'")
        ready = ("SELECT path FROM pending_art JOIN entries USING(entry_id) JOIN systems USING(system) "
                 "WHERE fill_revision <= published_through")
        self.assertEqual(self.db.execute(ready).fetchall(), [])
        with self.db:
            self.db.execute("UPDATE systems SET xml_state='present', xml_hash=zeroblob(32), published_through=1")
            self.db.execute("UPDATE entries SET in_xml=1 WHERE entry_id=1")
            self.db.execute("DELETE FROM edits WHERE revision=1")
        self.assertEqual(self.db.execute(ready).fetchall(), [('A.gb',)])

    def test_publication_can_acknowledge_a_prefix_without_losing_newer_work(self):
        self.db.executescript("""
            UPDATE systems SET xml_state='missing', revision=1;
            INSERT INTO entries(entry_id, system, path, kind, present) VALUES (1, 'gb', 'A.gb', 'game', 1);
            INSERT INTO activity(entry_id, plays) VALUES (1, x'0000000000000001');
            INSERT INTO edits(system, revision, entry_id, field, operation, before_value, value)
                VALUES ('gb', 1, 1, 'playcount', 'add', '0', '1');
            UPDATE systems SET prepared_through=1, prepared_hash=zeroblob(32), generation=1;
            UPDATE systems SET revision=2;
            UPDATE activity SET plays=x'0000000000000002';
            INSERT INTO systems(system, xml_state, revision) VALUES ('nes', 'missing', 1);
            INSERT INTO entries(entry_id, system, path, kind, present) VALUES
                (2, 'gb', 'B.gb', 'game', 1), (3, 'nes', 'C.nes', 'game', 1);
            INSERT INTO activity(entry_id, favorite) VALUES (2, 1), (3, 1);
            INSERT INTO edits(system, revision, entry_id, field, operation, before_value, value) VALUES
                ('gb', 2, 1, 'playcount', 'add', '1', '1'),
                ('gb', 2, 2, 'favorite', 'set', 'false', 'true'),
                ('nes', 1, 3, 'favorite', 'set', 'false', 'true');
        """)
        self.assert_rejected(
            "DELETE FROM entries",
            "UPDATE systems SET prepared_hash=NULL WHERE system='gb'",
            "UPDATE systems SET prepared_through=3 WHERE system='gb'",
            "UPDATE edits SET operation='add'",
        )
        refresh = ("UPDATE systems SET generation=generation+1 WHERE system='gb' AND generation=? "
                   "AND prepared_through IS NULL")
        self.assertEqual(self.db.execute(refresh, (1,)).rowcount, 0)
        with self.db:
            ack = self.db.execute("""
                UPDATE systems SET xml_state='present', xml_hash=prepared_hash,
                    published_through=prepared_through, prepared_through=NULL, prepared_hash=NULL,
                    generation=generation+1 WHERE system='gb' AND generation=1 AND prepared_through=1
            """)
            self.assertEqual(ack.rowcount, 1)
            self.db.execute("DELETE FROM edits WHERE system='gb' AND revision <= "
                            "(SELECT published_through FROM systems WHERE system='gb')")
            self.db.execute("UPDATE entries SET in_xml=1 WHERE entry_id=1")
        self.assertEqual(self.db.execute(refresh, (1,)).rowcount, 0)
        pending = self.db.execute("SELECT system, revision, path, before_value FROM edits "
                                  "JOIN entries USING(system, entry_id) ORDER BY system, path")
        self.assertEqual(pending.fetchall(), [('gb', 2, 'A.gb', '1'), ('gb', 2, 'B.gb', 'false'),
                                              ('nes', 1, 'C.nes', 'false')])
        current = self.db.execute("SELECT path, in_xml, plays, favorite FROM entries "
                                  "JOIN activity USING(entry_id) ORDER BY path")
        self.assertEqual(current.fetchall(), [('A.gb', 1, (2).to_bytes(8, 'big'), None),
                                              ('B.gb', 0, None, 1), ('C.nes', 0, None, 1)])
        self.assertEqual(self.db.execute("SELECT system, revision, published_through FROM systems "
                                         "ORDER BY system").fetchall(), [('gb', 2, 1), ('nes', 1, 0)])
        self.assertEqual(self.db.execute("PRAGMA integrity_check").fetchone(), ('ok',))


if __name__ == "__main__":
    unittest.main()
