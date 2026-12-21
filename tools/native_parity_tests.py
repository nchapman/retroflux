# SPDX-License-Identifier: MIT
import json
from pathlib import Path
from subprocess import CompletedProcess
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import native_parity as parity


class FrozenInputs(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.suite = dict(mode='normal', workspace='suite', pins='pins', plan='plan')
        self.config = dict(project=dict(name='test'), modes=dict(normal=dict(candidate_options=['a=b'])))
        self.plan = dict(cases=[dict(id='route', content='rom.zip', movie='input.rfr')])
        pin = dict(frames=2, shutdown=False, content='x', recording_checksum='y')
        self.lock = dict(plan=self.plan, expected=dict(route=pin))
        (self.root / '.retroflux/suite').mkdir(parents=True)
        self.pin()

    def pin(self):
        lines = []
        for name, data in [('plan', self.plan), ('.retroflux/suite/lock.json', self.lock)]:
            path = self.root / name
            path.write_text(json.dumps(data))
            lines.append(f'{parity.digest(path)}  {name}')
        (self.root / 'pins').write_text('\n'.join(lines))

    def read(self):
        return list(parity.routes(self.root, self.config, self.suite, None))

    def test_candidate_options_and_legacy_alias(self):
        row, = self.read()
        self.assertEqual(row['options'], {'a': 'b'})
        self.assertEqual(row['frames'], 2)
        self.assertEqual(Path(row['recording']), self.root / '.retroflux/suite/input.rfr')

    def test_stale_lock(self):
        (self.root / '.retroflux/suite/lock.json').write_text('{}')
        with self.assertRaisesRegex(ValueError, 'stale pin'):
            self.read()

    def test_incomplete_roster(self):
        self.lock['expected'] = {}
        self.pin()
        with self.assertRaisesRegex(ValueError, 'roster'):
            self.read()

    @patch('native_parity.subprocess.run')
    def test_truncated_report_and_private_diagnostic(self, run):
        args = SimpleNamespace(worker='worker', export='export', private_errors=False)
        short = dict(frames=1, native_ns=10, export_ns=11, video_steps=1, stereo_samples=1)
        run.return_value = CompletedProcess([], 0, json.dumps(short))
        self.assertIn('error', parity.replay(args, self.read()[0]))
        run.return_value = CompletedProcess([], 1, '', 'private frame 2 Audio (native vs export)')
        self.assertEqual(parity.replay(args, self.read()[0]), {'error': 'Audio at frame 2'})


if __name__ == '__main__':
    unittest.main()
