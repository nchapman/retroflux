# SPDX-License-Identifier: MIT
"""Compare trusted DSP sources with the current synthetic release benchmark."""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory

from tools.cpu_gate.build import BUILD_TIMEOUT, extract_revision


ROOT = Path(__file__).resolve().parents[1]
DSP = Path('crates/retroflux-dsp')


def build_pair(repo: Path, revision: str, scratch: Path) -> tuple[Path, Path]:
    commit = subprocess.check_output(
        ['git', 'rev-parse', '--verify', '--end-of-options', revision + '^{commit}'],
        cwd=repo, text=True, timeout=BUILD_TIMEOUT,
    ).strip()
    workspace = scratch / 'workspace'
    extract_revision(repo, 'HEAD', workspace)
    for path in (Path('Cargo.toml'), Path('Cargo.lock'), DSP / 'Cargo.toml'):
        shutil.copyfile(repo / path, workspace / path)
    examples = workspace / DSP / 'examples'
    if examples.exists():
        shutil.rmtree(examples)
    shutil.copytree(repo / DSP / 'examples', examples)

    # Keep Cargo identities and build paths identical without reusing stale artifacts.
    src = workspace / DSP / 'src'
    target = scratch / 'target'
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_BUILD_BUILD_DIR=str(target))
    executable = 'dsp_bench.exe' if os.name == 'nt' else 'dsp_bench'
    binaries = []
    for label in ('base', 'worktree'):
        shutil.rmtree(src)
        if label == 'base':
            extract_revision(repo, f'{commit}:{DSP.as_posix()}/src', src)
        else:
            shutil.copytree(repo / DSP / 'src', src)
        subprocess.run(['cargo', 'build', '--locked', '--offline', '--release',
                        '-p', 'retroflux-dsp', '--example', 'dsp_bench'],
                       cwd=workspace, env=env, check=True, timeout=BUILD_TIMEOUT)
        binary = scratch / f'{label}-{executable}'
        (target / 'release/examples' / executable).rename(binary)
        binaries.append(binary)
        shutil.rmtree(target)
    return binaries[0], binaries[1]


def parse_rows(output: str) -> dict:
    rows = {}
    for number, line in enumerate(output.splitlines(), 1):
        row = json.loads(line)
        name = row.get('name') if isinstance(row, dict) else None
        if not isinstance(name, str) or not name.strip() or not name.isprintable():
            raise ValueError(f'invalid workload name on line {number}')
        if name in rows:
            raise ValueError(f'duplicate workload: {name}')
        digest = row.get('digest')
        if not isinstance(digest, str) or not re.fullmatch('[0-9a-f]{64}', digest):
            raise ValueError(f'{name}: invalid digest')
        for key in ('pairs', 'elapsed_ns'):
            if type(row.get(key)) is not int or not 0 < row[key] < 2**128:
                raise ValueError(f'{name}: invalid {key}')
        for key in ('allocations', 'reallocations', 'deallocations'):
            if type(row.get(key)) is not int or row[key] != 0:
                raise ValueError(f'{name}: expected zero {key}')
        rows[name] = row
    if not rows:
        raise ValueError('empty benchmark output')
    return rows


def stats(changes):
    center = median(changes)
    mad = median(abs(value - center) for value in changes)
    positive = sum(value > 0 for value in changes)
    negative = sum(value < 0 for value in changes)
    signs = f'+{positive}/-{negative}/={len(changes) - positive - negative}'
    return center, mad, signs


def report(name, first, calibration, comparisons):
    def changes(samples):
        return [100 * (b[name]['elapsed_ns'] - a[name]['elapsed_ns']) / a[name]['elapsed_ns']
                for a, b in samples]

    aa, aa_mad, aa_signs = stats(changes(calibration))
    deltas = changes(comparisons)
    ab, ab_mad, ab_signs = stats(deltas)
    threshold = max(1, 2 * aa_mad, 2 * ab_mad)
    consistent = 4 * sum(delta > 0 for delta in deltas) >= 3 * len(deltas)
    flag = ' REVIEW slowdown' if ab > threshold and consistent else ''
    base, worktree = (median(pair[i][name]['elapsed_ns'] for pair in comparisons) / first['pairs']
                      for i in (0, 1))
    return (f'{name}: {base:.3f} -> {worktree:.3f} ns/pair (base -> worktree)\n'
            f'  A/A {aa:+.2f}% MAD {aa_mad:.2f} pp signs {aa_signs}; '
            f'A/B {ab:+.2f}% MAD {ab_mad:.2f} pp signs {ab_signs}; '
            f'threshold {threshold:.2f}%{flag}\n'
            f"  digest {first['digest']}")


def measure(base: Path, worktree: Path, pairs: int) -> list[str]:
    expected = {}

    def run(binary, rotation, phase):
        env = dict(os.environ, DSP_BENCH_ROTATION=str(rotation))
        output = subprocess.check_output([binary], cwd=binary.parent, env=env, text=True, timeout=300)
        label = f'{phase}, {binary.name}'
        try:
            rows = parse_rows(output)
        except ValueError as error:
            raise ValueError(f'{label}: {error}') from error
        if not expected:
            expected.update(rows)
        if rows.keys() != expected.keys():
            raise ValueError(f'{label}: workload names changed')
        for name, row in rows.items():
            for key in ('pairs', 'digest'):
                if row[key] != expected[name][key]:
                    raise ValueError(f'{label}: {name} {key} changed')
        return rows

    run(base, 0, 'warmup')
    run(worktree, 0, 'warmup')
    calibration, comparisons = [], []
    for index in range(pairs):
        rotation = index % len(expected)
        for phase, other, samples in (('A/A', base, calibration), ('A/B', worktree, comparisons)):
            order = (base, other) if index % 2 == 0 else (other, base)
            results = [run(binary, rotation, f'{phase} pair {index + 1}') for binary in order]
            # Alternate the logical sides even for A/A to expose run-order noise.
            if index % 2:
                results.reverse()
            samples.append(results)
    return [report(name, first, calibration, comparisons) for name, first in expected.items()]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', required=True, help='trusted Git revision')
    parser.add_argument('--pairs', type=int, default=8, help='pairs each for A/A and A/B (default: 8)')
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error('--pairs must be positive')
    try:
        with TemporaryDirectory(prefix='dsp-gate-') as directory:
            binaries = build_pair(ROOT, args.base, Path(directory))
            reports = measure(*binaries, args.pairs)
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        print(f'dsp gate: {error}', file=sys.stderr)
        return 1
    print(f'{args.pairs} pairs each; paired medians; signs +slower/-faster/=equal; timing advisory only')
    print(*reports, sep='\n')
    return 0


if __name__ == '__main__':
    sys.exit(main())
