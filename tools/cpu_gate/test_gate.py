# SPDX-License-Identifier: MIT
"""Public gate boundaries. No sibling checkout or private configuration required."""

from contextlib import redirect_stderr
from io import StringIO
import json
from pathlib import Path
from unittest.mock import patch
import subprocess
import tempfile
import unittest

from .__main__ import MATRIX, archive, gameplay, parse_args, workload_bytes
from .counters import counts
from .replay import check_pin, git, replay, sample
from .test_build import commit, write


class GateTests(unittest.TestCase):
    def test_matrix_requires_cpu_work_even_on_boards_with_bar_fixtures(self):
        self.assertEqual(set(MATRIX), {'gb', 'gba', 'genesis', 'nes', 'snes', 'psx', 'dc', 'ng'})
        self.assertEqual(MATRIX['dc']['probes'], ['dc/sh4', 'dc/arm7'])
        self.assertEqual(MATRIX['ng']['probes'], ['ng/m68k-z80'])
        cpus = [cpu for row in MATRIX.values() for cpu in row['cpus']]
        self.assertEqual(len(set(cpus)), 10)
        for row in MATRIX.values():
            self.assertRegex(row['revision'], '^[a-f0-9]{40}$')
            self.assertTrue(row['probes'])

    def test_replay_needs_explicit_authorization_and_a_full_comparison(self):
        for args in [['verify', '--base', 'HEAD'], ['verify', '--trusted-local'],
                     ['verify', '--trusted-local', '--base', 'HEAD', '--guest', 'gb'],
                     ['bench', '--workload', 'file'], ['bench', '--pairs', '1']]:
            with self.subTest(args=args), redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                parse_args(args)
        verify = parse_args(['verify', '--trusted-local', '--base', 'old'])
        self.assertIsNone(verify.guest)
        self.assertEqual(parse_args(['bench']).base, 'HEAD')

    def test_only_native_workload_guests_accept_timing_samples(self):
        for guest in ('gb', 'gba', 'genesis', 'nes', 'snes'):
            args = parse_args(['bench', '--guest', guest, '--workload', 'file'])
            self.assertEqual(args.workload, Path('file'))
        for guest in ('psx', 'dc', 'ng'):
            with self.subTest(guest=guest), redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                parse_args(['bench', '--guest', guest, '--workload', 'file'])

    def test_native_samples_select_only_supported_suites_before_lab_export(self):
        # Exporting the full acceptance group would include Sega CD firmware.
        region = 'retroflux_genesis_region=usa'
        options = {'sms': [region, 'retroflux_genesis_sms_fm=disabled'], 'gg': [region],
                   'genesis': [region, 'retroflux_genesis_audio_filter=disabled']}

        def lab(argv, **kwargs):
            self.assertEqual(argv[:4], ['lab', 'suite', 'workload', '--suite'])
            name = argv[4]
            rows = [dict(suite=name, id=x, frames=10, candidate_options=options[name])
                    for x in ['first', 'second']]
            return json.dumps(dict(schema='retroflux.workload.v1', project='retroflux-genesis',
                                   cases=rows)).encode()

        with patch('subprocess.check_output', side_effect=lab):
            data = sample(Path('.'), MATRIX['genesis']['samples'], 'lab')
        self.assertEqual([(row['suite'], row['id'], row['candidate_options'])
                          for row in json.loads(data)['cases']],
                         [(name, 'first', choices) for name, choices in options.items()])

    def test_samples_reject_inconsistent_lab_exports(self):
        def export(project, suite):
            return json.dumps(dict(project=project, cases=[dict(suite=suite, id='a', frames=1)])).encode()

        for second in [export('other', 'gg'), export('genesis', 'sms')]:
            with patch('subprocess.check_output', side_effect=[export('genesis', 'sms'), second]):
                with self.assertRaisesRegex(ValueError, 'suite or project'):
                    sample(Path('.'), ['sms', 'gg'], 'lab')

    def test_dreamcast_replays_the_mac_project_without_save_suites(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        write(root / 'retroflux.local.toml',
              '[paths]\ncandidate="target/release/libretroflux_dc_libretro.dylib"')
        with patch('sys.platform', 'darwin'), patch('subprocess.run') as run:
            replay(root, 'dc', 'lab', 2)
        commands = [call.args[0] for call in run.call_args_list if call.args[0][0] == 'lab']
        self.assertEqual([c[5] for c in commands], ['doctor', 'verify', 'suite'])
        for command in commands:
            self.assertEqual(command[1:5], ('--project', 'retroflux.macos.toml',
                                            '--local', 'retroflux.local.toml'))
        self.assertIn('transitions', commands[-1])

    def test_baseline_archive_rejects_symlinks_before_copying_harness(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        root = tmp / 'repo'
        root.mkdir()
        (root / 'examples').symlink_to(tmp, target_is_directory=True)
        rev = commit(root)
        with patch('tools.cpu_gate.__main__.ROOT', root), self.assertRaisesRegex(ValueError, 'archive entry'):
            archive(rev, tmp / 'base')

    def test_invalid_workload_shape_is_rejected_before_build(self):
        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / 'inputs'
        for value in [[], 123, {'cases': {}}, {'cases': []}, {'cases': [None]}, {'cases': [{}]}]:
            path.write_text(json.dumps(value))
            with self.subTest(value=value), self.assertRaises(ValueError):
                workload_bytes(path)

    def test_workload_is_bounded_and_passed_through_verbatim(self):
        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / 'inputs'
        for data in [b' ', b'x' * (4 * 1024 * 1024 + 1)]:
            path.write_bytes(data)
            with self.assertRaises(ValueError):
                workload_bytes(path)
        path.write_bytes(b'{"cases": [{"suite":"s", "id":"a", "frames":10}]}\n')
        self.assertEqual(workload_bytes(path), path.read_bytes())

    def test_identically_truncated_guest_output_is_not_a_workload_match(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        binary = root / 'bench'
        row = dict(name='suite/a', frames=10, digest='0' * 64, elapsed_ns=100,
                   p50_ns=10, p95_ns=10, p99_ns=10, slowest_start=1, slowest_ns=100)
        write(binary, f"#!/bin/sh\necho '{json.dumps(row)}'\n")
        binary.chmod(0o700)
        args = parse_args(['bench', '--pairs', '2'])
        route = dict(suite='suite', id='a', frames=10)
        for cases in [[route, dict(route, id='b')], [dict(route, frames=11)]]:
            with self.assertRaisesRegex(ValueError, 'in full'):
                gameplay((binary, binary), args, json.dumps({'cases': cases}).encode())

    def test_perf_requires_all_requested_events(self):
        rows = ('600;;cycles:u;100;100.00\n300;;instructions:u;100;100.00\n'
                '12;;branches:u;100;100.00\n2;;branch-misses:u;100;100.00\n')
        self.assertEqual(counts(rows)['instructions:u'], 300)
        with self.assertRaises(ValueError):
            counts(rows.replace('600', '<not supported>'))

    def test_reject_unrelated_configured_candidate_before_build_or_execution(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        write(root / 'retroflux.local.toml', '[paths]\ncandidate="other.so"')
        with self.assertRaisesRegex(ValueError, 'configured candidate'):
            replay(root, 'nes', root / 'missing', 1)

    def test_replay_checks_both_revisions_and_production_sources(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        root, guest = tmp / 'toolkit', tmp / 'guest'
        source = root / 'crates/retroflux-cpu/src/lib.rs'
        write(source, '// v1')
        pin = commit(root)
        url = f'git+https://github.com/nchapman/retroflux.git?rev={pin}#{pin}'
        write(guest / 'Cargo.lock', ''.join(
            f'[[package]]\nname="{name}"\nsource="{url}"\n'
            for name in ('retroflux-cpu', 'retroflux-cpu-macros', 'retroflux-sdk')))
        write(guest / 'tools/lab.sh', f'rev={pin}\n')
        revision = commit(guest)
        self.assertEqual(check_pin(root, guest, revision), pin)
        with self.assertRaisesRegex(ValueError, 'matrix revision'):
            check_pin(root, guest, 'a' * 40)
        write(guest / 'tools/lab.sh', 'rev=wrong\n')
        with self.assertRaisesRegex(ValueError, 'clean tracked'):
            check_pin(root, guest, revision)
        with self.assertRaisesRegex(ValueError, 'Lab'):
            check_pin(root, guest, commit(guest))
        subprocess.run(['git', 'checkout', '--quiet', revision], cwd=guest, check=True)
        write(source, '// altered')
        with self.assertRaisesRegex(ValueError, 'sources differ'):
            check_pin(root, guest, revision)
        self.assertEqual(git(guest, 'rev-parse', 'HEAD'), revision)
