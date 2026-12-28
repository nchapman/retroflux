# SPDX-License-Identifier: MIT
"""Compare the recompiler with an earlier commit. See docs/recompiler.md."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from tools.cpu_gate.build import extract_revision
from .count import counter
from .measure import compare, markdown, problems, slower

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = 'retroflux-recompiler'
BENCH = Path('crates') / PACKAGE / 'examples/recompiler_bench.rs'


def build(tree, output, target=None):
    command = ['cargo', 'build', '--locked', '--release', '--quiet', '-p', PACKAGE,
               '--example', BENCH.stem]
    if target:
        command += ['--target', target]
    env = dict(os.environ, CARGO_TARGET_DIR=str(output), CARGO_INCREMENTAL='0')
    done = subprocess.run(command, cwd=tree, env=env, capture_output=True, text=True)
    if done.returncode:
        raise ValueError(f'cannot build the benchmark:\n{done.stderr[-3000:]}')
    return output.joinpath(*filter(None, [target]), 'release/examples', BENCH.stem)


def build_base(revision, scratch, target=None):
    """With today's cases, or its own if it cannot build them."""
    tree = scratch / 'base'
    extract_revision(ROOT, revision, tree)
    # The host's own choice of tools has to hold for both.
    (tree / 'mise.toml').unlink(missing_ok=True)
    own = tree / BENCH
    old = own.read_bytes() if own.exists() else None
    own.parent.mkdir(exist_ok=True)
    shutil.copyfile(ROOT / BENCH, own)
    try:
        return build(tree, scratch / 'base-target', target)
    except ValueError as error:
        # The interface may have changed. Its own copy can still tell something.
        if old is None or old == (ROOT / BENCH).read_bytes():
            raise
        print(f'{error}\n{revision} runs its own benchmark instead', file=sys.stderr)
        own.write_bytes(old)
        return build(tree, scratch / 'base-target', target)


def main(argv=None):
    parser = argparse.ArgumentParser(prog='recompiler:bench', description=__doc__)
    parser.add_argument('--base', default='HEAD', help='commit to compare with (default: HEAD)')
    parser.add_argument('--limit', type=float, default=10,
                        help='fail if a case takes so many percent more (default: 10)')
    parser.add_argument('--mean-limit', type=float, default=2,
                        help='fail if all of them together do (default: 2)')
    parser.add_argument('--case', action='append', help='only this one; can be repeated')
    parser.add_argument('--target', help='build for this one and emulate it')
    parser.add_argument('--jobs', type=int, help='cases at once (default: as many as do not disturb the count)')
    parser.add_argument('--json', action='store_true')
    args = parser.parse_args(argv)
    try:
        count = counter(args.target)
        revision = subprocess.run(
            ['git', 'rev-parse', '--verify', '--end-of-options', f'{args.base}^{{commit}}'],
            cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()
        same = subprocess.run(['git', 'diff', '--quiet', revision], cwd=ROOT, check=False)
        if args.base == 'HEAD' and not same.returncode:
            raise ValueError('nothing differs from HEAD; choose another --base')
        with tempfile.TemporaryDirectory(prefix='recompiler-bench-') as scratch:
            scratch = Path(scratch)
            base = build_base(revision, scratch, args.target)
            new = build(ROOT, scratch / 'new-target', args.target)
            rows, others = compare(count, base, new, args.case, args.jobs)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f'recompiler:bench: {error}', file=sys.stderr)
        return 1
    if others:
        print(f'not compared, for only one version has them: {", ".join(others)}',
              file=sys.stderr)
    found = list(problems(rows, args.limit, args.mean_limit))
    if args.json:
        print(json.dumps({'base': revision, 'cases': rows, 'others': others,
                          'problems': found}))
    else:
        print(markdown(rows))
        for problem in found:
            print(f'\n**{problem}**')
        if some := slower(rows, args.limit):
            print(f'\nExplain what got slower: {", ".join(some)}')
    for problem in found:
        print(problem, file=sys.stderr)
    return 2 if found else 0


if __name__ == '__main__':
    sys.exit(main())
