"""The public corpus must be complete without any local recordings or ROMs."""

import json
from pathlib import Path
from subprocess import CompletedProcess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import playtest_regressions as regressions


ROOT = Path(__file__).resolve().parents[1]


class RegressionTests(unittest.TestCase):
    def test_published_inputs_match_the_reviewed_selections(self):
        for system in regressions.CANDIDATE_OPTIONS:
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
                self.assertEqual(len(set(hashes.values())), len(picks))

    def test_game_gear_boot_modes_partition_the_library_without_changing_pins(self):
        gg = dict(id='handheld', content='roms/one.gg.zst')
        sms = dict(id='compat', content='roms/two.sms')
        plan = dict(cases=[gg, sms], frames=600, reference_options=['region=usa'])
        normal, compat = regressions.boot_groups('gg', plan)
        self.assertIn('retroflux_genesis_system=gg', normal[1])
        self.assertIn('retroflux_genesis_system=gg-sms', compat[1])
        self.assertEqual(normal[2], dict(plan, cases=[gg]))
        self.assertEqual(compat[2], dict(plan, cases=[sms]))
        self.assertEqual(plan['cases'], [gg, sms])
        with self.assertRaisesRegex(ValueError, 'extension'):
            regressions.boot_groups('gg', dict(cases=[gg, dict(content='roms/other.md')]))

    def test_compare_runs_boot_after_gameplay_differences_and_preserves_blocked_status(self):
        work = ROOT / 'regressions' / 'nes'

        def lab(argv, stdout):
            self.assertIn('retroflux_nes_audio=reference', argv)
            code = 1 if argv[1] == 'suite' else 2
            return CompletedProcess(argv, code, stdout=json.dumps(dict(exit_code=code)).encode())

        with patch.object(regressions.subprocess, 'run', side_effect=lab) as run:
            with self.assertRaisesRegex(ValueError, 'selected system'):
                regressions.compare(work, 'snes', 'reference', 'candidate', 2)
            run.assert_not_called()
            reports = regressions.compare(work, 'nes', 'reference', 'candidate', 2)
        self.assertEqual(reports, {'gameplay': {'exit_code': 1}, 'boot': {'exit_code': 2}})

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

    def test_bundle_boot_preserves_compression_and_cannot_overlap_flat_game(self):
        boot = regressions.portable(dict(reference_options=[], cases=[dict(
            id='boot', content='/private/One/One.md.zst')]), False, bundles=True)
        self.assertEqual(boot['cases'][0]['content'], 'roms/One/One.md.zst')
        self.assertEqual(regressions.portable(boot, False), boot)
        game = dict(reference_options=[], cases=[dict(id='play', content='roms/One.md.zst')])
        with self.assertRaisesRegex(ValueError, 'duplicate content'):
            regressions.validate_split(game, boot)

    def test_restore_only_accepts_exact_portable_bundle_paths(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            library = root / 'relocated'
            bundle = library / 'Game (World)'
            bundle.mkdir(parents=True)
            cartridge = bundle / 'Game (World).md'
            cartridge.touch()
            (library / 'Other.md.zst').touch()
            out = root / 'output'
            out.mkdir()
            (root / 'recordings').mkdir()
            recording = root / 'recordings/play.rfr'
            recording.write_bytes(b'reviewed')
            gameplay = regressions.portable(dict(reference_options=[], cases=[dict(
                id='play', content='/private/library/Game (World)/Game (World).md',
                recording='recordings/play.rfr', milestones=[1])]), True, bundles=True)
            expected = 'roms/Game (World)/Game (World).md'
            self.assertEqual(gameplay['cases'][0]['content'], expected)
            boot = regressions.portable(dict(reference_options=[], cases=[dict(
                id='boot', content='/private/library/Other.md.zst')]), False, bundles=True)
            self.assertEqual(boot['cases'][0]['content'], 'roms/Other.md.zst')
            regressions.write_json(root / 'boot.json', boot)
            regressions.write_json(root / 'baseline.json', dict(reviewed={'play': 'pin'},
                recordings_sha256={'play': regressions.checksum(recording)}, boot_checksums={'boot': None}))
            with patch.object(regressions.subprocess, 'run') as run:
                for invalid in ['roms/../...md', 'roms/Other/Game (World).md', '/private/Game.md',
                                'roms/extra/Game (World)/Game (World).md', r'roms/..\outside.md']:
                    gameplay['cases'][0]['content'] = invalid
                    regressions.write_json(root / 'gameplay.json', gameplay)
                    with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                        regressions.restore(root, out, library, root / 'missing-core', 1)
                gameplay['cases'][0]['content'] = expected
                regressions.write_json(root / 'gameplay.json', gameplay)
                bundle.rename(root / 'outside')
                bundle.symlink_to(root / 'outside')
                with self.assertRaises(ValueError):
                    regressions.restore(root, out, library, root / 'missing-core', 1)
                bundle.unlink()
                (root / 'outside').rename(bundle)
                asset = bundle / 'Game (World) (Lock-on).bin'
                asset.symlink_to(cartridge)
                with self.assertRaises(ValueError):
                    regressions.restore(root, out, library, root / 'missing-core', 1)
                asset.unlink()
                asset.touch()
                run.assert_not_called()
                regressions.restore(root, out, library, root / 'missing-core', 1)
                run.assert_called_once()
            self.assertEqual(regressions.read(out / 'gameplay.json'), gameplay)
            self.assertTrue((out / expected).samefile(cartridge))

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
