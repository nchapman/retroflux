# SPDX-License-Identifier: MIT
"""Replay trusted, SHA-256-pinned frozen projects. See docs/native-parity.md."""
import argparse
import concurrent.futures
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tomllib


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def relative(name):
    path = Path(name)
    if path.is_absolute() or '..' in path.parts or not path.name:
        raise ValueError('expected relative project path')
    return path


def inputs(case):
    return (case['id'], relative(case['content']),
            relative(case.get('recording', case.get('movie'))), case.get('single_pad', False))


def routes(root, config, suite, local):
    # Lab workload v1 cannot carry firmware or single-pad recordings. Read only
    # the replay fields of independently SHA-256-pinned plans and locks.
    workspace = relative(config['project'].get('workspace', '.retroflux')) / relative(suite['workspace'])
    plan_path = relative(suite['plan'])
    lock_path = workspace / 'lock.json'
    pins = set()
    for line in (root / relative(suite['pins'])).read_text().splitlines():
        if not line.strip() or line.startswith('#'):
            continue
        match = re.fullmatch(r'([0-9a-fA-F]{64}) [ *](.+)', line)
        if not match:
            raise ValueError('invalid pin')
        path = relative(match[2])
        if path in pins or digest(root / path) != match[1].lower():
            raise ValueError('duplicate or stale pin')
        pins.add(path)
    if not {plan_path, lock_path} <= pins:
        raise ValueError('missing plan or lock pin')
    plan = json.loads((root / plan_path).read_bytes())
    lock = json.loads((root / lock_path).read_bytes())
    cases = [inputs(case) for case in plan['cases']]
    expected = lock['expected']
    if (not cases or cases != [inputs(case) for case in lock['plan']['cases']]
            or len(cases) != len(expected) or {c[0] for c in cases} != set(expected)):
        raise ValueError('unexpected route roster')
    options = {}
    for option in config['modes'][suite['mode']].get('candidate_options', []):
        key, value = option.split('=', 1)
        if not key or not value or key in options:
            raise ValueError('invalid candidate options')
        options[key] = value
    firmware = {}
    if plan.get('firmware', {}) != lock['plan'].get('firmware', {}):
        raise ValueError('firmware pin mismatch')
    if plan.get('firmware'):
        sources = tomllib.loads(local.read_text())['paths']['firmware']
        for name, pin in plan['firmware'].items():
            firmware[name] = {**pin, 'path': str(root / sources[name])}
    for case, content, recording, single_pad in cases:
        pin = expected[case]
        if pin['shutdown'] or type(pin['frames']) is not int or pin['frames'] <= 0:
            raise ValueError('expected a full recording')
        yield dict(project=config['project']['name'], id=case, options=options, firmware=firmware,
                   content=str(root / workspace / content), recording=str(root / workspace / recording),
                   single_pad=single_pad, frames=pin['frames'], content_id=pin['content'],
                   recording_checksum=pin['recording_checksum'])


def replay(args, request):
    try:
        proc = subprocess.run([args.worker, args.export], input=json.dumps(request), text=True,
                              capture_output=True, timeout=3600)
        if proc.returncode:
            if args.private_errors:
                print(proc.stderr, file=sys.stderr)
            # Never forward arbitrary plugin diagnostics to the public report.
            mismatch = re.search(r'frame (\d+) (Video|Audio|Av) \(native vs export\)', proc.stderr)
            reason = f'{mismatch[2]} at frame {mismatch[1]}' if mismatch else f'worker exit {proc.returncode}'
            return {'error': reason}
        result = json.loads(proc.stdout)
        fields = ('frames', 'native_ns', 'export_ns', 'video_steps', 'stereo_samples')
        if (not isinstance(result, dict) or set(result) != set(fields)
                or any(type(v) is not int or v < 0 for v in result.values())
                or result['frames'] != request['frames'] or result['video_steps'] > result['frames']):
            raise ValueError('bad report')
        return result
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        return {'error': type(error).__name__}


def emit(**fields):
    print(json.dumps(fields, separators=(',', ':')), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('project', type=Path, help='trusted guest checkout')
    parser.add_argument('export', type=Path, help='trusted packaged libretro library')
    parser.add_argument('--worker', type=Path, default=Path('target/release/examples/native_parity'))
    parser.add_argument('--local', type=Path, help='explicit project-local firmware mappings')
    parser.add_argument('--jobs', type=int, default=1)
    parser.add_argument('--suite')
    parser.add_argument('--case')
    parser.add_argument('--private-errors', action='store_true', help='show possibly sensitive stderr')
    args = parser.parse_args()
    if args.jobs < 1 or (args.case and not args.suite):
        parser.error('use positive --jobs and supply --suite with --case')
    args.worker = args.worker.resolve()
    args.export = args.export.resolve()
    root = args.project.resolve()
    config = tomllib.loads((root / 'retroflux.toml').read_text())
    if config['version'] != 1:
        parser.error('unsupported project version')
    project = config['project']['name']
    emit(project=project, export_sha256=digest(args.export), worker_sha256=digest(args.worker),
         suite=args.suite, case=args.case, jobs=args.jobs)
    gaps = []
    matched = selected = expected_frames = 0
    totals = dict(frames=0, native_ns=0, export_ns=0, video_steps=0, stereo_samples=0)
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for name, suite in config['suites'].items():
            if args.suite and name != args.suite:
                continue
            if suite.get('kind') == 'live':
                emit(suite=name, excluded='not frozen')
                continue
            try:
                if suite.get('kind', 'frozen') != 'frozen':
                    raise ValueError('unsupported suite kind')
                work = list(routes(root, config, suite, args.local or root / 'retroflux.local.toml'))
            except (OSError, ValueError, KeyError, TypeError) as error:
                if args.private_errors:
                    print(error, file=sys.stderr)
                gaps.append(name)
                emit(suite=name, error='unverified suite: ' + type(error).__name__)
                continue
            if args.case:
                work = [r for r in work if r['id'] == args.case]
            selected += len(work)
            expected_frames += sum(r['frames'] for r in work)
            for row, result in zip(work, pool.map(lambda r: replay(args, r), work), strict=True):
                emit(suite=name, group=suite['group'], id=row['id'], expected_frames=row['frames'], **result)
                if 'error' in result:
                    gaps.append(f"{name}/{row['id']}")
                else:
                    matched += 1
                    for key in totals:
                        totals[key] += result[key]
    ok = bool(selected) and not gaps
    emit(project=project, selected=selected, expected_frames=expected_frames, matched=matched,
         gaps=gaps, ok=ok, **totals)
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())
