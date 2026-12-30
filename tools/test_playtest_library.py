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

    def test_multiple_exact_extensions_and_compression(self):
        for name in ['E.gg.zst', 'F.sms']:
            (self.games / name).touch()
        extensions = ['.nes', '.gg', '.sms']
        for invalid in [[], ['nes'], ['.nes', '.gg', '.sms', '.bad.zst']]:
            with self.assertRaises(ValueError):
                library.prepare(self.games, invalid, self.picks, 2, 600, [], self.output)
        for name in ['A.gg', 'E.sms.zst', 'G.GG', 'G.sf', 'G.gg.zst.zst']:
            (self.games / name).touch()
            with self.subTest(name=name), self.assertRaises(ValueError):
                library.prepare(self.games, extensions, self.picks, 2, 600, [], self.output)
            (self.games / name).unlink()
        self.assertEqual(library.prepare(self.games, extensions, self.picks, 2, 600, [], self.output), 4)

    def test_sg1000_excludes_only_the_disk_and_only_when_requested(self):
        folder = self.games.parent / 'sg'
        folder.mkdir()
        for filename in ['A.sg.zst', 'C.sg', 'D.sg', 'Disk.sf']:
            (folder / filename).touch()
        args = (folder, '.sg', self.picks, 2, 600, [], self.output)
        with self.assertRaises(ValueError):
            library.prepare(*args)
        with self.assertRaises(ValueError):
            library.prepare(self.games, '.nes', self.picks, 2, 600, [], self.output, skip_sf7000=True)
        self.assertEqual(library.prepare(*args, skip_sf7000=True), 1)
        boot = json.loads((self.output / 'boot.json').read_text())
        self.assertEqual(Path(boot['cases'][0]['content']).name, 'D.sg')

    def test_same_title_bundles_are_opt_in_and_only_count_cartridges(self):
        for title, suffix in [('Game (World)', '.md'), ('Other', '.md.zst')]:
            bundle = self.games / title
            bundle.mkdir()
            (bundle / (title + suffix)).touch()
        (self.games / 'Game (World)' / 'Game (World) (Lock-on).bin').touch()
        picks = [dict(game='Game (World)', id='pilot')]
        args = (self.games, ['.nes', '.md'], picks, 1, 600, [], self.output)
        with self.assertRaises(ValueError):
            library.prepare(*args)
        self.assertEqual(library.prepare(*args, bundles=True), 5)
        queue = playtest_campaign.cases(self.output / 'games.json')
        self.assertEqual(queue[0]['content'], self.games.resolve() / 'Game (World)' / 'Game (World).md')
        boot = json.loads((self.output / 'boot.json').read_text())
        self.assertEqual(Path(boot['cases'][-1]['content']), self.games.resolve() / 'Other' / 'Other.md.zst')

    def test_bundle_must_account_for_every_entry_without_following_links(self):
        bundle = self.games / 'E'
        bundle.mkdir()
        args = (self.games, '.nes', self.picks, 2, 600, [], self.output)
        with self.assertRaises(ValueError):
            library.prepare(*args, bundles=True)
        (bundle / 'E.nes').touch()
        for path in [bundle / 'Other.nes', bundle / 'E.nes.zst', bundle / 'Other (Lock-on).bin',
                     bundle / 'E.bin', self.games / 'E.nes']:
            path.touch()
            with self.subTest(path=path), self.assertRaises(ValueError):
                library.prepare(*args, bundles=True)
            path.unlink()
        for path, target in [(self.games / 'Link', bundle), (bundle / 'E (Lock-on).bin', 'E.nes'),
                             (bundle / 'E.nes', '../B.nes')]:
            path.unlink(missing_ok=True)
            path.symlink_to(target)
            with self.subTest(path=path), self.assertRaises(ValueError):
                library.prepare(*args, bundles=True)
            path.unlink()
        self.assertFalse(self.output.exists())

    def test_zero_picks_means_a_boot_only_library_not_an_empty_play_queue(self):
        self.assertEqual(library.prepare(self.games, '.nes', [], 0, 600, [], self.output), 4)
        self.assertFalse((self.output / 'games.json').exists())
        boot = json.loads((self.output / 'boot.json').read_text())
        self.assertCountEqual([Path(row['content']) for row in boot['cases']], self.games.resolve().iterdir())
        empty = self.games.parent / 'empty'
        empty.mkdir()
        with self.assertRaises(ValueError):
            library.prepare(empty, '.nes', [], 0, 600, [], empty / 'out')

    def test_cannot_overwrite_a_campaign(self):
        self.split()
        with self.assertRaises(FileExistsError):
            self.split()

    def test_system_selections(self):
        for system, count, pilot in [
            ('nes', 100, 'super-mario-bros'), ('snes', 100, 'super-mario-kart'),
            ('gb', 100, 'super-mario-land'), ('gbc', 100, 'tetris-dx'),
            ('gba', 100, 'sonic-advance'), ('genesis', 100, 'sonic-md'),
            ('sms', 60, 'alex-kidd'), ('gg', 60, 'sonic-gg'), ('sg1000', 40, 'star-jacker'),
            ('ng', 40, 'mslug'), ('psx', 40, 'crash-bandicoot'), ('dc', 40, 'gunbird-2'),
            ('segacd', 40, 'sonic-cd'),
        ]:
            with self.subTest(system=system):
                path = Path(__file__).with_name(f'{system}-playtests.json')
                names = json.loads(path.read_text())
                self.assertEqual(len(names), count)
                self.assertEqual(names[0]['id'], pilot)
                self.assertEqual(len({row['game'] for row in names}), count)
                self.assertEqual(len({row['id'] for row in names}), count)
                self.assertGreaterEqual(len({row['genre'] for row in names}), 8)
