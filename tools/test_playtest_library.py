"""The play queue and no-input boot plan must partition the whole library."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import playtest_campaign
import playtest_library as library


class LibraryTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.games = root / 'games'
        self.games.mkdir()
        self.output = root / 'trial'
        for name in ['A.nes.zst', 'B.nes', 'C.nes', 'D.nes.zst']:
            (self.games / name).touch()
        self.picks = [{'game': 'C', 'id': 'pilot'}, {'game': 'A', 'id': 'other'}]

    def split(self):
        library.prepare(self.games, '.nes', self.picks, 2, 600, ['timing=stock'], self.output)

    def test_every_game_once_pilot_first_and_stable_boot_ids(self):
        self.split()
        queue = playtest_campaign.cases(self.output / 'games.json')
        self.assertEqual([row['id'] for row in queue], ['pilot', 'other'])
        boot = json.loads((self.output / 'boot.json').read_text())
        self.assertEqual(boot['frames'], 600)
        self.assertEqual(boot['reference_options'], ['timing=stock'])
        self.assertEqual([Path(row['content']).name for row in boot['cases']], ['B.nes', 'D.nes.zst'])
        paths = [Path(row['content']) for row in queue + boot['cases']]
        self.assertCountEqual(paths, self.games.resolve().iterdir())
        (self.games / '0.nes').touch()
        self.output = self.output.with_name('another')
        self.split()
        expanded = json.loads((self.output / 'boot.json').read_text())
        self.assertEqual(expanded['cases'][1:], boot['cases'])

    def test_missing_duplicate_or_wrong_count_never_publishes_a_partial_queue(self):
        for picks in [[], self.picks[:1], [*self.picks, self.picks[0]],
                      [self.picks[0], {'game': 'C', 'id': 'another'}],
                      [self.picks[0], {'game': 'D', 'id': 'pilot'}],
                      [self.picks[0], {'game': 'Missing', 'id': 'bad'}]]:
            with self.subTest(picks=picks), self.assertRaises(ValueError):
                library.prepare(self.games, '.nes', picks, 2, 600, [], self.output)
            self.assertFalse(self.output.exists())

    def test_ambiguous_or_unexpected_content_is_not_silently_dropped(self):
        for name in ['A.nes', 'wrong.zip', 'D.NES']:
            extra = self.games / name
            extra.touch()
            with self.assertRaises(ValueError):
                self.split()
            extra.unlink()
        (self.games / 'link.nes').symlink_to('B.nes')
        with self.assertRaises(ValueError):
            self.split()

    def test_cannot_overwrite_a_campaign(self):
        self.split()
        with self.assertRaises(FileExistsError):
            self.split()

    def test_console_selections(self):
        for system, pilot in [('nes', 'super-mario-bros'), ('snes', 'super-mario-kart'),
                              ('gb', 'super-mario-land'), ('gbc', 'tetris-dx')]:
            with self.subTest(system=system):
                path = Path(__file__).with_name(f'{system}-playtests.json')
                names = json.loads(path.read_text())
                self.assertEqual(len(names), 100)
                self.assertEqual(names[0]['id'], pilot)
                self.assertEqual(len({row['game'] for row in names}), 100)
                self.assertEqual(len({row['id'] for row in names}), 100)
                self.assertGreaterEqual(len({row['genre'] for row in names}), 8)
