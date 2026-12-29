"""Offline tests for the portable native benchmark driver."""

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from tools.native import bench_compare as bench


def result(**changes):
    row = dict(name='probe', frames=10, digest='a' * 64, elapsed_ns=1000,
               p50_ns=50, p95_ns=75, p99_ns=90, slowest_start=1, slowest_ns=300)
    row.update(changes)
    return (json.dumps(row) + '\n').encode()


class NativeBenchTests(unittest.TestCase):
    def test_alternating_trials_pair_by_index_not_by_speed(self):
        # Paired changes +100%, -50%, +10%; ratio of medians would show no change.
        outputs = [result(elapsed_ns=n, p95_ns=p, slowest_start=i, slowest_ns=w)
                   + result(name='second') for n, p, i, w in [
                       (1000, 65, 1, 500), (2000, 80, 2, 400),
                       (2000, 70, 3, 600), (4000, 85, 4, 350),
                       (2000, 75, 5, 800), (2200, 90, 6, 450)]]
        workload = b'{"synthetic":true}\n'
        with patch.object(subprocess, 'check_output', side_effect=outputs) as run:
            (a, b), weighted = bench.measure(['A', 'B'], 3, workload, 42)
        self.assertEqual([call.args[0] for call in run.call_args_list],
                         [[side, '--workload'] for side in 'ABBAAB'])
        for call in run.call_args_list:
            self.assertEqual(call.kwargs, dict(input=workload, timeout=42))
        self.assertAlmostEqual(a['paired_change_percent'], 10)
        self.assertEqual(a['base']['ns_per_frame'], 200)
        self.assertEqual(a['worktree']['ns_per_frame'], 200)
        self.assertEqual(a['base']['p95_ns'], 75)
        self.assertEqual(a['worktree']['p95_ns'], 80)
        self.assertEqual(a['worktree']['p99_ns'], 90)
        self.assertEqual(a['base']['slowest_start'], 5)
        self.assertEqual(a['worktree']['slowest_ns'], 600)
        self.assertEqual(a['worktree']['slowest_pair'], 2)
        self.assertEqual(a['worktree']['slowest_start'], 3)
        self.assertEqual(b['name'], 'second')
        self.assertEqual(b['paired_change_percent'], 0)
        self.assertEqual(weighted['frames'], 20)
        self.assertAlmostEqual(weighted['paired_change_percent'], 100 * (3200 / 3000 - 1))

    def test_rejects_changes_even_between_matching_pairs(self):
        first = result() + result(name='other')
        for changed in [result(frames=11) + result(name='other'),
                        result() + result(name='other', digest='b' * 64),
                        result(), result(name='other') + result()]:
            with self.subTest(changed=changed), patch.object(
                    subprocess, 'check_output', side_effect=[first, first, changed, changed]) as run:
                with self.assertRaisesRegex(ValueError, 'changed'):
                    bench.measure(['A', 'B'], 2, None, 120)
                self.assertEqual(run.call_count, 3)
                self.assertEqual(run.call_args.args[0], ['B'])

    def test_rejects_malformed_or_legacy_results(self):
        for output in [b'', b'600 1000 abcdef1234567890\n', b'[]', b'{}', result() + result(),
                       result(name=''), result(frames=True), result(digest='g' * 64),
                       result(elapsed_ns=0), result(p95_ns=95), result(p50_ns=None),
                       result(slowest_start=0), result(slowest_start=11), result(slowest_ns=-1)]:
            with self.subTest(output=output), self.assertRaises(ValueError):
                bench.parse_results(output)

    def test_isolated_builds_and_json_without_workload_contents(self):
        with tempfile.TemporaryDirectory() as directory, contextlib.ExitStack() as stack:
            tmp = Path(directory)
            stack.callback(os.chdir, Path.cwd())
            os.chdir(tmp)
            Path('examples').mkdir()
            Path('examples/bench.rs').write_bytes(b'probe')
            Path('examples/support').mkdir()
            Path('examples/support/workload.rs').write_text('helper')
            private = tmp / 'workload.json'
            private.write_bytes(b'{"private":1}')
            args = SimpleNamespace(base='HEAD', pairs=1, timeout=120, workload=str(private), json=True,
                                   source=['examples/support/workload.rs'], windows=False, weighted=False)
            stdout = stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
            run = stack.enter_context(patch.object(subprocess, 'run'))
            compiler = 'rustc 1.99.0 (b940084d7 2026-09-28)\nhost: aarch64-apple-darwin\n'
            check = stack.enter_context(patch.object(subprocess, 'check_output',
                                        side_effect=['abcd\n', compiler, compiler, result(), result()]))
            bench.compare(args, tmp)
            self.assertEqual((tmp / 'base/examples/bench.rs').read_text(), 'probe')
            self.assertEqual((tmp / 'base/examples/support/workload.rs').read_text(), 'helper')
            self.assertEqual(run.call_args_list[0].args[0][-1], 'abcd')
            self.assertEqual(run.call_count, 4)
            for call, root, target in zip(run.call_args_list[2:], [tmp / 'base', '.'], ['a', 'b']):
                self.assertEqual(call.kwargs['cwd'], root)
                self.assertEqual(call.args[0][:6], ['cargo', 'build', '--release', '--locked',
                                                    '--example', 'bench'])
                self.assertIn(tmp / target, call.args[0])
            self.assertEqual(check.call_args.kwargs['input'], b'{"private":1}')
            self.assertNotIn('private', stdout.getvalue())
            report = json.loads(stdout.getvalue())
            self.assertEqual(report['base'], 'abcd')
            self.assertEqual(report['rustc'], compiler.splitlines()[0])
            self.assertEqual(report['cases'][0]['digest'], 'a' * 64)

    def test_optional_windows_and_weighted_total(self):
        with patch.object(subprocess, 'check_output', side_effect=[result(frames=30, block_ns=n)
                                                                  for n in [200, 300]]) as run:
            cases, total = bench.measure(['a', 'b'], 1, b'{}', 1, windows=True)
            self.assertEqual(run.call_args.args[0], ['b', '--windows', '--workload'])
            self.assertEqual(cases[0]['worktree']['block_ns'], 300)
            self.assertEqual(total['frames'], 30)
        with patch.object(subprocess, 'check_output', return_value=result(frames=30, block_ns=0)):
            with self.assertRaisesRegex(ValueError, '30-frame'):
                bench.measure(['a', 'b'], 1, None, 1, windows=True)

    def test_rejects_unsafe_harness_overlays(self):
        for source in ['../outside.rs', '/outside.rs', 'Cargo.lock']:
            with self.subTest(source=source), tempfile.TemporaryDirectory() as tmp, patch.object(
                    subprocess, 'run'), patch.object(Path, 'read_bytes', return_value=b'probe'):
                with self.assertRaisesRegex(ValueError, 'relative Rust'):
                    bench.build_base('abc', Path(tmp), sources=[source])

    def test_base_symlink_never_receives_worktree_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            tmp = Path(directory)
            outside = tmp / 'outside'
            outside.mkdir()
            def extract(cmd, **kwargs):
                if cmd[0] == 'tar':
                    (tmp / 'base/examples').symlink_to(outside, target_is_directory=True)
            with patch.object(subprocess, 'run', side_effect=extract), self.assertRaisesRegex(ValueError, 'symlink'):
                bench.build_base('abcd', tmp)
            self.assertFalse((outside / 'bench.rs').exists())

    def test_bounds_private_input_before_build(self):
        stream = io.BytesIO(b'x' * (4 * 1024 * 1024 + 2))
        with patch.object(sys, 'stdin', SimpleNamespace(buffer=stream)):
            with self.assertRaisesRegex(ValueError, '4 MiB'):
                bench.compare(SimpleNamespace(workload='-'), None)
        self.assertEqual(stream.read(), b'x')

    def test_incompatible_base_diagnostic(self):
        failure = subprocess.CalledProcessError(101, 'cargo')
        with tempfile.TemporaryDirectory() as directory, patch.object(
                subprocess, 'run', side_effect=[None, None, failure]), patch.object(
                Path, 'read_bytes', return_value=b'probe'):
            with self.assertRaisesRegex(ValueError, 'compatible SDK benchmark API'):
                bench.build_base('abcd', Path(directory))


if __name__ == '__main__':
    unittest.main()
