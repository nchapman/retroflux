"""Exercise the V2 wire translation, never a live or simulated game session."""

import base64
from http.client import HTTPConnection
from io import BytesIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from urllib.parse import urlsplit

import playtest_openrouter as router


class RouterTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.move = {'state': 'Now: no image', 'images': [], 'order_passes': 2, 'decisions': [{
            'id': 'move', 'type': 'choice', 'instructions': 'Stay alive', 'options': [
                {'key': 'A', 'description': 'idle'}, {'key': 'B', 'description': 'right+a!'}]}]}

    def test_images_preserve_order_and_grid_and_pad_small_frames(self):
        try:
            from PIL import Image
        except ImportError:
            self.skipTest('Pillow required only for OpenRouter campaigns')

        def png(size):
            data = BytesIO()
            Image.new('RGB', size, 'red').save(data, 'PNG')
            return router.PNG + base64.b64encode(data.getvalue()).decode()

        grid = png((512, 512))
        req = router.decision(dict(self.move, images=[png((256, 224)), grid]))
        self.assertEqual(req['state'][1::2], ['image 1', 'image 2'])
        self.assertEqual(req['state'][4]['image_url']['url'], grid)
        first = req['state'][2]['image_url']['url']
        with Image.open(BytesIO(base64.b64decode(first[len(router.PNG):]))) as image:
            self.assertEqual(image.size, (512, 512))
            self.assertEqual(image.getpixel((0, 0)), (0, 0, 0))
            self.assertEqual(image.getpixel((256, 256)), (255, 0, 0))
        with self.assertRaises(ValueError):
            router.screen('https://invalid.test/image.png')

    def post(self, url, path, body):
        client = HTTPConnection(url.hostname, url.port, timeout=3)
        try:
            client.request('POST', path, json.dumps(body))
            response = client.getresponse()
            return response.status, response.read()
        finally:
            client.close()

    def test_campaign_planner_cannot_end_the_recording_on_a_waypoint(self):
        schema = {'properties': {'achieved_frame': {'type': 'integer', 'enum': [0, 120, 240]}}}
        request = router.planner({'messages': [], 'temperature': 0.2, 'max_tokens': 384,
                                  'response_format': {'type': 'json_schema', 'json_schema': {'schema': schema}}})
        fields = request['response_format']['json_schema']['schema']['properties']
        self.assertEqual(fields['achieved_frame']['enum'], [0])

    def test_private_lane_routes_moves_and_chat_to_separate_fixed_models(self):
        with patch('playtest_openrouter.HTTPSConnection', autospec=True) as https:
            upstream = https.return_value
            with router.bridge('private-key', self.root, True) as config:
                url = urlsplit(config.read_text().strip().split('=', 1)[1])
                self.assertNotIn('private-key', config.read_text())
                self.assertEqual(self.post(url, '/v1/decisions', self.move)[0], 403)
                self.assertEqual(self.post(url, '/v1/chat/completions', {'model': 'wrong'})[0], 403)
                upstream.request.assert_not_called()
                response = upstream.getresponse.return_value
                response.status = 200
                response.read.return_value = json.dumps({
                    'model': router.PLAYER, 'answers': {'move': {'type': 'choice', 'choice': 'B'}},
                    'usage': {'cost': 0.001}}).encode()
                code, data = self.post(url, url.path, self.move)
                self.assertEqual(code, 200)
                self.assertEqual(json.loads(data)['decisions'], [{'id': 'move', 'type': 'choice', 'choice': 'B'}])
                method, path, payload, headers = upstream.request.call_args.args
                self.assertEqual((method, path), ('POST', '/api/v1/decisions'))
                self.assertEqual(headers['Authorization'], 'Bearer private-key')
                request = json.loads(payload)
                self.assertEqual(request['questions']['move']['criteria'], {'A': 'idle', 'B': 'right+a!'})
                self.assertNotIn('order_passes', request)
                choice = {'finish_reason': 'stop', 'message': {'content': '{"achieved_frame":0}'}}
                response.read.return_value = json.dumps({'model': router.FLASH, 'choices': [choice],
                                                         'usage': {'cost': 0.002}}).encode()
                chat = {'model': url.path.split('/')[2], 'temperature': .2, 'messages': [],
                        'response_format': {'type': 'json_schema', 'json_schema': {'schema': {
                            'properties': {'achieved_frame': {'type': 'integer', 'enum': [0, 120]}}}}},
                        'max_tokens': 384}
                code, data = self.post(url, '/v1/chat/completions', chat)
                self.assertEqual(code, 200)
                self.assertEqual(json.loads(data)['choices'], [choice])
                _, path, payload, _ = upstream.request.call_args.args
                self.assertEqual(path, '/api/v1/chat/completions')
                self.assertEqual(json.loads(payload)['model'], router.FLASH)
                self.assertNotIn(chat['model'].encode(), payload)
            self.assertFalse(config.exists())
            ledger = (self.root / 'usage.jsonl').read_text()
            self.assertEqual([json.loads(line)['cost'] for line in ledger.splitlines()], [0.001, 0.002])
            self.assertNotIn('private-key', ledger)
            self.assertNotIn('Stay alive', ledger)

    def test_invalid_choice_and_provider_error_do_not_leak_response_or_retry(self):
        with patch('playtest_openrouter.HTTPSConnection', autospec=True) as https:
            with router.bridge('private-key', self.root, False) as config:
                url = urlsplit(config.read_text().strip().split('=', 1)[1])
                response = https.return_value.getresponse.return_value
                response.read.return_value = json.dumps({
                    'model': router.PLAYER, 'answers': {'move': {'type': 'choice', 'choice': 'private'}},
                    'usage': {'cost': 0.001}}).encode()
                for status in [200, 429, 302]:
                    response.status = status
                    code, data = self.post(url, url.path, self.move)
                    self.assertEqual(code, 502)
                    self.assertNotIn(b'private', data)
                self.assertEqual(https.return_value.request.call_count, 3)
