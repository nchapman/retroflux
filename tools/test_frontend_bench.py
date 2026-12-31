"""Device-free tests of the frontend performance gate."""
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from frontend_bench import SIZES, artifact, compare, one, verify_pulse, window_metrics


def matrix():
    return ''.join(f'''Vulkan {size} scanlines={shader}: Passed: Vulkan {size} scanlines={shader}
  Output: 211 frames, 0 repeats, 0 stereo samples
  Transfer: 0 GPU frames, 211 readbacks, 1.235 ms/callback
vulkan-bench: {size} GPU command executed (sync index 0)
hardware-bench: {size} 180 frames after 30 warmup: 60.00 fps, 2.123 ms process CPU/frame, 16.900 ms p95 interval
hardware-bench: 123456 bytes peak process RSS through frame 210
''' for size in SIZES for shader in ('false', 'true'))


class FrontendBench(unittest.TestCase):
    def test_builds_shared_pulse_in_sdk_and_player_in_checkout(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            dest = root / 'fixed'
            dest.mkdir()
            for package, name, kind, driver in (
                ('retroflux-pulse-libretro', 'libretroflux_pulse_libretro.so', 'cdylib',
                 [sys.executable, '-B', 'tools/sdk_cargo.py']),
                ('retroflux', 'retroflux', 'bin', ['cargo']),
            ):
                path = root / name
                path.write_text(package)
                output = json.dumps({
                    'reason': 'compiler-artifact',
                    'target': {'kind': [kind], 'name': package.replace('-', '_')},
                    'filenames': [str(path)], 'executable': str(path) if kind == 'bin' else None,
                })
                with patch('subprocess.check_output', return_value=output) as run:
                    result = artifact(root, dest, package, library=kind == 'cdylib')
                run.assert_called_once_with([
                    *driver, 'build', '--locked', '--release', '-p', package,
                    '--message-format=json-render-diagnostics', '--target-dir', root / 'target',
                ], cwd=root, text=True)
                self.assertEqual(result, dest / name)
                self.assertEqual(result.read_text(), package)

    def test_uses_within_pair_change_not_ratio_of_medians(self):
        pairs = [({'ms': a}, {'ms': b}) for a, b in [(10, 11), (10, 11), (20, 22), (100, 1)]]
        key, base, candidate, shift, mad, failed = next(compare(pairs, 5))
        self.assertEqual((key, base, candidate, shift, mad, failed), ('ms', 15, 11, 10, 0, True))

    def test_inconsistent_or_noisy_slowdowns_are_not_failures(self):
        for values in ([90, 90, 130, 130], [99, 101, 119, 120], [104] * 4):
            pairs = [({'ms': 100}, {'ms': b}) for b in values]
            self.assertFalse(next(compare(pairs, 5))[-1])

    def test_rejects_mismatched_cases_and_unusable_measurements(self):
        with self.assertRaises(ValueError):
            list(compare([({'ms': 1}, {'bytes': 1})], 5))
        for text in ('', '0 ms', '5 ms 6 ms'):
            with self.assertRaises(ValueError):
                one(text, r'(\d+) ms')

    def test_rejects_changed_pulse_work(self):
        report = '''  Last AV: 16x8 Rgb565, 60 fps, 48000 Hz
  Output: 1 frames, 0 repeats, 800 stereo samples
Frames: 1
Video: 1 presentations
Audio: 800 stereo frames'''
        verify_pulse(report, 1)
        for bad in [report.replace('800', '799'), report.replace('0 repeats', '1 repeats'),
                    report + '\n  Transfer: 0 GPU frames, 1 readbacks, 0.011 ms/callback']:
            with self.assertRaises(ValueError):
                verify_pulse(bad, 1)

    def test_window_matrix_requires_all_cases_and_completed_transfers(self):
        text = matrix()
        rows = window_metrics(text)
        self.assertEqual(len(rows), 24)
        self.assertEqual(rows['vulkan.2560x1920.scanlines_true.transfer_ms'], 1.235)
        for before, after in [('211 readbacks', '210 readbacks'), ('GPU command executed', ''),
                              ('scanlines=true:', 'scanlines=false:'), ('Vulkan 320x240', 'skipped'),
                              ('211', '209'), ('peak process RSS', 'RSS')]:
            with self.subTest(before=before), self.assertRaises(ValueError):
                window_metrics(text.replace(before, after))


if __name__ == '__main__':
    unittest.main()
