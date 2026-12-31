"""Exercise the proposed working schema, not the flat SQLite sweep or a runtime importer."""

import sqlite3
import unittest
import xml.etree.ElementTree as ET

from test_schemas import SCHEMAS, validate


class CatalogTests(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.executescript((SCHEMAS / "catalog.sql").read_text())
        self.db.execute("INSERT INTO systems(system) VALUES ('gb')")

    def test_every_declared_field_is_storable_only_in_its_scope(self):
        schema = ET.parse(SCHEMAS / "gamelist.xsd")
        allowed = {}
        for kind in ("game", "folder"):
            decl = schema.find(f"{{*}}complexType[@name='{kind}']")
            allowed[kind] = {e.get("name"): e.get("type") for e in decl.findall("{*}all/{*}element")}
        examples = {"xs:string": "À & B\nLine two", "rating": "0.80", "timestamp": "19920229",
                    "flag": "true", "xs:nonNegativeInteger": "0007", "screen": "other",
                    "nonblank": "sub/A.gb", "lastPlayed": "20241231T235959"}
        types = allowed["game"] | allowed["folder"]
        for kind, fields in allowed.items():
            row = ET.Element(kind)
            for name, field_type in fields.items():
                ET.SubElement(row, name).text = examples[field_type]
            row.find("path").text = f"./{kind}"
            row.find("players").text = "1-4"
            validate("gamelist", b"<gameList>" + ET.tostring(row) + b"</gameList>")
            values = {e.tag: e.text for e in row}
            values["path"] = kind
            columns = ", ".join(f'"{name}"' for name in values)
            params = ", ".join("?" for _ in values)
            self.db.execute(f"INSERT INTO entries(system, kind, {columns}) VALUES ('gb', ?, {params})",
                            [kind, *values.values()])
            saved = self.db.execute(f"SELECT {columns} FROM entries WHERE kind=?", (kind,)).fetchone()
            self.assertEqual(saved, tuple(values.values()))
            for name in types.keys() - fields.keys():
                with self.subTest(kind=kind, field=name), self.assertRaises(sqlite3.IntegrityError):
                    self.db.execute(f'UPDATE entries SET "{name}"=? WHERE kind=?',
                                    (examples[types[name]], kind))

    def test_system_settings_are_distinct_from_game_overrides(self):
        label = b'<alternativeEmulator><label>System</label></alternativeEmulator>'
        body = (b'<launchOnOtherScreen>false</launchOnOtherScreen>'
                b'<game><path>./A.gb</path><altemulator>Game</altemulator><screen>other</screen></game>')
        for xml in (label + b'<gameList>' + body + b'</gameList>',
                    b'<gameList>' + label + body + b'</gameList>'):
            root = validate('gamelist', xml)
            self.db.execute("UPDATE systems SET xml_state='present', xml_hash=zeroblob(32), "
                            "alternative_emulator_label=?, launch_on_other_screen=?",
                            (root.findtext('alternativeEmulator/label'), root.findtext('launchOnOtherScreen')))
            self.db.execute("INSERT INTO entries(system, path, kind, in_xml, altemulator, screen) "
                            "VALUES ('gb', 'A.gb', 'game', 1, ?, ?)",
                            (root.findtext('game/altemulator'), root.findtext('game/screen')))
            saved = self.db.execute("SELECT alternative_emulator_label, launch_on_other_screen, "
                                    "altemulator, screen FROM systems JOIN entries USING(system)")
            self.assertEqual(saved.fetchall(), [('System', 'false', 'Game', 'other')])
            self.db.execute("DELETE FROM entries")

    def test_discovery_and_xml_membership_are_independent(self):
        self.db.executescript("""
            UPDATE systems SET xml_state='present', xml_hash=zeroblob(32);
            INSERT INTO entries(system, path, kind, present) VALUES ('gb', 'New.gb', 'game', 1);
            INSERT INTO entries(system, path, kind, present, in_xml, favorite) VALUES
                ('gb', 'Gone.gb', 'game', 0, 1, 'true'),
                ('gb', 'New.gb', 'folder', 0, 1, 'true');
        """)
        self.assertEqual(self.db.execute("SELECT path, kind FROM entries WHERE present=1").fetchall(),
                         [('New.gb', 'game')])
        self.db.execute("UPDATE entries SET present=1 WHERE path='Gone.gb'")
        self.assertEqual(self.db.execute("SELECT path, in_xml, favorite FROM entries "
                                         "WHERE present=1 ORDER BY path").fetchall(),
                         [('Gone.gb', 1, 'true'), ('New.gb', 0, None)])
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE entries SET present=1 WHERE path='New.gb' AND kind='folder'")

    def test_recent_index_covers_played_games_even_without_timestamps(self):
        self.db.executemany("INSERT INTO entries(system, path, kind, playcount, lastplayed) "
                            "VALUES ('gb', ?, 'game', ?, ?)",
                            [('A', '007', None), ('B', '000', '0'), ('C', 'oops', None), ('D', None, '0')])
        # Force this index to establish that it covers all candidates. The Rust
        # reader, not SQLite coercion, checks for a positive count before LIMIT.
        candidates = self.db.execute("SELECT path, playcount, coalesce(lastplayed, '0') "
                                     "FROM entries INDEXED BY recent WHERE kind='game' "
                                     "AND playcount IS NOT NULL ORDER BY path")
        self.assertEqual(candidates.fetchall(), [('A', '007', '0'), ('B', '000', '0'), ('C', 'oops', '0')])

    def test_artwork_waits_for_its_text_revision_not_a_later_activity_save(self):
        self.db.executescript("""
            UPDATE systems SET xml_state='missing', revision=1;
            INSERT INTO entries(system, path, kind, name) VALUES ('gb', 'A.gb', 'game', 'Example');
            INSERT INTO edits(system, revision, path, kind, field, operation, value)
                VALUES ('gb', 1, 'A.gb', 'game', 'name', 'fill', 'Example');
            INSERT INTO pending_art(system, path, fill_revision, description_hash, remote)
                VALUES ('gb', 'A.gb', 1, zeroblob(32), 'image.webp');
            UPDATE systems SET revision=2;
            UPDATE entries SET favorite='true';
            INSERT INTO edits(system, revision, path, kind, field, operation, value)
                VALUES ('gb', 2, 'A.gb', 'game', 'favorite', 'set', 'true');
        """)
        ready = "SELECT path FROM pending_art JOIN systems USING(system) WHERE fill_revision <= published_through"
        self.assertEqual(self.db.execute(ready).fetchall(), [])
        with self.db:
            self.db.execute("UPDATE systems SET xml_state='present', xml_hash=zeroblob(32), published_through=1")
            self.db.execute("UPDATE entries SET in_xml=1")
            self.db.execute("DELETE FROM edits WHERE revision=1")
        self.assertEqual(self.db.execute(ready).fetchall(), [('A.gb',)])

    def test_publication_can_acknowledge_a_prefix_without_losing_newer_work(self):
        self.db.executescript("""
            UPDATE systems SET xml_state='missing', revision=1;
            INSERT INTO entries(system, path, kind, present, playcount)
                VALUES ('gb', 'A.gb', 'game', 1, '1');
            INSERT INTO edits(system, revision, path, kind, field, operation, value)
                VALUES ('gb', 1, 'A.gb', 'game', 'playcount', 'add', '1');
            UPDATE systems SET prepared_through=1, prepared_hash=zeroblob(32), generation=1;
            UPDATE systems SET revision=2;
            UPDATE entries SET playcount='2';
            INSERT INTO systems(system, xml_state, revision) VALUES ('nes', 'missing', 1);
            INSERT INTO entries(system, path, kind, present, favorite) VALUES
                ('gb', 'B.gb', 'game', 1, 'true'), ('nes', 'C.nes', 'game', 1, 'true');
            INSERT INTO edits(system, revision, path, kind, field, operation, value) VALUES
                ('gb', 2, 'A.gb', 'game', 'playcount', 'add', '1'),
                ('gb', 2, 'B.gb', 'game', 'favorite', 'set', 'true'),
                ('nes', 1, 'C.nes', 'game', 'favorite', 'set', 'true');
        """)
        for statement in ("DELETE FROM entries", "UPDATE systems SET prepared_hash=NULL",
                          "UPDATE systems SET prepared_through=3", "UPDATE edits SET operation='add'"):
            with self.subTest(statement=statement), self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(statement)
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
            self.db.execute("UPDATE entries SET in_xml=1 WHERE system='gb' AND path='A.gb' AND kind='game'")
        self.assertEqual(self.db.execute(refresh, (1,)).rowcount, 0)
        self.assertEqual(self.db.execute("SELECT system, revision, path FROM edits ORDER BY system, path").fetchall(),
                         [('gb', 2, 'A.gb'), ('gb', 2, 'B.gb'), ('nes', 1, 'C.nes')])
        self.assertEqual(self.db.execute("SELECT path, in_xml, playcount FROM entries ORDER BY path").fetchall(),
                         [('A.gb', 1, '2'), ('B.gb', 0, None), ('C.nes', 0, None)])
        self.assertEqual(self.db.execute("SELECT system, revision, published_through FROM systems "
                                         "ORDER BY system").fetchall(), [('gb', 2, 1), ('nes', 1, 0)])
        self.assertEqual(self.db.execute("PRAGMA integrity_check").fetchone(), ('ok',))


if __name__ == "__main__":
    unittest.main()
