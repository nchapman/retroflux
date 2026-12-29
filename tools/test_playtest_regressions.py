"""The public corpus must be complete without any local recordings or ROMs."""

from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import playtest_regressions as regressions


ROOT = Path(__file__).resolve().parents[1]


class RegressionTests(unittest.TestCase):
    def test_published_inputs_match_the_reviewed_selections(self):
        for system in ('nes', 'snes', 'gb', 'gbc'):
            with self.subTest(system=system):
                source = ROOT / 'regressions' / system
                picks = regressions.read(ROOT / 'tools' / f'{system}-playtests.json')
                gameplay = regressions.read(source / 'gameplay.json')
                boot = regressions.read(source / 'boot.json')
                pins = regressions.read(source / 'baseline.json')
                regressions.validate_split(gameplay, boot)
                self.assertEqual(gameplay, regressions.portable(gameplay, True))
                self.assertEqual(boot, regressions.portable(boot, False))
                self.assertEqual(boot['frames'], 600)
                self.assertEqual(set(pins['boot_checksums']), {r['id'] for r in boot['cases']})
                self.assertEqual(set(pins['reviewed']), {p['id'] for p in picks})
                hashes = {}
                for row, pick in zip(gameplay['cases'], picks, strict=True):
                    self.assertEqual(row['id'], pick['id'])
                    self.assertEqual(Path(row['content']).name.removesuffix('.zst').rsplit('.', 1)[0],
                                     pick['game'])
                    hashes[row['id']] = regressions.checksum(source / row['recording'])
                self.assertEqual(hashes, pins['recordings_sha256'])

    def test_only_cartridge_filename_survives_and_split_cannot_overlap(self):
        plan = dict(reference_options=[], cases=[dict(id='play', content='/private/one.nes',
                    recording='recordings/play.rfr', milestones=[dict(frame=1, label='jump')])])
        game = regressions.portable(plan, True)
        self.assertEqual(game['cases'][0]['content'], 'roms/one.nes')
        boot = regressions.portable(dict(reference_options=[], cases=[dict(id='boot', content='one.nes')]), False)
        with self.assertRaisesRegex(ValueError, 'duplicate content'):
            regressions.validate_split(game, boot)
        plan['cases'][0]['recording'] = '../private.rfr'
        with self.assertRaisesRegex(ValueError, 'recordings/'):
            regressions.portable(plan, True)

    def test_changed_recording_is_rejected_before_running_a_core(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            out = root / 'output'
            out.mkdir()
            (root / 'recordings').mkdir()
            (root / 'recordings/play.rfr').write_bytes(b'changed')
            regressions.write_json(root / 'gameplay.json', dict(reference_options=[], cases=[
                dict(id='play', content='roms/a.nes', recording='recordings/play.rfr', milestones=[1])]))
            regressions.write_json(root / 'boot.json', dict(reference_options=[], cases=[
                dict(id='boot', content='roms/b.nes')]))
            regressions.write_json(root / 'baseline.json', dict(reviewed={'play': 'pin'},
                recordings_sha256={'play': '0' * 64}, boot_checksums={'boot': None}))
            with self.assertRaisesRegex(ValueError, 'recording checksum mismatch'):
                regressions.restore(root, out, root, root / 'missing-core', 1)
