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
        self.assertEqual(list(problems(rows, 10)), ['a: +11.0% instructions'])
        rows, _ = compare(Fake(costs, {'new': 'other'}), 'old', 'new', only=['c'])
        self.assertEqual(list(problems(rows, 10)), ['c: the guest ends in another state'])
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

    def main(self, fake, own):
        built = [('old', own), 'new']
        with mock.patch.object(gate, 'counter', return_value=fake), \
                mock.patch.object(gate, 'build_base', return_value=built[0]), \
                mock.patch.object(gate, 'build', return_value=built[1]), \
                contextlib.redirect_stdout(io.StringIO()), \
                contextlib.redirect_stderr(io.StringIO()) as errors:
            return gate.main([]), errors.getvalue()

    def test_another_state_fails_unless_the_case_changed(self):
        fake = Fake({'old': {'a': 1}, 'new': {'a': 1}}, {'new': 'other'})
        self.assertEqual(self.main(fake, own=False)[0], 2)
        # Then nothing is left, which must not look like success either.
        self.assertEqual(self.main(fake, own=True)[0], 1)

    def test_cases_that_were_left_out_are_named(self):
        fake = Fake({'old': {'a': 1}, 'new': {'a': 1, 'extra': 1}})
        code, errors = self.main(fake, own=False)
        self.assertEqual(code, 0)
        self.assertIn('extra', errors)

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
