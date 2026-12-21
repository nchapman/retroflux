# SPDX-License-Identifier: MIT
"""Digest-checked paired CPU measurements for two prebuilt SDK benchmarks."""

from pathlib import Path, PureWindowsPath
from statistics import median
import subprocess

from templates.emulator.tools.bench_compare import summarize, trial


def _run(binary, workload, timeout, label):
    try:
        cases = trial(binary, workload, timeout)
    except subprocess.TimeoutExpired:
        raise ValueError(f'{label}: benchmark timed out after {timeout}s') from None
    except subprocess.CalledProcessError as error:
        raise ValueError(f'{label}: benchmark exited with status {error.returncode}') from None
    except (OSError, subprocess.SubprocessError, OverflowError):
        raise ValueError(f'{label}: cannot run benchmark') from None
    except (ValueError, RecursionError):
        raise ValueError(f'{label}: invalid benchmark output') from None

    for i, (name, row) in enumerate(cases.items(), 1):
        # Suite/case identifiers are public; don't echo filesystem paths in reports.
        path = PureWindowsPath(name)
        if path.anchor or '..' in path.parts or name.startswith('~') or not name.isprintable():
            raise ValueError(f'{label}: invalid case identifier at position {i}')
        # The SDK uses at most u128; reject oversized JSON integers before division.
        if max(row['elapsed_ns'], row['frames']) >= 2**128:
            raise ValueError(f'{label}: out-of-range timing or frame count for case {i}')
    return cases


def _stats(changes):
    change = median(changes)
    return change, median(abs(value - change) for value in changes)


def _credible(changes, base):
    change, mad = _stats(changes)
    return (change >= 3 and change > 2 * mad
            and 4 * sum(value >= 1 for value in changes) >= 3 * len(changes)
            and median(row['elapsed_ns'] for row in base) >= 10_000_000)


def _status(changes, base, pairs):
    initial, repeat = changes[:pairs], changes[pairs:]
    if repeat and _credible(initial, base[:pairs]) and _credible(repeat, base[pairs:]):
        return 'regression'
    if median(initial) >= 3 or (repeat and median(repeat) >= 3) or median(changes) >= 3:
        return 'noisy'
    return 'watch' if median(changes) >= 1 else 'pass'


def measure(binaries: tuple[Path, Path], pairs: int, timeout: int,
            workload: bytes | None = None) -> list[dict]:
    """Warm BA, then alternate AB/BA continuously across both measured batches."""
    if not isinstance(binaries, tuple) or len(binaries) != 2 or not all(
            isinstance(binary, Path) for binary in binaries):
        raise ValueError('Expected two benchmark paths')
    if any(type(n) is not int or n < 1 for n in (pairs, timeout)):
        raise ValueError('Expected positive integer pairs and timeout')
    if workload is not None and (not isinstance(workload, bytes) or not workload.strip()):
        raise ValueError('Expected nonempty workload bytes')

    expected = {}
    runs = [[], []]

    def run_pair(index):
        for side in (0, 1) if index % 2 == 0 else (1, 0):
            phase = 'warmup' if index < 0 else f'pair {index + 1}'
            label = ('base', 'worktree')[side] + ', ' + phase
            cases = _run(binaries[side], workload, timeout, label)
            if not expected:
                expected.update(cases)
            if list(cases) != list(expected):
                raise ValueError(f'{label}: benchmark case names or order changed')
            for i, (name, row) in enumerate(cases.items(), 1):
                for key in ('frames', 'digest'):
                    if row[key] != expected[name][key]:
                        raise ValueError(f'{label}: case {i} {key} changed')
            if index >= 0:
                runs[side].append(cases)

    def changes(name):
        return [100 * (b[name]['elapsed_ns'] - a[name]['elapsed_ns']) / a[name]['elapsed_ns']
                for a, b in zip(*runs, strict=True)]

    run_pair(-1)
    for index in range(pairs):
        run_pair(index)
    if any(median(changes(name)) >= 3 for name in expected):
        for index in range(pairs, pairs + max(4, 2 * pairs)):
            run_pair(index)

    reports = []
    for name, first in expected.items():
        before, after = ([run[name] for run in side] for side in runs)
        values = changes(name)
        change, mad = _stats(values)
        reports.append({'name': name, 'frames': first['frames'], 'digest': first['digest'],
                        'base': summarize(before), 'worktree': summarize(after),
                        'paired_change_percent': change, 'mad_percent': mad,
                        'pairs': len(values), 'status': _status(values, before, pairs)})
    return reports
