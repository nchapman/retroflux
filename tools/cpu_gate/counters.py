# SPDX-License-Identifier: MIT
"""Optional Linux perf pass, never mixed into elapsed-time samples."""

import os
import subprocess

from templates.emulator.tools.bench_compare import parse_results

EVENTS = ('cycles:u', 'instructions:u', 'branches:u', 'branch-misses:u')


def counts(stderr: str) -> dict:
    values = {}
    for line in stderr.splitlines():
        fields = line.split(';')
        if len(fields) >= 3 and fields[2] in EVENTS and fields[0].strip().isdigit():
            values[fields[2]] = int(fields[0])
    if set(values) != set(EVENTS):
        raise ValueError('perf counters unavailable; check PMU support and permissions')
    return values


def collect(binaries, cases, timeout):
    expected = [(c['name'], c['frames'], c['digest']) for c in cases]
    report = {}
    for label, binary in zip(('base', 'worktree'), binaries, strict=True):
        result = subprocess.run(
            ['perf', 'stat', '--no-big-num', '-x', ';', '-e', ','.join(EVENTS), '--', binary],
            check=True, timeout=timeout, capture_output=True, env={**os.environ, 'LC_ALL': 'C'},
        )
        rows = parse_results(result.stdout)
        if [(k, v['frames'], v['digest']) for k, v in rows.items()] != expected:
            raise ValueError(f'perf {label}: benchmark output changed')
        report[label] = counts(result.stderr.decode(errors='replace'))
    return report
