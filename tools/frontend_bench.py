"""Alternate trusted release builds, comparing the same frontend work in each pair."""
import argparse
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
from statistics import median
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
FRAMES = 600_000
SIZES = ('320x240', '1280x960', '2560x1920')


def artifact(root, dest, package, *args, test=False, library=False):
    action = ['test', '--no-run'] if test else ['build']
    driver = [sys.executable, '-B', 'tools/sdk_cargo.py'] if library else ['cargo']
    cmd = [*driver, *action, '--locked', '--release', '-p', package,
           '--message-format=json-render-diagnostics', '--target-dir', root / 'target', *args]
    lines = subprocess.check_output(cmd, cwd=root, text=True).splitlines()
    paths = []
    for item in map(json.loads, lines):
        if item['reason'] != 'compiler-artifact':
            continue
        if library and 'cdylib' in item['target']['kind'] and item['target']['name'] == package.replace('-', '_'):
            paths.extend(p for p in item['filenames'] if p.endswith(('.so', '.dylib')))
        elif not library and item['executable'] and 'custom-build' not in item['target']['kind']:
            paths.append(item['executable'])
    if len(paths) != 1:
        raise ValueError(f'expected one release artifact for {package}, got {paths}')
    # Keep the binaries fixed for every pair, even if Cargo relinks during setup.
    return Path(shutil.copy2(paths[0], dest))


def build(root, dest, vulkan):
    dest.mkdir()
    if vulkan:
        return {'window': artifact(root, dest, 'retroflux', '--test', 'hardware_macos', test=True)}
    return {
        'cli': artifact(root, dest, 'retroflux', '--bin', 'retroflux'),
        'audio': artifact(root, dest, 'retroflux-audio', '--lib', test=True),
        'video': artifact(root, dest, 'retroflux-video', '--lib', '--no-default-features', test=True),
    }


def run(cmd, cwd):
    start = time.perf_counter_ns()
    result = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=240,
                            env={**os.environ, 'LC_ALL': 'C'})
    elapsed_ms = (time.perf_counter_ns() - start) / 1e6
    if result.returncode:
        raise ValueError(f'{cmd[0]} failed: {result.stdout[-1000:]} {result.stderr[-1000:]}')
    return result.stdout + '\n' + result.stderr, elapsed_ms


def one(text, pattern):
    matches = re.findall(pattern, text, re.MULTILINE)
    if len(matches) != 1:
        raise ValueError(f'expected exactly one match for {pattern!r}, got {len(matches)}')
    value = float(matches[0])
    if not math.isfinite(value) or value <= 0:
        raise ValueError(f'invalid measurement: {value}')
    return value


def verify_pulse(text, frames):
    lines = text.splitlines()
    for line in (f'Frames: {frames}', f'Video: {frames} presentations',
                 f'Audio: {frames * 800} stereo frames',
                 f'  Output: {frames} frames, 0 repeats, {frames * 800} stereo samples',
                 '  Last AV: 16x8 Rgb565, 60 fps, 48000 Hz'):
        if lines.count(line) != 1 or 'Transfer:' in text:
            raise ValueError(f'unexpected software Pulse output for {frames} frames: {text[-1500:]}')


def software(binaries, core, work):
    def pulse(n):
        return [binaries['cli'], 'run', '--headless', '--no-save-ram', '--compatibility-report',
                '--core', core, '--frames', str(n)]

    text, startup = run(pulse(1), work)
    verify_pulse(text, 1)
    text, wall = run(pulse(FRAMES), work)
    verify_pulse(text, FRAMES)
    # Separate process: the time wrapper must not contribute to startup or wall time.
    mac = sys.platform == 'darwin'
    text, _ = run(['/usr/bin/time', '-l' if mac else '-v', *pulse(FRAMES)], work)
    verify_pulse(text, FRAMES)
    rss = (one(text, r'^\s*(\d+) +maximum resident set size$') if mac else
           one(text, r'Maximum resident set size \(kbytes\): (\d+)$') * 1024)
    rows = {'pulse.launch_ms': startup, f'pulse.{FRAMES}_ms': wall, 'pulse.peak_bytes': rss}
    flags = ['--ignored', '--nocapture', '--test-threads=1']
    audio, _ = run([binaries['audio'], 'benchmark_stereo_pipeline', *flags], work)
    for hz in (32768, 44100, 48000, 96000):
        rows[f'audio.{hz}.us_step'] = one(audio, rf'{hz} -> 48000 Hz: ([\d.]+) µs/step')
    video, _ = run([binaries['video'], 'benchmark_', *flags], work)
    rows['video.xrgb.us_frame'] = one(video, r'320x240 XRGB8888 conversion and handoff: ([\d.]+) µs/frame')
    for size in ('640x480', '752x560'):
        rows[f'video.fit.{size}.us_frame'] = one(video, rf'RGB565 -> {size} Fit including handoff: ([\d.]+) µs/frame')
    return rows


def window_metrics(text):
    rows = {}
    parts = re.split(r'^Vulkan (\d+x\d+) scanlines=(true|false): ', text, flags=re.MULTILINE)
    if len(parts) != 19:
        raise ValueError('expected six Vulkan cases')
    for i in range(1, len(parts), 3):
        size, shader, case = parts[i:i + 3]
        key = f'vulkan.{size}.scanlines_{shader}'
        if size not in SIZES or key + '.cpu_ms' in rows:
            raise ValueError(f'unexpected or repeated Vulkan case: {key}')
        frames = one(case, r'Output: (\d+) frames, 0 repeats,')
        readbacks = one(case, r'Transfer: 0 GPU frames, (\d+) readbacks,')
        if frames < 210 or frames != readbacks or f'{size} GPU command executed' not in case:
            raise ValueError(f'incomplete Vulkan readback: {key}')
        rows[key + '.cpu_ms'] = one(case, rf'{size} 180 frames after 30 warmup: [\d.]+ fps, ([\d.]+) ms process CPU/frame')
        rows[key + '.p95_ms'] = one(case, r'([\d.]+) ms p95 interval')
        rows[key + '.transfer_ms'] = one(case, r'([\d.]+) ms/callback')
        rows[key + '.peak_bytes'] = one(case, r'(\d+) bytes peak process RSS through frame 210')
    return rows


def compare(pairs, threshold):
    keys = pairs[0][0].keys()
    if not keys or any(row.keys() != keys for pair in pairs for row in pair):
        raise ValueError('benchmark cases differ')
    for key in keys:
        base, candidate = zip(*[(a[key], b[key]) for a, b in pairs])
        changes = [100 * (b - a) / a for a, b in zip(base, candidate)]
        shift = median(changes)
        mad = median(abs(value - shift) for value in changes)
        regression = shift >= threshold and shift > 2 * mad and sum(c > 0 for c in changes) >= 0.75 * len(pairs)
        yield key, median(base), median(candidate), shift, mad, regression


def measure(args, tmp):
    if args.base != ROOT and (args.base / 'target').resolve() == (ROOT / 'target').resolve():
        raise ValueError('use distinct target directories to avoid cross-checkout artifact reuse')
    base = build(args.base, tmp / 'base', args.macos_vulkan)
    candidate = base if args.base == ROOT else build(ROOT, tmp / 'candidate', args.macos_vulkan)
    if not args.macos_vulkan:
        core = artifact(ROOT, tmp, 'retroflux-pulse-libretro', '--lib', library=True)

    def trial(binaries):
        with tempfile.TemporaryDirectory(dir=tmp) as work:
            if args.macos_vulkan:
                output, _ = run([binaries['window'], 'vulkan_readback_baseline', '--ignored', '--exact'], work)
                return window_metrics(output)
            return software(binaries, core, work)

    trial(base)
    trial(candidate)
    pairs = []
    for i in range(args.pairs):
        if i % 2:
            b, a = trial(candidate), trial(base)
        else:
            a, b = trial(base), trial(candidate)
        pairs.append((a, b))
    return pairs


def revision(root):
    def git(*args):
        return subprocess.check_output(['git', *args], cwd=root, text=True).strip()
    return {'commit': git('rev-parse', 'HEAD'), 'dirty': bool(git('status', '--porcelain'))}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', type=Path, required=True, help='trusted baseline checkout; . for A/A')
    parser.add_argument('--pairs', type=int, default=6)
    parser.add_argument('--threshold', type=float, default=5, help='minimum slowdown percent')
    parser.add_argument('--macos-vulkan', action='store_true', help='run the windowed matrix instead')
    parser.add_argument('--json', type=Path, help='create a new local file with raw pairs')
    args = parser.parse_args()
    args.base = args.base.resolve()
    if args.pairs < 4 or args.pairs % 2 or not (0 < args.threshold < math.inf):
        parser.error('use an even number of pairs >= 4 and a positive finite threshold')
    if sys.platform not in ('linux', 'darwin') or (args.macos_vulkan and sys.platform != 'darwin'):
        parser.error('requires Linux or macOS; the Vulkan matrix requires macOS')
    if not (args.base / 'Cargo.toml').is_file():
        parser.error('expected a baseline workspace')
    metadata = {'platform': platform.system(), 'arch': platform.machine(),
                'base': revision(args.base), 'candidate': revision(ROOT),
                'threshold_pct': args.threshold}
    print(f"Comparing {metadata['base']} -> {metadata['candidate']}", flush=True)
    with tempfile.TemporaryDirectory() as tmp:
        pairs = measure(args, Path(tmp))
    if args.json:
        with args.json.open('x') as output:
            json.dump({**metadata, 'pairs': pairs}, output, indent=2)
    failed = False
    print('metric: baseline -> candidate, paired change (MAD in percentage points)')
    for key, a, b, shift, mad, regression in compare(pairs, args.threshold):
        print(f'{key}: {a:.3f} -> {b:.3f}, {shift:+.2f}% ({mad:.2f})', 'REGRESSION' if regression else '')
        failed |= regression
    return 1 if failed else 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f'frontend benchmark failed: {error}')
