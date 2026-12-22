# SPDX-License-Identifier: MIT
"""Exercise the DSP gate without compiling or timing a benchmark."""

import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from tools.dsp_gate import DSP, build_pair, measure, parse_rows


BASE, NEW = Path('base'), Path('worktree')


def output(elapsed_ns=100, **changes):
    row = dict(name='floor', pairs=10, elapsed_ns=elapsed_ns, digest='a' * 64,
               allocations=0, reallocations=0, deallocations=0)
    return json.dumps(row | changes) + '\n'


class MeasureTests(unittest.TestCase):
    def test_invalid_rows(self):
        for text in ('', 'bad json', '[]', '{}', output() * 2, output(name=' '),
                     output(digest='A' * 64), output(digest='0' * 63), output(digest=None),
                     output(0), output(-1), output(True), output(pairs=0), output(pairs=1.0)):
            with self.subTest(text=text), self.assertRaises(ValueError):
                parse_rows(text)
        for key in ('allocations', 'reallocations', 'deallocations'):
            for value in (1, -1, False, 0.0, None):
                with self.subTest(key=key, value=value), self.assertRaisesRegex(ValueError, key):
                    parse_rows(output(**{key: value}))

    def test_every_run_checked_against_warmup(self):
        for index in range(1, 10):
            for changed in (output(name='other'), output(pairs=11), output(digest='b' * 64),
                            output(allocations=1), output() + output(name='extra')):
                rows = [output()] * index + [changed]
                with self.subTest(index=index, changed=changed), patch.object(
                        subprocess, 'check_output', side_effect=rows), self.assertRaises(ValueError):
                    measure(BASE, NEW, 2)

    def test_pair_order_rotation_and_statistics(self):
        # A/B changes -50%, +1%, +2%: median +1%, not the ratio of medians (+2%).
        elapsed = [9999, 9999, 100, 102, 200, 100, 98, 100, 404, 400, 100, 100, 200, 204]
        second = output(name='nearest', digest='b' * 64)
        rows = [second + output(n) if i % 2 else output(n) + second for i, n in enumerate(elapsed)]
        with patch.object(subprocess, 'check_output', side_effect=rows) as run:
            first, other = measure(BASE, NEW, 3)
        self.assertEqual([call.args[0][0] for call in run.call_args_list],
                         [BASE, NEW, BASE, BASE, BASE, NEW, BASE, BASE, NEW, BASE, BASE, BASE, BASE, NEW])
        self.assertEqual([call.kwargs['env']['DSP_BENCH_ROTATION'] for call in run.call_args_list],
                         ['0'] * 6 + ['1'] * 4 + ['0'] * 4)
        self.assertIn('floor: 20.000 -> 20.400 ns/pair', first)
        self.assertIn('A/A +0.00% MAD 2.00 pp signs +1/-1/=1', first)
        self.assertIn('A/B +1.00% MAD 1.00 pp signs +2/-1/=0', first)
        self.assertIn('a' * 64, first)
        self.assertIn('nearest: 10.000 -> 10.000 ns/pair', other)
        self.assertIn('b' * 64, other)

    def test_advisory_requires_consistency_and_exceeding_both_noise_floors(self):
        for aa, ab, review in [
            ([0] * 4, [1] * 4, False),
            ([0] * 4, [2, 2, 2, -1], True),
            ([0] * 5, [4, 4, 4, -1, -1], False),
            ([-2, 2, -2, 2], [4] * 4, False),
            ([0] * 4, [2, 6, 2, 6], False),
        ]:
            rows = [output(), output()]
            for i, (noise, change) in enumerate(zip(aa, ab, strict=True)):
                for delta in (noise, change):
                    pair = [output(), output(100 + delta)]
                    rows.extend(reversed(pair) if i % 2 else pair)
            with self.subTest(aa=aa, ab=ab), patch.object(subprocess, 'check_output', side_effect=rows):
                case, = measure(BASE, NEW, len(ab))
                self.assertEqual('REVIEW slowdown' in case, review)


class BuildTests(unittest.TestCase):
    def test_current_inputs_same_paths_clean_builds(self):
        with TemporaryDirectory() as directory:
            repo, scratch = Path(directory) / 'repo', Path(directory) / 'scratch'
            scratch.mkdir()
            src = DSP / 'src/lib.rs'
            inputs = [Path('Cargo.toml'), Path('Cargo.lock'), DSP / 'Cargo.toml', DSP / 'examples/dsp_bench.rs']
            for path in [src, *inputs]:
                (repo / path).parent.mkdir(parents=True, exist_ok=True)
                (repo / path).write_text('old')
            subprocess.run(['git', 'init', '-q'], cwd=repo, check=True)
            subprocess.run(['git', 'add', '.'], cwd=repo, check=True)
            commit = ['git', '-c', 'user.name=test', '-c', 'user.email=test@example.org',
                      'commit', '--no-gpg-sign', '-qam']
            subprocess.run([*commit, 'base'], cwd=repo, check=True)
            (repo / src).write_text('head')
            subprocess.run([*commit, 'head'], cwd=repo, check=True)
            for path in [src, *inputs]:
                (repo / path).write_text('current')

            real_run = subprocess.run
            paths = []

            def run(command, **kwargs):
                if command[0] != 'cargo':
                    return real_run(command, **kwargs)
                for flag in ('--release', '--offline', '--locked'):
                    self.assertIn(flag, command)
                cwd = kwargs['cwd']
                target = Path(kwargs['env']['CARGO_TARGET_DIR'])
                paths.append((cwd, target))
                self.assertTrue(cwd.is_relative_to(scratch) and target.is_relative_to(scratch))
                self.assertFalse(target.exists())
                for path in inputs:
                    self.assertEqual((cwd / path).read_text(), 'current')
                binary = target / 'release/examples' / ('dsp_bench.exe' if os.name == 'nt' else 'dsp_bench')
                binary.parent.mkdir(parents=True)
                binary.write_text((cwd / src).read_text())

            with patch.object(subprocess, 'run', side_effect=run):
                base, new = build_pair(repo, 'HEAD~1', scratch)
            self.assertEqual(paths[0], paths[1])
            self.assertEqual((base.read_text(), new.read_text()), ('old', 'current'))
            self.assertEqual((repo / src).read_text(), 'current')


if __name__ == '__main__':
    unittest.main()
