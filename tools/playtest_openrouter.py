"""Per-case loopback adapter: Lab's private V2 protocol to OpenRouter HTTPS."""

import base64
from contextlib import contextmanager
from http.client import HTTPException, HTTPSConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
from io import BytesIO
import json
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory
from threading import Thread

# Pin the catalog snapshots, not the chat router or a moving alias on resume.
PLAYER = 'typesafe/jev-1.16'
FLASH = 'deepseek/deepseek-v4.1-flash-1214'
PNG = 'data:image/png;base64,'
LIMIT = 32 * 1024 * 1024


def preflight(key):
    if not key or not key.isascii() or not key.isprintable() or any(c.isspace() for c in key):
        raise ValueError('--openrouter requires OPENROUTER_API_KEY in the environment')
    try:
        from PIL import Image, ImageOps  # noqa: F401
    except ImportError as error:
        raise ValueError('install Pillow for OpenRouter image preparation') from error


def screen(url):
    from PIL import Image, ImageOps

    if not url.startswith(PNG):
        raise ValueError('expected inline Lab PNG')
    with Image.open(BytesIO(base64.b64decode(url[len(PNG):], validate=True)), formats=['PNG']) as image:
        if max(image.size) > 512 or image.is_animated:
            raise ValueError('unexpected Lab screen')
        if min(image.size) >= 280:
            return url
        # Keep pixel edges sharp and the original aspect ratio on small systems.
        canvas = ImageOps.pad(image.convert('RGB'), (512, 512), method=Image.Resampling.NEAREST)
        buf = BytesIO()
        canvas.save(buf, format='PNG', compress_level=1)
        return PNG + base64.b64encode(buf.getvalue()).decode('ascii')


def decision(body):
    move, = body['decisions']
    criteria = {choice['key']: choice['description'] for choice in move['options']}
    if (move['type'] != 'choice' or move['id'] != 'move' or not 2 <= len(criteria) <= 8
            or len(criteria) != len(move['options'])):
        raise ValueError('expected one V2 move')
    state = [body['state']]
    for i, image in enumerate(body['images'], 1):
        state.extend([f'image {i}', {'type': 'image_url', 'image_url': {'url': screen(image)}}])
    # OpenRouter Decisions has no local order_passes parameter.
    return {'model': PLAYER, 'state': state, 'questions': {'move': {
        'type': 'choice', 'instructions': move['instructions'], 'criteria': criteria}}}


def planner(body):
    # Campaigns request advice, not an early finish. Zero is Lab's no-claim
    # value. Constrain the request rather than rewriting the model's reply.
    fields = body['response_format']['json_schema']['schema']['properties']
    fields['achieved_frame']['enum'] = [0]
    return {'model': FLASH, 'messages': body['messages'], 'temperature': body['temperature'],
            'response_format': body['response_format'], 'max_tokens': body['max_tokens'],
            'reasoning': {'effort': 'none'}, 'provider': {'require_parameters': True}}


def complete(connection, route, request, key, ledger):
    payload = json.dumps(request, allow_nan=False).encode()
    if len(payload) > LIMIT:
        raise ValueError('oversized model request')
    connection.request('POST', '/api/v1/' + route, payload,
                       {'Authorization': 'Bearer ' + key, 'Content-Type': 'application/json'})
    response = connection.getresponse()
    if response.status != 200:
        raise ValueError(f'OpenRouter returned HTTP {response.status}')
    reply = json.loads(response.read(2_000_000))
    model = reply['model']
    canonical = {PLAYER: 'typesafe/jev-1.16-20261216', FLASH: 'deepseek/deepseek-v4.1-flash-20261214'}
    if model not in (request['model'], canonical[request['model']]):
        raise ValueError('unexpected response model')
    with ledger.open('a') as log:
        print(json.dumps({'model': model, 'route': route, 'cost': reply['usage'].get('cost')},
                         allow_nan=False), file=log)
    if route == 'decisions':
        answer = reply['answers']['move']
        if (reply.get('truncated') or answer['type'] != 'choice'
                or answer['choice'] not in request['questions']['move']['criteria']):
            raise ValueError('invalid Jev choice')
        return {'model': model, 'decisions': [{'id': 'move', 'type': 'choice', 'choice': answer['choice']}]}
    if reply['choices'][0]['finish_reason'] != 'stop':
        raise ValueError('incomplete planner response')
    content = reply['choices'][0]['message']['content']
    if json.loads(content)['achieved_frame'] != 0:
        raise ValueError('unexpected early finish in coaching response')
    return {'model': model, 'choices': [{'finish_reason': 'stop', 'message': {'content': content}}]}


@contextmanager
def bridge(key, directory, planning):
    """Grant one Lab child a temporary lane, never the API credential."""
    lane = secrets.token_hex(24)
    path = f'/upstream/{lane}/v1/decisions'
    connection = HTTPSConnection('openrouter.ai', timeout=50)

    class Handler(BaseHTTPRequestHandler):
        timeout = 10

        def log_message(self, *args):
            pass  # No URLs, headers or model data in the terminal.

        def do_POST(self):
            try:
                length = int(self.headers.get('Content-Length', '0'))
                if not 0 < length <= LIMIT:
                    raise ValueError('bad request size')
                body = json.loads(self.rfile.read(length))
                if self.path == path:
                    route, request = 'decisions', decision(body)
                elif planning and self.path == '/v1/chat/completions' and body.get('model') == lane:
                    route, request = 'chat/completions', planner(body)
                else:
                    self.send_error(403)
                    return
                result = complete(connection, route, request, key, directory / 'usage.jsonl')
                data = json.dumps(result, allow_nan=False).encode()
            except (AttributeError, OSError, HTTPException, KeyError, IndexError, TypeError, ValueError):
                connection.close()
                self.send_error(502, 'OpenRouter request failed')
                return
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    with TemporaryDirectory() as tmp, HTTPServer(('127.0.0.1', 0), Handler) as server:
        config = Path(tmp) / 'decision.env'
        config.write_text(f'RETROFLUX_DECISION_URL=http://127.0.0.1:{server.server_port}{path}\n')
        thread = Thread(target=server.serve_forever, args=(0.1,))
        thread.start()
        try:
            yield config
        finally:
            server.shutdown()
            thread.join()
            connection.close()
