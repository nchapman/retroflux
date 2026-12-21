# SPDX-License-Identifier: MIT
"""Public CI: no guests, private inputs, Git baseline or timing threshold."""

import json
from pathlib import Path
import sys

from templates.emulator.tools.bench_compare import trial
from .codegen import inspect_pair


def smoke(binary):
    def fingerprints():
        cases = trial(binary, None, 120)
        return [(name, row['frames'], row['digest']) for name, row in cases.items()]

    first = fingerprints()
    if first != fingerprints():
        raise ValueError('non-repeatable decoder probes')
    metrics = inspect_pair((binary, binary))
    if 'unavailable' in metrics:
        raise ValueError(metrics['unavailable'])
    print(json.dumps({'probes': first, 'text_bytes': metrics['worktree_bytes'],
                      'static': metrics.get('static', {}).get('worktree')}))


if __name__ == '__main__':
    smoke(Path(sys.argv[1]).resolve())
