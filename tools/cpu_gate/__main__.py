# SPDX-License-Identifier: MIT
"""Compare the current CPU toolkit with a trusted local Git commit."""

import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

from . import counters
from .build import BUILD_TIMEOUT, build_pair, extract_revision
from .codegen import inspect_pair
from .measure import measure
from .replay import check_pin, git, parse_workload, replay, sample

ROOT = Path(__file__).resolve().parents[2]
MATRIX = tomllib.loads(Path(__file__).with_name('matrix.toml').read_text())
MICRO = Path('crates/retroflux-cpu/examples/cpu_bench.rs')


def archive(revision, directory):
    extract_revision(ROOT, revision, directory)


def micro_pair(base, scratch):
    # The baseline may predate the harness. Always compile identical benchmark code.
    (base / MICRO).parent.mkdir(exist_ok=True)
    shutil.copyfile(ROOT / MICRO, base / MICRO)
    binaries = []
    for source, name in ((base, 'base'), (ROOT, 'candidate')):
        target = scratch / name
        subprocess.run(['cargo', 'build', '--quiet', '--offline', '--locked', '--release',
                        '--target-dir', target, '-p', 'retroflux-cpu', '--example', 'cpu_bench'],
                       cwd=source, check=True, timeout=BUILD_TIMEOUT)
        binaries.append(target / 'release/examples/cpu_bench')
    return tuple(binaries)


def workload_bytes(path):
    with path.open('rb') as stream:
        data = stream.read(4 * 1024 * 1024 + 1)
    if not data.strip() or len(data) > 4 * 1024 * 1024:
        raise ValueError('expected a nonempty Lab workload up to 4 MiB')
    parse_workload(data)
    return data


def gameplay(pair, args, data):
    cases = measure(pair, args.pairs, args.timeout, data)
    expected = [(f"{row['suite']}/{row['id']}", row['frames']) for row in parse_workload(data)['cases']]
    if [(case['name'], case['frames']) for case in cases] != expected:
        raise ValueError('benchmark did not run the requested workload in full')
    return cases


def compare(args, scratch):
    base = git(ROOT, 'rev-parse', '--verify', '--end-of-options', args.base + '^{commit}')
    names = [args.guest] if args.guest else ['toolkit', *MATRIX]
    guests = {name: ROOT.parent / f'retroflux-{name}' for name in names if name != 'toolkit'}
    for name, guest in guests.items():
        rev = MATRIX[name]['revision']
        if not re.fullmatch('[0-9a-f]{40}', rev) or not guest.is_dir():
            raise ValueError(f'{name}: need a trusted sibling checkout and a full matrix revision')
        if git(guest, 'rev-parse', '--verify', rev + '^{commit}') != rev:
            raise ValueError(f'{name}: matrix revision unavailable')

    if args.mode == 'verify':
        if sys.platform != 'darwin':
            raise ValueError('full verification requires the frozen macOS Dreamcast project')
        pins = {check_pin(ROOT, path, MATRIX[name]['revision']) for name, path in guests.items()}
        if len(pins) != 1:
            raise ValueError('all verified projects must use one SDK and Lab revision')

    data = workload_bytes(args.workload) if args.workload else None
    report = {'base': base, 'head': git(ROOT, 'rev-parse', 'HEAD'),
              'dirty': bool(git(ROOT, 'status', '--porcelain', '--', 'crates/retroflux-cpu*',
                                'Cargo.toml', 'Cargo.lock')),
              'rustc': subprocess.check_output(['rustc', '-vV'], text=True, timeout=120).strip(), 'results': {}}
    reference = scratch / 'reference'
    archive(base, reference)
    binaries = {}
    # Finish all compilation before timing any guest. These binaries run serially.
    for name in names:
        print(f'Building {name}...', file=sys.stderr)
        work = scratch / name
        work.mkdir()
        if name == 'toolkit':
            binaries[name] = micro_pair(reference, work)
        else:
            binaries[name] = build_pair(guests[name], MATRIX[name]['revision'], reference, ROOT, work)

    samples = {}
    if args.mode == 'verify':
        pin = pins.pop()
        lab_root = scratch / 'lab'
        archive(pin, lab_root)
        subprocess.run(['cargo', 'build', '--quiet', '--offline', '--locked', '--release',
                        '--target-dir', lab_root / 'target', '-p', 'retroflux-lab'],
                       check=True, cwd=lab_root, timeout=BUILD_TIMEOUT)
        lab = lab_root / 'target/release/retroflux-lab'
        samples = {name: sample(guest, MATRIX[name]['samples'], lab)
                   for name, guest in guests.items() if MATRIX[name].get('samples')}

    for name, pair in binaries.items():
        print(f'Measuring {name}...', file=sys.stderr)
        cases = gameplay(pair, args, data) if data else measure(pair, args.pairs, args.timeout)
        if name in MATRIX and data is None:
            required = set(MATRIX[name]['probes'])
            if not required.issubset(c['name'] for c in cases):
                raise ValueError(f'{name}: missing required CPU probe')
        row = {**MATRIX.get(name, {}), 'cases': cases, 'codegen': inspect_pair(pair)}
        if args.perf:
            row['perf'] = counters.collect(pair, cases, args.timeout)
        if name in samples:
            cases.extend(gameplay(pair, args, samples[name]))
        report['results'][name] = row

    if args.mode == 'verify':
        for name, guest in guests.items():
            print(f'Verifying {name}...', file=sys.stderr)
            replay(guest, name, lab, args.jobs)
        report['verified_pin'] = pin
    return report


def markdown(report):
    version = report['rustc'].splitlines()[0]
    candidate = report['head'] + (' (modified)' if report['dirty'] else '')
    yield f"CPU gate: `{report['base']}` → `{candidate}` · {version}\n"
    yield '| Guest | Probe | Pairs | Base µs/frame | New µs/frame | Change | MAD (pp) | Status |'
    yield '| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |'
    for guest, result in report['results'].items():
        for case in result['cases']:
            before = case['base']['ns_per_frame'] / 1000
            after = case['worktree']['ns_per_frame'] / 1000
            name = case['name'].replace('|', r'\|')
            yield (f"| {guest} | {name} | {case['pairs']} | {before:.2f} | {after:.2f} | "
                   f"{case['paired_change_percent']:+.2f}% | {case['mad_percent']:.2f} | {case['status']} |")
    yield ''
    for guest, result in report['results'].items():
        code = result['codegen']
        label = guest + (' ' + result['revision'][:12] if 'revision' in result else '')
        if 'unavailable' in code:
            yield f"- {label}: {code['unavailable']}"
        else:
            alert = ' **growth warning**' if code['warning'] else ''
            yield (f"- {label}: text {code['base_bytes']} → {code['worktree_bytes']} bytes "
                   f"({code['change_percent']:+.2f}%){alert}")
        if 'perf' in result:
            yield f"  - perf (whole process): `{json.dumps(result['perf'])}`"
    if 'verified_pin' in report:
        yield f"\nFrozen verification passed at `{report['verified_pin']}`."


def parse_args(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=['bench', 'verify'])
    parser.add_argument('--base', help='trusted toolkit commit (bench default HEAD; required for verify)')
    parser.add_argument('--guest', choices=['toolkit', *MATRIX], help='bench only: limit to one guest')
    parser.add_argument('--pairs', type=int, default=4, help='initial alternating pairs (default 4)')
    parser.add_argument('--timeout', type=int, default=120, help='seconds per benchmark process')
    parser.add_argument('--json', action='store_true', help='machine-readable report instead of Markdown')
    parser.add_argument('--perf', action='store_true', help='extra Linux perf stat pass (probes only)')
    parser.add_argument('--workload', type=Path, help='bench only: trusted Lab workload for one guest')
    parser.add_argument('--trusted-local', action='store_true', help='authorize configured local project replays')
    parser.add_argument('--jobs', type=int, default=4, help='parallel Lab replays, never parallel timings')
    args = parser.parse_args(argv)
    if not (2 <= args.pairs <= 200 and 1 <= args.timeout <= 3600 and 1 <= args.jobs <= 32):
        parser.error('need 2–200 pairs, a 1–3600 second timeout and 1–32 replay jobs')
    if args.mode == 'verify' and (not args.trusted_local or args.guest or not args.base):
        parser.error('verify runs the full matrix and requires --base and --trusted-local')
    args.base = args.base or 'HEAD'
    if args.workload and (not MATRIX.get(args.guest, {}).get('samples') or args.perf):
        parser.error('--workload requires one guest with native workload support and no --perf')
    return args


def main(argv=None):
    args = parse_args(argv)
    try:
        with tempfile.TemporaryDirectory(prefix='cpu-gate-') as tmp:
            report = compare(args, Path(tmp).resolve())
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        print(f'CPU gate incomplete: {error}', file=sys.stderr)
        return 1
    print(json.dumps(report) if args.json else '\n'.join(markdown(report)))
    return 2 if any(case['status'] == 'regression' for row in report['results'].values()
                    for case in row['cases']) else 0


if __name__ == '__main__':
    sys.exit(main())
