# SPDX-License-Identifier: MIT
"""Build the same native harness with each trusted revision's own lockfile."""

import os
from pathlib import Path
import subprocess
import sys


def revision(ref):
    return subprocess.check_output(['git', 'rev-parse', '--verify', '--end-of-options',
                                    ref + '^{commit}'], text=True, timeout=30).strip()


def workload_bytes(path):
    limit = 4 * 1024 * 1024
    if path == '-':
        data = sys.stdin.buffer.read(limit + 1)
    else:
        with Path(path).open('rb') as file:
            data = file.read(limit + 1)
    if len(data) > limit:
        raise ValueError('Workload exceeds 4 MiB')
    if not data.strip():
        raise ValueError('Empty workload')
    return data


def build(root, target, example, features=None, symbols=False):
    cmd = ['cargo', 'build', '--release', '--locked', '--example', example,
           '--target-dir', target, '--quiet']
    if features:
        cmd.extend(['--features', features])
    env = os.environ.copy()
    if symbols:
        env.update(CARGO_PROFILE_RELEASE_DEBUG='1', CARGO_PROFILE_RELEASE_STRIP='none')
    subprocess.run(cmd, cwd=root, env=env, timeout=1800, check=True)
    return target / 'release/examples' / example


def build_base(commit, tmp, example='bench', sources=()):
    base = tmp / 'base'
    base.mkdir()
    archive = tmp / 'base.tar'
    subprocess.run(['git', 'archive', '--format=tar', '--output', archive, commit],
                   check=True, timeout=120)
    subprocess.run(['tar', '-xf', archive, '-C', base], check=True, timeout=120)
    for source in [Path('examples') / (example + '.rs'), *map(Path, sources)]:
        if source.is_absolute() or '..' in source.parts or source.suffix != '.rs':
            raise ValueError(f'Expected a relative Rust source: {source}')
        # An archived directory or file can itself be a symlink. Never follow
        # one when overlaying the harness, even on a trusted revision.
        dest = base
        for part in source.parts:
            dest /= part
            if dest.is_symlink():
                raise ValueError(f'Archived source contains a symlink: {source}')
        if not source.resolve().is_relative_to(Path.cwd()):
            raise ValueError(f'Source outside project: {source}')
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(source.read_bytes())
    try:
        return build(base, tmp / 'a', example)
    except subprocess.CalledProcessError as error:
        raise ValueError(f'Cannot build {commit} with the current {example} harness. '
                         'Choose a base with a compatible SDK benchmark API and committed Cargo.lock.') from error
