# SPDX-License-Identifier: MIT
"""Replay protocol checks without Cargo builds, private inputs or profiler permissions."""

import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from . import capture


ROUTE = dict(suite='demo', id='bar', frames=4, content_id='a' * 64, recording_checksum='b' * 64)
WORKLOAD = dict(project='probe', cases=[ROUTE], private='/secret')
IDENTITY = dict(name='demo/bar', first=3, content_id='a' * 64, recording_checksum='b' * 64)
ROW = dict(IDENTITY, digest='c' * 64, ns=[1, 2])


def arguments(*args):
    with patch.object(sys, 'argv', ['capture', *args]), contextlib.redirect_stderr(io.StringIO()):
        return capture.arguments()


class Capture(unittest.TestCase):
    def test_rejects_ambiguous_or_unpaired_requests(self):
        for flags in ['--first 0', '--frames 0', '--sample', '--compare', '--base HEAD --trials 1',
                      '--workload - --suite suite', '--sample --case x --timing-only',
                      '--features gpu --base HEAD', '--fast --case foo', '--example ../no', '--repeat 1001']:
            with self.subTest(flags=flags), self.assertRaises(SystemExit):
                arguments(*flags.split())
        self.assertEqual(arguments('--compare', '--base', 'HEAD').trials, 8)

    def test_verified_workload_selection_and_windows(self):
        with patch.object(subprocess, 'check_output', return_value=json.dumps(WORKLOAD)) as command:
            args = arguments('--local', 'local.toml', '--suite', 'demo', '--fast', '--first', '3')
            project, payload, windows = capture.selection('this-lab', args)
            self.assertEqual(command.call_args.args[0], ['this-lab', 'suite', 'workload', '--json',
                                                       '--local', 'local.toml', '--suite', 'demo', '--fast'])
            self.assertEqual(project, 'probe')
            self.assertEqual(json.loads(payload), WORKLOAD)
            self.assertEqual(windows, {'demo/bar': (IDENTITY, 2)})
            for flags in ['--case other', '--first 5', '--first 3 --frames 3']:
                with self.subTest(flags=flags), self.assertRaises(ValueError):
                    capture.selection('lab', arguments(*flags.split()))

    def test_invalid_private_selection_stops_before_build(self):
        for route in [dict(ROUTE, suite='/private/input'), dict(ROUTE, recording_checksum='unknown'),
                      dict(ROUTE, frames=True), dict(ROUTE, content_id=1)]:
            with patch.object(subprocess, 'check_output', return_value=json.dumps(dict(WORKLOAD, cases=[route]))):
                with self.assertRaises(ValueError) as err:
                    capture.selection('lab', arguments())
                self.assertNotIn('/private/input', str(err.exception))

    def test_positional_harness_variants(self):
        for protocol, expected in [('positional', ['p', '1']), ('positional-zero', ['p', '1', '0'])]:
            args = arguments('--protocol', protocol)
            self.assertEqual(capture.command('p', args, True), expected)
            args.frames = 7
            self.assertEqual(capture.command('p', args, False), ['p', '1', '7'])

    def test_paired_builds_alternate_and_only_candidate_is_instrumented(self):
        labels = []
        def run(cmd, **kwargs):
            if cmd[0] in ('git', 'tar'):
                return
            if cmd[0] == 'cargo':
                self.assertIn('--locked', cmd)
                target = cmd[cmd.index('--target-dir') + 1]
                if target.name == 'instrument':
                    self.assertEqual(cmd[-2:], ['--features', 'detail'])
                else:
                    self.assertNotIn('--features', cmd)
                return
            self.assertEqual(json.loads(kwargs['input']), WORKLOAD)
            labels.append(cmd[0].parents[2].name)
            mode = cmd[2]
            self.assertEqual(cmd[3:], ['--first', '3', '--frames', '2'])
            self.assertEqual(mode, 'instrument' if len(labels) == 5 else 'time')
            row = dict(ROW, ns=[len(labels), 1])
            if mode == 'instrument':
                del row['ns']
                row['counters'] = {'events': [0, 3]}
            kwargs['stdout'].write(capture.encode(row))

        with tempfile.TemporaryDirectory() as tmp, patch.object(subprocess, 'check_output', side_effect=[
                json.dumps(WORKLOAD), 'head', b'M example', 'rustc test', 'base']), patch.object(
                    subprocess, 'run', side_effect=run), patch.object(Path, 'read_bytes', return_value=b'probe'):
            args = arguments('--case', 'bar', '--first', '3', '--frames', '2', '--counter-feature', 'detail',
                             '--base', 'HEAD', '--trials', '2')
            files = capture.capture('lab', args, Path(tmp))
        self.assertEqual(labels, ['a', 'time', 'time', 'a', 'instrument'])
        old, new = map(json.loads, [files['base.json'], files['capture.json']])
        self.assertEqual(new['revision'], 'head-dirty')
        self.assertEqual(old['pair_id'], new['pair_id'])
        self.assertEqual(old['cases'][0]['trials'], [[1, 1], [4, 1]])
        self.assertEqual(new['cases'][0]['trials'], [[2, 1], [3, 1]])
        self.assertNotIn('counters', old['cases'][0])
        self.assertEqual(new['cases'][0]['counters']['events'], [0, 3])
        self.assertNotIn(b'/secret', files['capture.json'])

    def test_fail_on_partial_reordered_or_divergent_pass(self):
        for changes in [dict(first=True), dict(first=2), dict(name='other'), dict(content_id='0'*64),
                        dict(digest='e'*64), dict(ns=[1]), dict(ns=[True, 1]), dict(ns=[1, 0]),
                        dict(counters={}), dict(counters={'e': [0, -1]}), dict(counters={'e': [2**53, 1]})]:
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.collect(capture.encode(dict(ROW, **changes)), 'counters' not in changes)
        for output in [b'', b'not json', (capture.encode(ROW) + b'\n') * 2]:
            with self.assertRaises(ValueError):
                self.collect(output, True)

    def collect(self, output, timing):
        def run(*args, **kwargs):
            kwargs['stdout'].write(output)
        with patch.object(subprocess, 'run', side_effect=run):
            capture.collect([], b'', 5, {'demo/bar': (IDENTITY, 2)}, {'demo/bar': ROW['digest']}, {}, timing=timing)

    def test_compact_capture_keeps_zero_buckets(self):
        with patch.object(capture, 'LIMIT', 200):
            cases = {'demo/bar': {'counters': {'idle': [0] * 100, 'other': [0, 1]}}}
            data = json.loads(capture.serialize({}, 'abc', cases))
        self.assertEqual(data['schema'], 'retroflux.profile.v2')
        self.assertEqual(data['cases'][0]['counters'], {'idle': {'runs': [100, 0]}, 'other': [0, 1]})
