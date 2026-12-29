# SPDX-License-Identifier: MIT
"""Run trusted native examples from a port root. Analyze the verified passes with this Lab."""

import argparse
from itertools import groupby
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile

from .build_native import build, build_base, revision, workload_bytes
from .profile_sample import sample, sampler_tool

LIMIT = 32 << 20


def arguments():
    parser = argparse.ArgumentParser(
        prog='retroflux-lab profile capture', description=__doc__, allow_abbrev=False,
        epilog='Prefer the port task (mise run profile) to include its harness settings. '
               'In a fresh scaffold, try: retroflux-lab profile capture '
               '--workload examples/profile.json --case bar --frames 60')
    parser.add_argument('--suite', help='frozen Lab suite (default: acceptance group)')
    parser.add_argument('--case', help='one case ID')
    parser.add_argument('--fast', action='store_true', help='only cases marked fast')
    parser.add_argument('--project', help='project TOML for suite workload')
    parser.add_argument('--local', help='explicit trusted local TOML for suite workload')
    parser.add_argument('--workload', metavar='FILE', help='instead use a trusted preselected export (- for stdin)')
    parser.add_argument('--first', type=int, default=1, help='first measured frame (one-based)')
    parser.add_argument('--frames', type=int, help='measured steps (default: through end)')
    parser.add_argument('--base', help='also execute this trusted Git revision in alternating order')
    parser.add_argument('--compare', action='store_true', help='require --base; default to 8 pairs')
    parser.add_argument('--trials', type=int, help='timing trials per build (default: 3)')
    parser.add_argument('--timeout', type=int, default=600, help='seconds per timing/counter pass')
    parser.add_argument('--timing-only', action='store_true', help='skip work counters')
    parser.add_argument('--sample', action='store_true', help='sample one --case using macOS sample or Linux perf')
    parser.add_argument('--repeat', type=int, default=12, help='replays within the sample pass')
    parser.add_argument('--output', type=Path, help='new private directory (default: target/profiles/<id>)')
    port = parser.add_argument_group('port settings')
    port.add_argument('--example', default='profile', help='native Cargo example (default: profile)')
    port.add_argument('--source', action='append', default=[], help='additional .rs file for base (repeatable)')
    port.add_argument('--protocol', choices=['mode', 'positional', 'positional-zero'], default='mode',
                      help='timing/counter argument convention (default: mode)')
    port.add_argument('--drilldowns', type=Path, help='JSON array of related counter groups and recipe names')
    port.add_argument('--counter-feature', default='profile', help='counter build features (default: profile)')
    port.add_argument('--sample-feature', help='optional feature for the symbol build only')
    port.add_argument('--features', help='additional timing/counter features (unpaired, unsampled only)')
    port.add_argument('--options', help='core options for mode protocol (unpaired, unsampled only)')
    args = parser.parse_args()
    if args.trials is None:
        args.trials = 8 if args.compare else 3
    if (args.compare and not args.base) or args.base == '':
        parser.error('comparison requires --base REV')
    if not (2 if args.base else 1) <= args.trials <= 64:
        parser.error('expected 1–64 trials, at least two per paired capture')
    if min(args.first, args.frames if args.frames is not None else 1, args.timeout) < 1:
        parser.error('first, frames and timeout must be positive')
    if not 1 <= args.repeat <= 1000 or (args.sample and (not args.case or args.timing_only)):
        parser.error('use 1–1000 repeats; --sample requires --case and conflicts with --timing-only')
    if (args.features or args.options) and (args.base or args.sample):
        parser.error('--features and --options require unpaired, unsampled capture')
    if args.fast and args.case is not None:
        parser.error('--case conflicts with --fast')
    if args.protocol != 'mode' and args.options:
        parser.error('--options requires the mode protocol')
    if not re.fullmatch('[a-zA-Z0-9_-]+', args.example) or not args.counter_feature.strip():
        parser.error('invalid example or counter feature')
    if args.workload is not None and (args.fast or args.local or args.project or args.suite):
        parser.error('--workload replaces suite selection; only --case may assert the selected ID')
    if args.output is None:
        args.output = Path('target/profiles') / secrets.token_hex(8)
    if os.path.lexists(args.output):
        parser.error('output exists; choose a new directory')
    return args


def encode(data):
    return json.dumps(data, separators=(',', ':'), allow_nan=False).encode()


def selection(lab, args):
    if args.workload is not None:
        raw = workload_bytes(args.workload)
    else:
        cmd = [lab, 'suite', 'workload', '--json']
        for key in ('project', 'local', 'suite', 'case'):
            value = getattr(args, key)
            if value is not None:
                cmd.extend(['--' + key, value])
        if args.fast:
            cmd.append('--fast')
        raw = subprocess.check_output(cmd, timeout=600)
    data = json.loads(raw)
    routes = data['cases']
    if not isinstance(routes, list) or not 1 <= len(routes) <= 256:
        raise ValueError('expected 1–256 workload routes')
    if args.case is not None and (len(routes) != 1 or routes[0]['id'] != args.case):
        raise ValueError('expected just the requested case')
    # Bind every row to the selection, not merely to the previous process.
    windows = {}
    for route in routes:
        for key in ('suite', 'id'):
            if not isinstance(route[key], str) or not re.fullmatch('[a-zA-Z0-9_.-]{1,128}', route[key]):
                raise ValueError('expected a public suite and case ID')
        for key in ('content_id', 'recording_checksum'):
            if not isinstance(route[key], str) or not re.fullmatch('[0-9a-f]{64}', route[key]):
                raise ValueError(f'invalid workload {key}')
        name = route['suite'] + '/' + route['id']
        if name in windows or type(route['frames']) is not int:
            raise ValueError('duplicate route or invalid recording length')
        available = route['frames'] - args.first + 1
        count = args.frames if args.frames is not None else available
        if not 1 <= count <= min(available, 1_000_000):
            raise ValueError(f'{name}: window outside recording or too long')
        identity = dict(name=name, first=args.first, content_id=route['content_id'],
                        recording_checksum=route['recording_checksum'])
        windows[name] = (identity, count)
    if sum(count for _, count in windows.values()) * args.trials > LIMIT // 2:
        raise ValueError('timings alone exceed capture budget')
    return data['project'], encode(data) + b'\n', windows


def command(binary, args, timing):
    if args.protocol != 'mode':
        cmd = [binary, str(args.first)]
        if args.frames or args.protocol == 'positional-zero':
            cmd.append(str(args.frames or 0))
        return cmd
    mode = 'time' if timing else ('instrument' if args.case else 'summary')
    cmd = [binary, '--mode', mode, '--first', str(args.first)]
    if args.frames:
        cmd.extend(['--frames', str(args.frames)])
    if args.options:
        cmd.extend(['--options', args.options])
    return cmd


def collect(cmd, payload, timeout, windows, digests, cases, *, timing):
    # Bound dense counter output before JSON expansion. Never log private input.
    with tempfile.TemporaryFile() as rows:
        subprocess.run(cmd, input=payload, stdout=rows, timeout=timeout, check=True)
        if rows.tell() > 2 * LIMIT:
            raise ValueError('native output too large; select fewer cases or frames')
        rows.seek(0)
        cells = 0
        for name, (identity, count) in windows.items():
            line = rows.readline()
            if not line:
                raise ValueError(f'{name}: missing native row')
            row = json.loads(line)
            if (not isinstance(row, dict) or type(row.get('first')) is not int
                    or any(row.get(k) != v for k, v in identity.items())):
                raise ValueError(f'{name}: route identity, order or window changed')
            digest = row.get('digest')
            if (not isinstance(digest, str) or not re.fullmatch('[a-f0-9]{64}', digest)
                    or digests.setdefault(name, digest) != digest):
                raise ValueError(f'{name}: invalid or changed full replay digest')
            series = {'ns': row.get('ns')} if timing else row.get('counters')
            if not isinstance(series, dict) or not 1 <= len(series) <= 768:
                raise ValueError(f'{name}: expected 1–768 series')
            cells += count * len(series)
            if cells > LIMIT // 2:
                raise ValueError('too many counter cells; shorten the interval')
            minimum = 1 if timing else 0
            for values in series.values():
                if (not isinstance(values, list) or len(values) != count
                        or any(type(n) is not int or not minimum <= n < 2**53 for n in values)):
                    raise ValueError(f'{name}: invalid or incomplete frame series')
            case = cases.setdefault(name, dict(identity, digest=digest, trials=[]))
            if timing:
                case['trials'].append(series['ns'])
            else:
                case['counters'] = series
        if rows.read(1):
            raise ValueError('extra native row')


def serialize(metadata, commit, cases):
    report = dict(metadata, revision=commit, cases=list(cases.values()), schema='retroflux.profile.v1')
    dense = encode(report)
    if len(dense) <= LIMIT:
        return dense
    # Keep zero buckets, even on full suites. RLE only where smaller.
    report['schema'] = 'retroflux.profile.v2'
    for case in report['cases']:
        for key, values in case.get('counters', {}).items():
            runs = []
            for value, group in groupby(values):
                runs.extend([sum(1 for _ in group), value])
            packed = {'runs': runs}
            if len(encode(packed)) < len(encode(values)):
                case['counters'][key] = packed
    data = encode(report)
    if len(data) > LIMIT:
        raise ValueError('capture exceeds 32 MiB; select fewer routes, trials or frames')
    return data


def capture(lab, args, tmp):
    sampler = sampler_tool() if args.sample else None
    project, payload, windows = selection(lab, args)
    head = revision('HEAD')
    if subprocess.check_output(['git', 'status', '--porcelain'], timeout=30):
        head += '-dirty'
    metadata = dict(project=project)
    if args.drilldowns:
        metadata['drilldowns'] = json.loads(workload_bytes(args.drilldowns))
    candidate, previous, digests = {}, {}, {}
    builds = []
    expected = None
    if args.base:
        commit = revision(args.base)
        metadata.update(pairing='ab-ba', pair_id=secrets.token_hex(32))
        base, expected = build_base(commit, tmp, args.example, args.source)
        builds.append((base, previous))
    targets = Path('target/profile-build').resolve()
    timing, compiler = build('.', targets / 'time', args.example, args.features, expected=expected)
    metadata['toolchain'] = compiler[0]
    builds.append((timing, candidate))
    if not args.timing_only:
        features = ','.join(filter(None, [args.counter_feature, args.features]))
        counter, _ = build('.', targets / 'instrument', args.example, features, expected=compiler)
    if args.sample:
        symbols, _ = build('.', targets / 'sample', args.example, args.sample_feature,
                           symbols=True, expected=compiler)
    for i in range(args.trials):
        print(f'Timing {i + 1}/{args.trials}', file=sys.stderr)
        for binary, cases in builds:
            collect(command(binary, args, True), payload, args.timeout, windows, digests, cases, timing=True)
        builds.reverse()
    if not args.timing_only:
        collect(command(counter, args, False), payload, args.timeout, windows, digests, candidate, timing=False)
    if args.sample:
        (case,) = candidate.values()
        case['stacks'] = sample(symbols, payload, args.first, args.frames, args.repeat, sampler=sampler)
    files = {'capture.json': serialize(metadata, head, candidate)}
    if args.base:
        files['base.json'] = serialize(metadata, commit, previous)
    return files


def main():
    args = arguments()
    os.umask(0o077)
    lab = os.environ['RETROFLUX_CAPTURE_LAB']
    with tempfile.TemporaryDirectory() as tmp:
        files = capture(lab, args, Path(tmp).resolve())
    # Ask this exact Lab to validate and analyze before publishing anything.
    dest = args.output.absolute()
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        stage = Path(tmp)
        for name, data in files.items():
            (stage / name).write_bytes(data)
        cmd = [lab, 'profile', 'compare' if args.base else 'report', '--input', stage / 'capture.json',
               '--output', stage / 'report.json', '--html', stage / 'index.html']
        if args.base:
            cmd.extend(['--base', stage / 'base.json'])
        subprocess.run(cmd, check=True, timeout=600)
        dest.mkdir(mode=0o700)
        for path in stage.iterdir():
            os.link(path, dest / path.name)
    print(dest / 'index.html')


if __name__ == '__main__':
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f'capture: {error}')
