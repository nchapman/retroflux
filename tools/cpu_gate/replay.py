# SPDX-License-Identifier: MIT
"""Post-repin release gate. Only for explicitly authorized local projects."""

import json
from pathlib import Path
import re
import subprocess
import sys
import tomllib

from .build import BUILD_TIMEOUT

REPLAY_TIMEOUT = 3600


def git(root, *args):
    return subprocess.check_output(['git', *args], cwd=root, text=True, timeout=120).strip()


def check_pin(root: Path, guest: Path, revision: str) -> str:
    """Never claim parity for a different checkout, CPU implementation or Lab pin."""
    if git(guest, 'rev-parse', 'HEAD') != revision or git(guest, 'status', '--porcelain', '-uno'):
        raise ValueError(f'{guest.name}: need clean tracked files at matrix revision {revision}')
    packages = tomllib.loads((guest / 'Cargo.lock').read_text())['package']
    sources = {p.get('source') for p in packages if p['name'].startswith('retroflux-')
               and 'github.com/nchapman/retroflux.git' in p.get('source', '')}
    cpu = [p for p in packages if p['name'] in ('retroflux-cpu', 'retroflux-cpu-macros')]
    if len(sources) != 1 or len(cpu) != 2 or any(p.get('source') not in sources for p in cpu):
        raise ValueError(f'{guest.name}: expected one shared toolkit/SDK pin')
    match = re.fullmatch(r'git\+https://github\.com/nchapman/retroflux\.git\?rev=([0-9a-f]{40})#\1',
                         sources.pop())
    if not match or f'rev={match[1]}' not in (guest / 'tools/lab.sh').read_text().splitlines():
        raise ValueError(f'{guest.name}: SDK and Lab must have the same exact pin')
    paths = ['crates/retroflux-cpu/src', 'crates/retroflux-cpu/Cargo.toml',
             'crates/retroflux-cpu-macros/src', 'crates/retroflux-cpu-macros/Cargo.toml']
    if (git(root, 'diff', '--name-only', match[1], '--', *paths)
            or git(root, 'ls-files', '--others', '--exclude-standard', '--', *paths)):
        raise ValueError(f'{guest.name}: pinned CPU sources differ from the benchmark candidate')
    return match[1]


def parse_workload(data: bytes) -> dict:
    # Validate fields used by the runner; native hosts validate the rest of v1.
    try:
        workload = json.loads(data)
    except (ValueError, RecursionError):
        raise ValueError('invalid Lab workload JSON') from None
    cases = workload.get('cases') if isinstance(workload, dict) else None
    if not isinstance(cases, list) or not cases:
        raise ValueError('expected nonempty Lab workload cases')
    for row in cases:
        if (not isinstance(row, dict) or type(row.get('frames')) is not int or row['frames'] <= 0
                or not all(isinstance(row.get(k), str) and row[k] for k in ('suite', 'id'))):
            raise ValueError('invalid Lab workload case')
    return workload


def sample(guest: Path, suites: list[str], lab: Path) -> bytes:
    """Select before export: a single firmware suite prevents a v1 group export."""
    routes = []
    header = None
    for suite in suites:
        data = subprocess.check_output([lab, 'suite', 'workload', '--suite', suite, '--json'],
                                       cwd=guest, timeout=REPLAY_TIMEOUT)
        workload = parse_workload(data)
        first = workload.pop('cases')[0]
        if first['suite'] != suite or (header is not None and header != workload):
            raise ValueError('unexpected Lab sample suite or project')
        header = workload
        routes.append(first)
    if not routes:
        raise ValueError('expected at least one native sample suite')
    return json.dumps({**header, 'cases': routes}).encode()


def replay(guest: Path, name: str, lab: Path, jobs: int):
    """Use project policy for full-context/minimum counts. Do not accept a stale export."""
    local = 'suites/gameplay/macos-arm64.toml' if name == 'gb' else 'retroflux.local.toml'
    paths = tomllib.loads((guest / local).read_text())['paths']
    target = guest / 'target'
    triple = ['--target', 'aarch64-apple-darwin'] if name == 'gb' else []
    release = (target / triple[1] if triple else target) / 'release'
    suffix = 'dylib' if sys.platform == 'darwin' else 'so'
    expected = release / f'libretroflux_{name}_libretro.{suffix}'
    if (guest / paths['candidate']).resolve() != expected.resolve():
        raise ValueError(f'{name}: configured candidate must point to the release export')

    def run(*command, timeout=REPLAY_TIMEOUT):
        subprocess.run(command, cwd=guest, stdout=sys.stderr, check=True, timeout=timeout)

    run('cargo', 'build', '--offline', '--locked', '--release', '--target-dir', target,
        *triple, '-p', f'retroflux-{name}-libretro', timeout=BUILD_TIMEOUT)
    # Match the guest's Lab wrapper: only the Mac project has frozen DC suites.
    project = ['--project', 'retroflux.macos.toml'] if name == 'dc' else []
    prefix = [lab, *project, '--local', local]
    parallel = ['--jobs', str(jobs)]
    run(*prefix, 'doctor', '--group', 'acceptance')
    run(*prefix, 'verify', *parallel)
    if name == 'gb':
        run(*prefix, 'doctor', '--group', 'compatibility')
        run(*prefix, 'suite', 'run', '--group', 'compatibility', *parallel)
    run(*prefix, 'suite', 'transitions', '--group', 'acceptance', *parallel)
    if name not in ('nes', 'dc'):
        run(*prefix, 'suite', 'saves', *parallel)
