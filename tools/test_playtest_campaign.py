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
            'choices': [{'finish_reason': 'stop', 'message': {'content': json.dumps(dict(guide(), startup_actions=[]))}}]}


class ResearchTests(unittest.TestCase):
    def test_one_search_healing_and_no_private_content(self):
        request = request_for('Example', 'nes')
        self.assertEqual(request['tools'], [{'type': 'openrouter:web_search', 'parameters': {
            'engine': 'parallel', 'mode': 'fast', 'max_uses': 1}}])
        self.assertTrue(request['response_format']['json_schema']['strict'])
        self.assertEqual(request['plugins'], [{'id': 'response-healing'}])
        self.assertEqual(parse_response(response())['guide'], dict(guide(), startup_actions=[]))

    def test_pinned_flash_requires_the_one_search_used_to_verify_a_guide(self):
        req = request_for('Example', 'nes', campaign.router.FLASH)
        self.assertEqual(req['model'], 'deepseek/deepseek-v4.1-flash-1214')
        self.assertEqual(req['tool_choice'], 'required')
        self.assertEqual(req['tools'][0]['parameters']['max_uses'], 1)

    def test_research_limits_extra_startup_buttons_to_the_selected_controller(self):
        for system, buttons in [('nes', {'b!', 'select!'}), ('genesis', {'y!', 'b!'}),
                                ('snes', {'x!', 'y!', 'l!', 'r!', 'b!', 'select!'}),
                                ('gba', {'b!', 'l!', 'r!', 'select!'}),
                                ('psx', {'a!', 'y!', 'x!', 'l!', 'r!', 'l2!', 'r2!', 'select!'}),
                                ('dc', {'a!', 'y!', 'x!', 'l2!', 'r2!'})]:
            request = request_for('Example', system)
            schema = request['response_format']['json_schema']['schema']
            self.assertIn('startup_actions', schema['required'])
            startup = schema['properties']['startup_actions']
            self.assertEqual(startup['maxItems'], 5)
            self.assertEqual(set(startup['items']['enum']), buttons | {'left', 'right', 'up', 'down'})
            prompt = request['messages'][0]['content']
            self.assertIn('startup_actions', prompt)
            for token in startup['items']['enum']:
                self.assertIn(token, prompt)

    def test_no_partial_json_or_unsubstantiated_search(self):
        for malformed in ('```json\n{}\n```', json.dumps(guide()) + '```', '{}', json.dumps(guide())):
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
                                    firmware=[], firmware_files=[],
                                    openrouter=False, planner_every=None, gemini_recovery=False, planner_rewind=False,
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

    def test_firmware_is_not_restricted_to_new_systems_or_live_play(self):
        self.args.firmware_files = [self.args.core]
        self.args.mode = 'auto'
        for system in ('dc', 'genesis'):
            self.args.system = system
            cmd = campaign.play_command(self.args, self.rows[0], self.output, guide(system))
            self.assertEqual(cmd[cmd.index('--firmware') + 1], f'{self.args.core.name}={self.args.core}')
            self.assertNotIn('--single-pad', cmd)

    def test_psx_defaults_to_single_pad_unless_controllers_are_explicit(self):
        self.args.system = 'psx'
        cmd = campaign.play_command(self.args, self.rows[0], self.output, guide('psx'))
        self.assertIn('--single-pad', cmd)
        self.args.controller = ['1=1']
        cmd = campaign.play_command(self.args, self.rows[0], self.output, guide('psx'))
        self.assertNotIn('--single-pad', cmd)
        self.assertIn('--reference-controller', cmd)

    def test_firmware_snapshot_pinned_for_play_review_and_resume(self):
        bios = self.manifest.parent / 'local = bios'
        bios.write_bytes(b'one')
        extra = self.manifest.parent / 'local-extra'
        extra.write_bytes(b'two')
        override = self.manifest.parent / 'override.json'
        override.write_text(json.dumps(guide('ng')))
        argv = ['campaign', str(self.manifest), '--system', 'ng', '--core', str(self.args.core),
                '--core-sha256', self.args.core_sha256, '--env-file', str(self.args.env_file),
                '--output', str(self.output), '--lab', str(self.args.lab)]
        flags = ['--firmware', f'neogeo.zip={bios}', '--firmware', f'extra.bin={extra}']
        expected = {'neogeo.zip': campaign.checksum(bios), 'extra.bin': campaign.checksum(extra)}
        snapshots = []

        def play(timeout):
            cmd = lab.call_args.args[0]
            self.assertNotIn('--single-pad', cmd)
            self.assertIn('select!', cmd)
            for i, flag in enumerate(cmd):
                if flag == '--firmware':
                    name, path = cmd[i + 1].split('=', 1)
                    self.assertEqual(Path(path).name, name)
                    snapshots.append(Path(path))
            bios.write_bytes(b'changed')
            cmd[cmd.index('--record-input') + 1].write_bytes(b'fixture')
            return 0

        def review(*args, firmware):
            self.assertEqual(firmware, snapshots)
            self.assertEqual({f.name: campaign.checksum(f) for f in firmware}, expected)
            args[-1].touch()

        info = json.dumps(dict(verified=True, checksum='fixture', frames=10))
        with patch.object(sys, 'argv', argv + flags), patch('subprocess.Popen') as lab, \
                patch('subprocess.check_output', return_value=info), patch('playtest_campaign.make_sheet', review):
            lab.return_value.__enter__.return_value.wait.side_effect = play
            self.assertEqual(campaign.main(), 0)
        self.assertTrue(all(not f.exists() for f in snapshots))
        pin = (self.output / 'campaign.json').read_text()
        self.assertNotIn(str(bios), pin)
        self.assertEqual(json.loads(pin)['firmware'], expected)
        for bad in (flags, flags[2:], []):
            with patch.object(sys, 'argv', argv + bad), redirect_stderr(StringIO()) as errors:
                self.assertEqual(campaign.main(), 2)
                self.assertIn('configuration changed', errors.getvalue())
        moved = bios.with_name('moved')
        moved.write_bytes(b'one')
        with patch.object(sys, 'argv', argv + flags[2:] + ['--firmware', f'neogeo.zip={moved}']):
            self.assertEqual(campaign.main(), 0)

    def test_invalid_firmware_rejected_before_research_or_pin(self):
        bios = self.args.core
        empty = self.manifest.parent / 'empty'
        empty.touch()
        for bad in ('invalid', 'bios=', f'../escape={bios}', f'CON.bin={bios}', f'BIOS={bios}',
                    f'name.={bios}', f'empty={empty}', f'directory={self.output}'):
            self.args.firmware = [f'bios={bios}', bad]
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, 'firmware'):
                campaign.run(self.args)
        self.assertFalse((self.output / 'campaign.json').exists())

    def test_planner_goal_requires_sustained_play_to_the_last_frame(self):
        self.args.planner_every = 4
        self.args.decisions, self.args.hold = 80, 24
        cmd = campaign.play_command(self.args, self.rows[0], self.output, guide())
        goal = cmd[cmd.index('--goal') + 1]
        self.assertIn('through frame 1920', goal)
        self.assertIn('achieved_frame=0', goal)
        self.assertIn('Example', goal)

    def test_recovery_requires_paid_coaching_and_rewind_requires_previews(self):
        self.args.gemini_recovery = True
        with self.assertRaisesRegex(ValueError, 'openrouter'):
            campaign.run(self.args)
        self.args.openrouter, self.args.env_file = True, None
        with self.assertRaisesRegex(ValueError, 'planner-every'):
            campaign.run(self.args)
        self.args.planner_every, self.args.planner_rewind = 4, True
        with self.assertRaisesRegex(ValueError, 'preview'):
            campaign.run(self.args)
        self.assertFalse((self.output / 'campaign.json').exists())
        self.args.mode = 'auto'
        cmd = campaign.play_command(self.args, self.rows[0], self.output, guide())
        self.assertIn('--planner-rewind', cmd)
        self.assertIn('evidence_frame=0', cmd[cmd.index('--goal') + 1])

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
            self.args.gemini_recovery = True
            with self.assertRaisesRegex(ValueError, 'configuration changed'):
                campaign.run(self.args)
            os.environ['OPENROUTER_API_KEY'] = 'secret-test-key'
            self.args.gemini_recovery = False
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

    def cache_completed_cases(self):
        rows = [*self.rows, dict(self.rows[1], id='third')]
        self.manifest.write_text(json.dumps(rows))
        for row in rows:
            folder = self.output / 'cases' / row['id']
            folder.mkdir(parents=True)
            route = folder / 'route.rfr'
            route.write_bytes(b'cached test fixture')
            (folder / 'review.png').touch()
            receipt = dict(file=route.name, sha256=campaign.checksum(route))
            (folder / 'capture.json').write_text(json.dumps(receipt))
            result = dict(id=row['id'], status='review', recording=route.name, frames=9,
                          checksum='sample', replay='matched')
            (folder / 'result.json').write_text(json.dumps(result))

    def test_stopping_new_work_does_not_hide_a_previous_match_later_in_the_queue(self):
        self.cache_completed_cases()
        self.args.stop = campaign.threading.Event()
        self.args.stop.set()
        self.args.retry_failed = True
        previous = campaign.run_case(self.args, campaign.cases(self.manifest)[-1])
        self.assertIsNotNone(previous)
        self.assertEqual(previous['replay'], 'matched')
        self.assertEqual(previous['id'], 'third')

    def test_approved_resume_uses_new_pool_size_and_keeps_completed_cases(self):
        self.cache_completed_cases()
        self.args.approve_pilot = ['9', 'jump']
        for jobs in (8, 32):
            self.args.jobs = jobs
            with patch('playtest_campaign.ThreadPoolExecutor', wraps=campaign.ThreadPoolExecutor) as pool:
                self.assertEqual(campaign.run(self.args), 0)
                pool.assert_called_once_with(max_workers=jobs)
            saved = json.loads((self.output / 'results.json').read_text())
            self.assertEqual([r['id'] for r in saved], ['pilot', 'next', 'third'])
            self.args.approve_pilot = None

    def test_job_limits_and_pilot_gate(self):
        argv = ['campaign', str(self.manifest), '--system', 'nes', '--core', str(self.args.core),
                '--core-sha256', self.args.core_sha256, '--env-file', str(self.args.env_file),
                '--output', str(self.output), '--lab', str(self.args.lab), '--approve-pilot', '1', 'jump']
        for jobs in (1, 8, 16, 32, 0, 33):
            with self.subTest(jobs=jobs), patch.object(sys, 'argv', argv + ['--jobs', str(jobs)]), \
                    redirect_stderr(StringIO()) as errors, patch('subprocess.Popen') as lab:
                if jobs in (0, 33):
                    with self.assertRaises(SystemExit):
                        campaign.main()
                    self.assertIn('--jobs', errors.getvalue())
                else:
                    self.assertEqual(campaign.main(), 2)
                    self.assertIn('review the pilot first', errors.getvalue())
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
