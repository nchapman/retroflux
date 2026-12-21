# SPDX-License-Identifier: MIT
"""Exercise the real SDK trial/parser with simulated subprocess results."""

import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

from tools.cpu_gate.measure import measure


BINARIES = Path('/private/base'), Path('/private/worktree')


def output(elapsed=100_000_000, name='suite/probe', **changes):
    row = dict(name=name, elapsed_ns=elapsed, frames=100, digest='a' * 64,
               p50_ns=10, p95_ns=20, p99_ns=30, slowest_start=1, slowest_ns=elapsed)
    row.update(changes)
    return (json.dumps(row) + '\n').encode()


def trials(*cases, unit=1_000_000):
    # Each case supplies one percentage change per measured pair.
    warm = b''.join(output(name=str(i)) for i in range(len(cases)))
    yield warm
    yield warm
    for index, changes in enumerate(zip(*cases, strict=True)):
        base = b''.join(output(100 * unit, str(i)) for i in range(len(cases)))
        worktree = b''.join(output((100 + value) * unit, str(i))
                            for i, value in enumerate(changes))
        yield from (worktree, base) if index % 2 else (base, worktree)


class MeasureTests(unittest.TestCase):
    def test_warmup_excluded_and_pairing_preserved(self):
        # Measured AB, BA, AB: -50%, +1%, +2%; ratio of medians is +2%.
        outputs = [output(n * 10_000) for n in (9999, 9999, 200, 100, 404, 400, 200, 204)]
        with patch.object(subprocess, 'check_output', side_effect=outputs) as run:
            case, = measure(BINARIES, 3, 42, b'workload')
        self.assertEqual([c.args[0] for c in run.call_args_list],
                         [[BINARIES[i], '--workload'] for i in (1, 0, 0, 1, 1, 0, 0, 1)])
        for call in run.call_args_list:
            self.assertEqual(call.kwargs, dict(input=b'workload', timeout=42))
        self.assertEqual(case['name'], 'suite/probe')
        self.assertEqual(case['frames'], 100)
        self.assertEqual(case['digest'], 'a' * 64)
        self.assertEqual(case['base']['ns_per_frame'], 20_000)
        self.assertEqual(case['worktree']['slowest_pair'], 2)
        self.assertEqual(case['paired_change_percent'], 1.0)
        self.assertEqual(case['mad_percent'], 1.0)
        self.assertEqual(case['status'], 'watch')
        self.assertEqual(case['pairs'], 3)

    def test_one_confirmation_batch_for_all_cases(self):
        outputs = trials([3] * 3 + [5] * 6, [0] * 3 + [6] * 6, [-1] * 9, [2] * 9)
        with patch.object(subprocess, 'check_output', side_effect=outputs) as run:
            cases = measure(BINARIES, 3, 30)
        self.assertEqual([c.args[0] for c in run.call_args_list],
                         [[BINARIES[i]] for i in (1, 0, 0, 1) * 5])
        self.assertEqual([c['status'] for c in cases], ['regression', 'noisy', 'pass', 'watch'])
        self.assertEqual([c['pairs'] for c in cases], [9] * 4)
        self.assertEqual(cases[0]['paired_change_percent'], 5.0)
        self.assertEqual(cases[0]['worktree']['slowest_pair'], 4)

    def test_confirmation_must_be_independent_stable_and_nontrivial(self):
        for values, unit, status in [
            ([3] * 5, 100_000, 'regression'),
            ([3] * 5, 99_999, 'noisy'),
            ([20, 0, 0, 0, 0], 100_000, 'noisy'),
            ([5, 1, 2, 8, 9], 100_000, 'noisy'),  # MAD 3.5 on a +5% repeat
            ([5, 0, 0, 10, 10], 100_000, 'noisy'),
        ]:
            with self.subTest(values=values, unit=unit), patch.object(
                    subprocess, 'check_output', side_effect=trials(values, unit=unit)):
                case, = measure(BINARIES, 1, 30)
                self.assertEqual(case['status'], status)
                self.assertEqual(case['pairs'], 5)

    def test_initial_batch_must_also_be_stable(self):
        outputs = trials([0, 4, 4] + [4] * 6, [1, 4, 7] + [4] * 6)
        with patch.object(subprocess, 'check_output', side_effect=outputs):
            cases = measure(BINARIES, 3, 30)
        self.assertEqual([c['status'] for c in cases], ['noisy', 'noisy'])

    def test_every_invocation_compared_to_first_warmup(self):
        a, b = output(), output(name='second')
        for index in (1, 2, 3, 4, 11):
            for changed in (a, b + a, output(name='new') + b, output(frames=99) + b,
                            a + output(name='second', digest='b' * 64)):
                outputs = [a + b, a + b, a + b, output(103_000_000) + b] + [a + b] * 8
                outputs[index] = changed
                with self.subTest(index=index, changed=changed), patch.object(
                        subprocess, 'check_output', side_effect=outputs) as run:
                    with self.assertRaisesRegex(ValueError, '(warmup|pair .*).*changed'):
                        measure(BINARIES, 1, 30)
                    self.assertEqual(run.call_count, index + 1)

    def test_invalid_or_failed_process_does_not_expose_paths(self):
        for failure in (b'', b'/private/rom', output() * 2, output(name='/private/rom'),
                        output(10**400), OSError('/private/rom'),
                        subprocess.TimeoutExpired('/private/rom', 30),
                        subprocess.CalledProcessError(1, '/private/rom')):
            with self.subTest(failure=failure), patch.object(
                    subprocess, 'check_output', side_effect=[output()] * 3 + [failure]):
                with self.assertRaisesRegex(ValueError, 'worktree, pair 1:') as error:
                    measure(BINARIES, 1, 30)
                self.assertNotIn('private', str(error.exception))

    def test_invalid_arguments_never_launch(self):
        with patch.object(subprocess, 'check_output') as run:
            for args in [(0, 30), (1, -1), (1, 30, b' ')]:
                with self.assertRaises(ValueError):
                    measure(BINARIES, *args)
            run.assert_not_called()


if __name__ == '__main__':
    unittest.main()
