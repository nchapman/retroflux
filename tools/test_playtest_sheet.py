"""Offline Lab wire fixtures. Never run a core or load game content."""

import json
from pathlib import Path
import struct
import tempfile
import unittest
import zlib

if __package__:
    from . import playtest_sheet as sheet
else:
    import playtest_sheet as sheet


LAB = r'''#!/usr/bin/env python3
import json, socket, struct, sys
from pathlib import Path

root = Path(__file__).parent
args = sys.argv[1:]
if args[0] == 'recording':
    config = json.loads(Path(args[-1]).read_text())
    if args[1] == 'info':
        print(json.dumps(dict(config, verified=True, content_id='ab' * 32)))
    else:
        first, last = map(int, args[args.index('--frames') + 1].split('-'))
        changes = [dict(frame=first, player=p, buttons=['B','Start','R3'],
                        left=[-32768,p], right=[-p,32767]) for p in range(1,5)]
        if first < last:
            changes.append(dict(frame=first+1, player=3, buttons=[], left=[0,0], right=[0,0]))
        print(json.dumps(dict(first=first, last=last, changes=changes)))
    sys.exit()

assert args[0] == 'diff-worker' and args[-2] == '--'
(root / 'args').write_text(json.dumps(args))
mode = args[-1]
if mode == 'firmware':
    system = Path(args[args.index('--work') + 1]) / 'system'
    assert {file.name: file.read_bytes() for file in system.iterdir()} == {'bios.bin': b'one', 'extra': b'two'}
    (system / 'bios.bin').write_bytes(b'changed')
sock = socket.socket(fileno=0)
if '--controller' in args:
    sock.sendall(bytes([int(mode == 'reject')]))
    if mode == 'reject':
        sys.exit()
sock.sendall(bytes.fromhex(('cd' if mode == 'wrong' else 'ab') * 32) + bytes(98))
frame = 0
with sock.makefile('rb') as f, (root / 'steps').open('wb') as steps, (root / 'samples').open('w') as samples:
    while True:
        request = f.read(3)
        if request == bytes([1,0,0]):
            steps.write(f.read(40))
            frame += 1
            if mode == 'short':
                sock.sendall(bytes(90))
                break
            status = int(mode == 'shutdown')
            unavailable = 0
            if frame == 3:
                if mode in ('final', 'unavailable'):
                    status = 1
                    unavailable = int(mode == 'unavailable')
                elif mode == 'invalid':
                    status = 2
            sock.sendall(bytes([status, unavailable]) + bytes(96))
        elif request == bytes([4,0,0]):
            print(frame, file=samples)
            if mode == 'oversize':
                sock.sendall(bytes([255]) * 4)
            elif mode == 'empty' or frame == 1:
                sock.sendall(bytes(4))
            else:
                sock.sendall(struct.pack('<IIII', 16, 2 if mode == 'bad' else 1, 1, 1)
                             + bytes([frame % 256, 50, 100, 255]))
        elif request == bytes([3,0,0]):
            sock.sendall(bytes([3]))
            sys.exit(int(mode == 'exit'))
        else:
            break
'''


class SheetTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.lab = self.root / 'lab'
        self.lab.write_text(LAB)
        self.lab.chmod(0o700)
        self.output = self.root / 'private' / 'sheet.png'

    def render(self, mode='ok', frames=3, controllers=(), single_pad=False, firmware=(), **metadata):
        recording = self.root / 'input.rfr'
        recording.write_text(json.dumps(dict(frames=frames, single_pad=single_pad, **metadata)))
        sheet.make_sheet(self.lab, Path('core'), Path(mode), recording, ['format=test'],
                         list(controllers), self.output, firmware=firmware)
        return json.loads((self.root / 'args').read_text())

    def test_worker_receives_isolated_firmware_copies(self):
        bios, extra = self.root / 'bios.bin', self.root / 'extra'
        bios.write_bytes(b'one')
        extra.write_bytes(b'two')
        args = self.render('firmware', firmware=[bios, extra], single_pad=True)
        self.assertEqual(bios.read_bytes(), b'one')
        self.assertFalse(Path(args[args.index('--work') + 1]).exists())
        self.assertNotIn('--firmware', args)

    def test_duplex_replay_and_png(self):
        args = self.render(controllers=['2=257', '4=0'], reference_controllers=['4=0', '2=257'])
        self.assertEqual(args[args.index('--compare'):], [
            '--compare', 'video,audio,av', '--controller', '2=257', '--controller', '4=0',
            '--set-option', 'format=test', '--', 'ok'])
        self.assertFalse(Path(args[args.index('--work') + 1]).exists())
        initial = b''.join(struct.pack('<Hhhhh', 0x8009, -32768, p, -p, 32767) for p in range(1, 5))
        released = initial[:20] + bytes(10) + initial[30:]
        self.assertEqual((self.root / 'steps').read_bytes(), initial + released * 2)
        self.assertEqual(self.output.stat().st_mode & 0o777, 0o600)
        png = self.output.read_bytes()
        self.assertEqual(png[:8], b'\x89PNG\r\n\x1a\n')
        width, height = struct.unpack_from('>II', png, 16)
        self.assertEqual((width, height), (3 * sheet.CELL_W, sheet.CELL_H))
        rows = zlib.decompress(png[41:-16])
        self.assertEqual(len(rows), height * (1 + width * 3))
        self.assertIn(bytes([2, 50, 100]) * 10, rows)
        self.assertIn(bytes([3, 50, 100]) * 10, rows)
        labels = rows[sheet.HEIGHT * (1 + width * 3):]
        self.assertIn(b'\xff\x90\x20', labels)
        self.assertIn(b'\xff\xff\xff', labels)

    def test_full_campaign_bounded_samples_no_controller_handshake(self):
        args = self.render(frames=256 * 60, single_pad=True)
        self.assertIn('--single-pad', args)
        self.assertEqual((self.root / 'steps').stat().st_size, 256 * 60 * 40)
        samples = (self.root / 'samples').read_text().splitlines()
        self.assertEqual(list(map(int, samples)), list(range(120, 15361, 120)))
        self.assertLess(self.output.stat().st_size, 10_000_000)

    def test_bad_recording_metadata_stops_before_core_launch(self):
        with self.assertRaisesRegex(ValueError, 'nonempty'):
            self.render(frames=0)
        with self.assertRaisesRegex(ValueError, 'single-pad'):
            self.render(single_pad=True, controllers=['2=0'])
        with self.assertRaisesRegex(ValueError, 'reference controllers'):
            self.render(reference_controllers=['2=257'])
        self.assertFalse((self.root / 'args').exists())

    def test_final_shutdown_still_samples_last_screen(self):
        self.render('final')
        self.assertTrue(self.output.exists())
        self.assertEqual((self.root / 'samples').read_text().splitlines(), ['1', '2', '3'])

    def test_replay_errors_do_not_publish(self):
        for mode, reason in [('reject', 'controller'), ('wrong', 'content ID'),
                             ('oversize', 'screen size'), ('bad', 'dimensions'),
                             ('empty', 'no visible'), ('short', 'truncated'),
                             ('shutdown', 'frame 1'), ('invalid', 'frame 3'),
                             ('unavailable', 'frame 3'), ('exit', 'teardown')]:
            with self.subTest(mode=mode), self.assertRaisesRegex((RuntimeError, ValueError), reason):
                self.render(mode, controllers=['1=1'])
            self.assertFalse(self.output.exists())


if __name__ == '__main__':
    unittest.main()
