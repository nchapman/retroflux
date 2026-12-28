# SPDX-License-Identifier: MIT

import contextlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from . import __main__ as gate
from . import count
from .measure import compare, markdown, problems


class Fake:
    """Costs so many instructions a round, after a million to start."""

    enough = 1000
    trials = 3
    share = 2
    first = 8

    def __init__(self, costs, states=None):
        self.costs = costs
        self.states = states or {}

    def run(self, binary, args):
        if not args:
            return '\n'.join(self.costs[binary])
        return self.states.get(binary, 'same')

    def count(self, binary, args):
        name, rounds = args
        return 1_000_000 + self.costs[binary][name] * int(rounds)


class GateTests(unittest.TestCase):
    def test_startup_is_not_part_of_the_cost(self):
        rows, _ = compare(Fake({'old': {'a': 100}, 'new': {'a': 125}}), 'old', 'new')
        self.assertEqual((rows[0]['base'], rows[0]['new'], rows[0]['change']), (100, 125, 25))

    def test_only_cases_that_both_have_are_compared(self):
        fake = Fake({'old': {'a': 1, 'b': 1}, 'new': {'b': 1, 'c': 1}})
        rows, others = compare(fake, 'old', 'new')
        self.assertEqual(([row['name'] for row in rows], others), (['b'], ['a', 'c']))
        with self.assertRaises(ValueError):
            compare(fake, 'old', 'new', only=['a'])

    def test_a_large_slowdown_or_another_state_is_a_problem(self):
        costs = {'old': {'a': 100, 'b': 100, 'c': 100}, 'new': {'a': 111, 'b': 109, 'c': 50}}
        rows, _ = compare(Fake(costs), 'old', 'new')
        self.assertEqual(list(problems(rows, 10, 100)), ['a: +11.0% instructions'])
        rows, _ = compare(Fake(costs, {'new': 'other'}), 'old', 'new', only=['c'])
        self.assertEqual(list(problems(rows, 10, 100)), ['c: the guest ends in another state'])
        self.assertIn('**another state**', markdown(rows))

    def test_noise_does_not_decide_how_long_to_run(self):
        class Noisy(Fake):
            enough = 1_000_000
            most = 0

            def count(self, binary, args):
                self.most = max(self.most, int(args[1]))
                # Seems to take less, the first time that it runs longer.
                return super().count(binary, args) - 5000 * (args[1] == '16')

        fake = Noisy({'old': {'a': 100}, 'new': {'a': 100}})
        self.assertEqual(compare(fake, 'old', 'new')[0][0]['change'], 0)
        self.assertLess(fake.most, 20_000)

    def main(self, fake, changed=1):
        """Exit code, and what it printed."""
        done = mock.Mock(stdout='1234\n', returncode=changed)
        with mock.patch.object(gate, 'counter', return_value=fake), \
                mock.patch.object(gate, 'build_base', return_value='old'), \
                mock.patch.object(gate, 'build', return_value='new'), \
                mock.patch.object(gate.subprocess, 'run', return_value=done), \
                contextlib.redirect_stdout(io.StringIO()) as output, \
                contextlib.redirect_stderr(io.StringIO()) as errors:
            return gate.main([]), output.getvalue() + errors.getvalue()

    def test_another_state_fails(self):
        fake = Fake({'old': {'a': 1}, 'new': {'a': 1}}, {'new': 'other'})
        code, printed = self.main(fake)
        self.assertEqual(code, 2)
        self.assertIn('**a: the guest ends in another state**', printed)

    def test_a_little_everywhere_fails(self):
        names = 'abcdefgh'
        fake = Fake({'old': dict.fromkeys(names, 100), 'new': dict.fromkeys(names, 103)})
        code, printed = self.main(fake)
        self.assertEqual(code, 2)
        self.assertIn('all cases: +3.0%', printed)

    def test_a_little_in_one_case_is_only_named(self):
        fake = Fake({'old': dict.fromkeys('abcd', 100),
                     'new': dict.fromkeys('abc', 100) | {'d': 105}})
        code, printed = self.main(fake)
        self.assertEqual(code, 0)
        self.assertIn('Explain what got slower: d +5.0%', printed)

    def test_cases_that_were_left_out_are_named(self):
        fake = Fake({'old': {'a': 1}, 'new': {'a': 1, 'extra': 1}})
        code, printed = self.main(fake)
        self.assertEqual(code, 0)
        self.assertIn('extra', printed)

    def test_nothing_to_compare_does_not_pass(self):
        fake = Fake({'old': {'a': 1}, 'new': {'a': 1}})
        self.assertEqual(self.main(fake, changed=0)[0], 1)

    def test_a_failed_build_of_the_same_benchmark_is_an_error(self):
        def extract(root, revision, tree):
            bench = tree / gate.BENCH
            bench.parent.mkdir(parents=True)
            bench.write_bytes((gate.ROOT / gate.BENCH).read_bytes())

        with tempfile.TemporaryDirectory() as scratch, \
                mock.patch.object(gate, 'extract_revision', extract), \
                mock.patch.object(gate, 'build', side_effect=ValueError('no disk')), \
                self.assertRaisesRegex(ValueError, 'no disk'):
            gate.build_base('old', Path(scratch))

    def test_counts_are_found_in_what_tools_print(self):
        def printed(text):
            return mock.patch.object(count, '_run', return_value=mock.Mock(stderr=text))

        with printed('  12  page faults\n   34567  instructions retired\n'):
            self.assertEqual(count.Darwin().count('x', []), 34567)
        with printed('==1== \n==1== I refs:        1,234,567\n'):
            self.assertEqual(count.Valgrind().count('x', []), 1234567)
        with printed('   0  instructions retired\n'), self.assertRaises(ValueError):
            count.Darwin().count('x', [])

    def test_other_targets_are_refused(self):
        with self.assertRaises(ValueError):
            count.counter('riscv64gc-unknown-linux-gnu')


if __name__ == '__main__':
    unittest.main()
