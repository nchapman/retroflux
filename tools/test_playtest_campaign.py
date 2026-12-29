"""Offline checks for strict guide handling and private campaign state."""

import json
import os
import signal
import sys
from contextlib import redirect_stderr
from io import StringIO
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
            self.assertFalse(list(Path(tmp).glob('*.json')))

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
                                    openrouter=False, planner_every=None,
                                    env_file=root / '.env', mode='live', retry_failed=False,
                                    approve_pilot=None)
        self.args.env_file.write_text('DECISION_URL=http://first.invalid\n')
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

    def test_planner_goal_requires_sustained_play_to_the_last_frame(self):
        self.args.planner_every = 4
        self.args.decisions, self.args.hold = 80, 24
        cmd = campaign.play_command(self.args, self.rows[0], self.output, guide())
        goal = cmd[cmd.index('--goal') + 1]
        self.assertIn('through frame 1920', goal)
        self.assertIn('achieved_frame=0', goal)
        self.assertIn('Example', goal)

    def test_openrouter_requires_key_before_any_research_or_play(self):
        self.args.openrouter, self.args.env_file = True, None
        os.environ.pop('OPENROUTER_API_KEY')
        with self.assertRaisesRegex(ValueError, 'OPENROUTER_API_KEY'):
            campaign.run(self.args)
        self.assertFalse((self.output / 'campaign.json').exists())

    def test_openrouter_pins_models_and_planner_without_sharing_the_key(self):
        try:
            import PIL
        except ImportError:
            self.skipTest('OpenRouter requires Pillow')
        self.args.openrouter, self.args.env_file, self.args.planner_every = True, None, 4
        os.environ['OPENROUTER_API_KEY'] = 'secret-test-key'
        with patch('subprocess.Popen') as lab:
            lab.return_value.__enter__.return_value.wait.return_value = 1
            with self.assertRaisesRegex(ValueError, 'pilot'):
                campaign.run(self.args)
            cmd = lab.call_args.args[0]
            self.assertEqual(cmd[cmd.index('--planner-every') + 1], '4')
            self.assertNotIn('OPENROUTER_API_KEY', os.environ)
            self.assertFalse(cmd[cmd.index('--env-file') + 1].exists())
            data = (self.output / 'campaign.json').read_text()
            self.assertNotIn('secret-test-key', data)
            self.assertEqual(json.loads(data)['openrouter']['player'], campaign.router.PLAYER)
            self.assertEqual(json.loads(data)['openrouter']['flash'], campaign.router.FLASH)
            os.environ['OPENROUTER_API_KEY'] = 'secret-test-key'
            self.args.planner_every = 6
            with self.assertRaisesRegex(ValueError, 'configuration changed'):
                campaign.run(self.args)
            lab.assert_called_once()

    def test_timeout_stops_new_work_and_records_failure(self):
        with patch('subprocess.Popen') as lab, patch('os.killpg') as kill_group:
            child = lab.return_value.__enter__.return_value
            child.pid = 123
            child.wait.side_effect = campaign.subprocess.TimeoutExpired('lab', 3600)
            with self.assertRaisesRegex(ValueError, 'pilot'):
                campaign.run(self.args)
            self.assertTrue(lab.call_args.kwargs.get('start_new_session'))
            kill_group.assert_called_once_with(123, signal.SIGKILL)
        result = json.loads((self.output / 'cases/pilot/result.json').read_text())
        self.assertEqual(result['error'], 'TimeoutExpired')
        self.assertTrue(self.args.stop.is_set())

    def test_changed_decision_file_blocks_resume_without_storing_url(self):
        with patch('subprocess.Popen') as lab:
            with self.assertRaisesRegex(ValueError, 'pilot'):
                campaign.run(self.args)
            self.assertNotIn('first.invalid', (self.output / 'campaign.json').read_text())
            self.args.env_file.write_text('DECISION_URL=http://second.invalid\n')
            with self.assertRaisesRegex(ValueError, 'configuration changed'):
                campaign.run(self.args)
            lab.assert_called_once()

    def test_mismatched_override_is_not_saved_or_played(self):
        for field, value in [('game', 'Other'), ('system', 'snes')]:
            with self.subTest(field=field), patch('subprocess.Popen') as lab:
                folder = self.output / field
                folder.mkdir()
                override = self.manifest.parent / 'override.json'
                override.write_text(json.dumps(dict(guide(), **{field: value})))
                with self.assertRaisesRegex(ValueError, 'identifiers'):
                    campaign.guide_for(self.args, dict(self.rows[0], guide=override), folder)
                self.assertFalse((folder / 'guide.json').exists())
                lab.assert_not_called()

    def test_short_hold_rejected_before_research(self):
        for hold in ('1', '2'):
            argv = ['campaign', str(self.manifest), '--system', 'nes', '--hold', hold,
                    '--core', str(self.args.core), '--core-sha256', self.args.core_sha256,
                    '--env-file', str(self.args.env_file), '--output', str(self.output),
                    '--lab', str(self.args.lab), '--research']
            with patch.object(sys, 'argv', argv), redirect_stderr(StringIO()), patch('subprocess.Popen') as lab:
                with self.assertRaises(SystemExit):
                    campaign.main()
                lab.assert_not_called()
                self.assertFalse((self.output / 'campaign.json').exists())

    def test_stop_during_research_leaves_case_pending(self):
        self.args.cache = self.output / 'cache'
        self.args.research = True
        self.args.stop = campaign.threading.Event()
        self.args.key = 'test'
        row = dict(self.rows[0], content=self.args.core)
        del row['guide']

        def finish_reading(limit):
            self.args.stop.set()
            return json.dumps(response()).encode()

        with patch('playtest_research.http.client.HTTPSConnection') as conn, patch('subprocess.Popen') as lab:
            reply = conn.return_value.getresponse.return_value
            reply.status = 200
            reply.read.side_effect = finish_reading
            result = campaign.run_case(self.args, row)
            lab.assert_not_called()
            self.assertIsNone(result)
            self.assertFalse((self.output / 'cases/pilot/result.json').exists())

    def test_pilot_gate_and_pinned_resume(self):
        with patch('subprocess.Popen') as lab:
            lab.return_value.__enter__.return_value.wait.return_value = 1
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
