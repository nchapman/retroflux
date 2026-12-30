"""Render a private replay review PNG using the matching Unix Lab build."""

from contextlib import contextmanager
import json
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import tempfile
import zlib


# recording/inspect.rs emits complete changed pads, in frame and player order.
BUTTONS = 'B Y Select Start Up Down Left Right A X L R L2 R2 L3 R3'.split()
PAD = struct.Struct('<Hhhhh')
TIMEOUT = 30
MAX_SAMPLES = 128
WIDTH, HEIGHT = 160, 120
CELL_W, CELL_H = WIDTH + 4, HEIGHT + 18


def _recording(lab, recording, command, *args):
    result = subprocess.run([lab, 'recording', command, '--json', *args, '--', recording],
                            stdout=subprocess.PIPE, check=True, timeout=TIMEOUT)
    return json.loads(result.stdout)


def _steps(lab, recording, last):
    # Bound inspection JSON even when every pad changes every frame. Lab emits
    # all four initial pads again at the start of each inclusive range.
    batch = 4096
    for first in range(1, last + 1, batch):
        end = min(first + batch - 1, last)
        report = _recording(lab, recording, 'inspect', '--frames', f'{first}-{end}')
        if (report['first'], report['last']) != (first, end):
            raise ValueError('unexpected Lab recording range')
        changes = iter(report['changes'])
        row = next(changes, None)
        pads = [None] * 4
        for frame in range(first, end + 1):
            while row is not None and row['frame'] == frame:
                player = row['player']
                if not 1 <= player <= 4:
                    raise ValueError('invalid Lab player number')
                buttons = sum(1 << BUTTONS.index(name) for name in row['buttons'])
                pads[player - 1] = PAD.pack(buttons, *row['left'], *row['right'])
                row = next(changes, None)
            if None in pads:
                raise ValueError('incomplete initial Lab pad state')
            yield frame, b'\x01\0\0' + b''.join(pads)
        if row is not None:
            raise ValueError('out-of-order Lab input changes')


def _read(stream, size):
    data = stream.read(size)
    if len(data) != size:
        raise RuntimeError(f'truncated Lab worker response ({len(data)}/{size} bytes)')
    return data


def _summary(stream, frame, *, final=False):
    # diff/peer.rs: status and unavailable mask, then one digest per channel.
    status, unavailable = _read(stream, 2)
    if unavailable or (status and not (final and status == 1)):
        raise RuntimeError(f'Lab worker at frame {frame}: status {status}, unavailable {unavailable}')
    _read(stream, 3 * 32)


# Small 3x5 digits, doubled for legibility without requiring fonts or Pillow.
DIGITS = ('75557', '26227', '71747', '71717', '55711',
          '74717', '74757', '71111', '75757', '75717')


def _tile(rows, index, frame, stream):
    x, y = index % 8 * CELL_W + 2, index // 8 * CELL_H
    size, = struct.unpack('<I', _read(stream, 4))
    if size:
        if not 12 <= size <= 16 * 1024 * 1024 + 12:
            raise ValueError(f'invalid screen size at frame {frame}: {size}')
        w, h, _ = struct.unpack('<III', _read(stream, 12))
        if not w or not h or size != 12 + w * h * 4:
            raise ValueError(f'invalid screen dimensions at frame {frame}: {w}x{h}')
        rgba = _read(stream, size - 12)
        width = min(WIDTH, max(1, w * HEIGHT // h))
        height = min(HEIGHT, max(1, h * WIDTH // w))
        offsets = [4 * (i * w // width) for i in range(width)]
        left = 1 + 3 * (x + (WIDTH - width) // 2)
        for j in range(height):
            start = 4 * w * (j * h // height)
            line = rows[y + (HEIGHT - height) // 2 + j]
            line[left:left + width * 3] = b''.join(rgba[start + i:start + i + 3] for i in offsets)

    # No visible screen yet is legal at boot. Distinguish it from black video.
    color = b'\xff\xff\xff' if size else b'\xff\x90\x20'
    for digit in str(frame):
        for j, mask in enumerate(DIGITS[int(digit)]):
            for i in range(3):
                if int(mask) & (4 >> i):
                    left = 1 + 3 * (x + 2 * i)
                    top = y + HEIGHT + 3 + 2 * j
                    for line in rows[top:top + 2]:
                        line[left:left + 6] = color * 2
        x += 8
    return bool(size)


def _save(output, rows):
    def chunk(tag, data):
        return struct.pack('>I', len(data)) + tag + data + struct.pack('>I', zlib.crc32(tag + data))

    width = (len(rows[0]) - 1) // 3  # Each RGB scanline starts with filter byte zero.
    header = struct.pack('>IIBBBBB', width, len(rows), 8, 2, 0, 0, 0)
    output.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as work:
        png = Path(work) / 'sheet.png'
        png.write_bytes(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', header)
                        + chunk(b'IDAT', zlib.compress(b''.join(rows))) + chunk(b'IEND', b''))
        png.chmod(0o600)
        png.replace(output)


@contextmanager
def _worker(lab, core, content, options, controllers, single_pad, firmware):
    local, remote = socket.socketpair()
    with local, remote, tempfile.TemporaryDirectory() as work:
        local.settimeout(TIMEOUT)
        # diff-worker takes an isolated system directory, not --firmware flags.
        system = Path(work) / 'system'
        system.mkdir()
        for file in firmware:
            shutil.copyfile(file, system / file.name)
        command = [lab, 'diff-worker', '--core', core, '--recording', '--work', work,
                   '--compare', 'video,audio,av']
        if single_pad:
            command.append('--single-pad')
        for controller in controllers:
            command.extend(['--controller', controller])
        for option in options:
            command.extend(['--set-option', option])
        command.extend(['--', content])
        worker = subprocess.Popen(command, stdin=remote, stdout=subprocess.DEVNULL)
        remote.close()
        try:
            with local.makefile('rb') as stream:
                if controllers and _read(stream, 1) != b'\0':
                    raise RuntimeError('Lab worker rejected controller selection')
                yield local, stream
                local.sendall(b'\x03\0\0')
                if _read(stream, 1) != b'\x03' or worker.wait(timeout=TIMEOUT):
                    raise RuntimeError('Lab worker teardown failed')
        finally:
            if worker.poll() is None:
                worker.kill()
                worker.wait()


def make_sheet(lab: Path, core: Path, content: Path, recording: Path, options: list[str],
               controllers: list[str], output: Path, *, firmware=()) -> None:
    """Replay from power-on. Labels are one-based frame numbers (orange: no video yet)."""
    if output.suffix.lower() != '.png':
        raise ValueError('expected a .png contact sheet')
    info = _recording(lab, recording, 'info')
    last = info['frames']
    if not info['verified'] or last < 1:
        raise ValueError('expected a verified, nonempty recording')
    if info['single_pad'] and controllers:
        raise ValueError('single-pad recording conflicts with explicit controllers')
    if 'reference_controllers' in info and sorted(info['reference_controllers']) != sorted(controllers):
        raise ValueError('reference controllers do not match recording')
    stride = (last + MAX_SAMPLES - 1) // MAX_SAMPLES
    count = (last + stride - 1) // stride
    rows = [bytearray(1 + 3 * min(count, 8) * CELL_W) for _ in range((count + 7) // 8 * CELL_H)]
    with _worker(lab, core, content, options, controllers, info['single_pad'], firmware) as (local, stream):
        if _read(stream, 32).hex() != info['content_id']:
            raise ValueError('recording content ID does not match Lab worker')
        _summary(stream, 0)
        visible = False
        for frame, step in _steps(lab, recording, last):
            local.sendall(step)
            _summary(stream, frame, final=frame == last)
            if frame % stride == 0 or frame == last:
                local.sendall(b'\x04\0\0')
                visible |= _tile(rows, (frame - 1) // stride, frame, stream)
    if not visible:
        raise ValueError('Lab worker produced no visible screens')
    _save(output, rows)
