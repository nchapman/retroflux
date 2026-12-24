"""Offline checks for strict guide handling and private campaign state."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import playtest_campaign as campaign
from playtest_research import get_guide, parse_response, request_for
from test_playtest_controls import guide


def response():
    return {'model': 'deepseek/deepseek-v4-flash-0731',
            'usage': {'cost': .002, 'server_tool_use_details': {'web_search_requests': 1}},
            'choices': [{'finish_reason': 'stop', 'message': {'content': json.dumps(guide())}}]}


class ResearchTests(unittest.TestCase):
    def test_one_search_healing_and_no_private_content(self):
        request = request_for('Example', 'nes')
        self.assertEqual(request['tools'], [{'type': 'openrouter:web_search', 'parameters': {
            'engine': 'parallel', 'mode': 'fast', 'max_uses': 1}}])
        self.assertTrue(request['response_format']['json_schema']['strict'])
        self.assertEqual(request['plugins'], [{'id': 'response-healing'}])
        self.assertEqual(parse_response(response())['guide'], guide())

    def test_no_partial_json_or_unsubstantiated_search(self):
        for malformed in ('```json\n{}\n```', json.dumps(guide()) + '```', '{}'):
            data = response()
            data['choices'][0]['message']['content'] = malformed
            with self.assertRaises(ValueError):
                parse_response(data)
        for searches in [0, 2]:
            data = response()
            data['usage']['server_tool_use_details']['web_search_requests'] = searches
            with self.assertRaises(ValueError):
                parse_response(data)

    def test_wrong_game_is_not_cached(self):
        with TemporaryDirectory() as tmp, patch('playtest_research.http.client.HTTPSConnection') as conn:
            reply = conn.return_value.getresponse.return_value
            reply.status = 200
            reply.read.return_value = json.dumps(response()).encode()
            with self.assertRaisesRegex(ValueError, 'identifiers'):
                get_guide(Path(tmp), 'Different', 'nes', True, 'test')
            self.assertFalse(list(Path(tmp).iterdir()))

    def test_explicit_authorization_then_offline_cache_hit(self):
        with TemporaryDirectory() as tmp, patch('playtest_research.http.client.HTTPSConnection') as conn:
            reply = conn.return_value.getresponse.return_value
            reply.status = 200
            reply.read.return_value = json.dumps(response()).encode()
            cache = Path(tmp)
            with self.assertRaises(ValueError):
                get_guide(cache, 'Example', 'nes', False, None)
            conn.assert_not_called()
            entry, cached = get_guide(cache, 'Example', 'nes', True, 'test')
            self.assertFalse(cached)
            self.assertEqual(get_guide(cache, 'Example', 'nes', False, None), (entry, True))
            with self.assertRaises(ValueError):
                get_guide(cache, 'Example', 'snes', False, None)
            conn.assert_called_once()


class CampaignTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.manifest = root / 'games.json'
        (root / 'override.json').write_text(json.dumps(guide()))
        (root / 'game.nes').write_bytes(b'input')
        self.rows = [dict(id=name, game='Example', guide='override.json', content='game.nes')
                     for name in ('pilot', 'next')]
        self.manifest.write_text(json.dumps(self.rows))
        self.output = root / 'run'
        self.output.mkdir()
        self.args = SimpleNamespace(manifest=self.manifest, output=self.output, jobs=1,
                                    core=root / 'game.nes', lab=root / 'game.nes',
                                    core_sha256=campaign.checksum(root / 'game.nes'),
                                    system='nes', option=[], controller=[], hold=30, decisions=96,
                                    env_file=root / '.env', mode='live', retry_failed=False,
                                    approve_pilot=None)
        env = patch.dict(os.environ, OPENROUTER_API_KEY='test')
        env.start()
        self.addCleanup(env.stop)

    def test_manifest_rejects_collisions_and_paths_in_titles(self):
        for field, value in [('id', 'pilot'), ('id', '../x'), ('game', '/private/file')]:
            self.manifest.write_text(json.dumps([self.rows[0], dict(self.rows[1], **{field: value})]))
            with self.assertRaises(ValueError):
                campaign.cases(self.manifest)

    def test_block_wrong_core_and_premature_approval(self):
        self.args.core_sha256 = 'wrong'
        with self.assertRaisesRegex(ValueError, 'SHA-256'):
            campaign.run(self.args)
        self.args.core_sha256 = campaign.checksum(self.args.core)
        self.args.approve_pilot = ['3', 'jump']
        with self.assertRaisesRegex(ValueError, 'pilot first'):
            campaign.run(self.args)

    def test_recording_requires_explicit_model_and_separate_diagnostics(self):
        cmd = campaign.play_command(self.args, self.rows[0], self.output, guide())
        self.assertEqual(cmd[cmd.index('--player') + 1], 'model')
        self.assertEqual(cmd[cmd.index('--env-file') + 1], self.args.env_file)
        self.assertIn('--live', cmd)
        self.assertNotEqual(cmd[cmd.index('--record-input') + 1], cmd[cmd.index('--divergent-input') + 1])
        self.args.mode = 'auto'
        preview = campaign.play_command(self.args, self.rows[0], self.output, guide())
        self.assertNotIn('--live', preview)
        self.assertNotIn('--divergent-input', preview)

    def test_timeout_stops_new_work_and_records_failure(self):
        def stalled(cmd, **kwargs):
            raise campaign.subprocess.TimeoutExpired(cmd, kwargs['timeout'])

        with patch('playtest_campaign.subprocess.run', side_effect=stalled):
            with self.assertRaisesRegex(ValueError, 'pilot'):
                campaign.run(self.args)
        result = json.loads((self.output / 'cases/pilot/result.json').read_text())
        self.assertEqual(result['error'], 'TimeoutExpired')
        self.assertTrue(self.args.stop.is_set())

    def test_pilot_gate_and_pinned_resume(self):
        with patch('playtest_campaign.subprocess.run') as lab:
            lab.return_value.returncode = 1
            with self.assertRaisesRegex(ValueError, 'pilot'):
                campaign.run(self.args)
            self.assertNotIn('OPENROUTER_API_KEY', os.environ)
            lab.assert_called_once()
            self.assertFalse((self.output / 'cases/next').exists())
            with self.assertRaisesRegex(ValueError, 'pilot'):
                campaign.run(self.args)
            lab.assert_called_once()
            self.args.hold = 60
            with self.assertRaisesRegex(ValueError, 'changed'):
                campaign.run(self.args)

    def test_divergence_or_invalid_milestone_cannot_authorize_batch(self):
        self.args.approve_pilot = ['10', 'jump']
        pilot = dict(id='pilot', status='review', frames=9, checksum='sample', replay='divergent')
        with self.assertRaisesRegex(ValueError, 'pass replay'):
            campaign.approve(self.args, pilot)
        pilot['replay'] = 'matched'
        with self.assertRaisesRegex(ValueError, 'frame'):
            campaign.approve(self.args, pilot)
        self.args.approve_pilot = ['9', 'jump']
        self.assertTrue(campaign.approve(self.args, pilot))
        self.args.approve_pilot = None
        self.assertTrue(campaign.approve(self.args, pilot))
        with self.assertRaisesRegex(ValueError, 'changed'):
            campaign.approve(self.args, dict(pilot, checksum='new'))
