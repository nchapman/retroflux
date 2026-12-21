# SPDX-License-Identifier: MIT
"""Compare release bench text sections without running either executable."""

from collections import Counter
import os
from pathlib import Path
import re
import subprocess


def _objdump(binary: Path, *options: str) -> str:
    # Never put diagnostics, filenames or symbol names in the report.
    try:
        return subprocess.run(
            ['objdump', *options, binary.absolute()], check=True, timeout=30,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
            errors='replace', env={**os.environ, 'LC_ALL': 'C'},
        ).stdout
    except (OSError, subprocess.SubprocessError):
        return ''


def _static_counts(binary: Path, section: str, format_name: str) -> dict | None:
    if format_name.endswith(('arm64', 'aarch64')):
        calls = {'bl', 'blr'}
        branches = {'b', 'br', 'cbz', 'cbnz', 'tbz', 'tbnz'}
        prefixes = ('b.',)
    elif format_name.endswith(('x86-64', 'x86_64')):
        calls = {'call', 'callq'}
        branches = set()
        prefixes = ('j', 'loop')
    else:
        return None

    text = _objdump(binary, '-d', '--no-show-raw-insn', '-j', section)
    counts = Counter(re.findall(r'(?m)^[ \t]*[0-9a-f]+:[ \t]+([a-z][a-z0-9.]*)\b', text))
    if not counts:
        return None
    return {
        'calls': sum(counts[name] for name in calls),
        'branches': sum(n for name, n in counts.items()
                        if name in branches or name.startswith(prefixes)),
    }


def inspect_pair(binaries: tuple[Path, Path]) -> dict:
    """Compare whole-section sizes; static mnemonic counts exclude returns."""
    sizes = []
    targets = []
    for label, binary in zip(('base', 'worktree'), binaries, strict=True):
        headers = _objdump(binary, '-h')
        if not headers:
            return {'unavailable': f'objdump could not read {label} section headers'}
        formats = re.findall(r'(?m):[ \t]+file format (.+)$', headers)
        sections = re.findall(r'(?m)^\s*\d+\s+(__text|\.text)\s+([0-9a-fA-F]+)\s', headers)
        if len(formats) != 1 or len(sections) != 1:
            return {'unavailable': f'expected one {label} format and text section'}
        section, size = sections[0]
        targets.append((formats[0], section))
        sizes.append(int(size, 16))
        if not sizes[-1]:
            return {'unavailable': f'empty {label} text section'}

    if targets[0] != targets[1]:
        return {'unavailable': 'bench binary formats differ'}
    base, worktree = sizes
    result = {
        'base_bytes': base,
        'worktree_bytes': worktree,
        'change_percent': 100 * (worktree - base) / base,
        'warning': 10 * worktree > 11 * base,
    }
    format_name, section = targets[0]
    before, after = (_static_counts(path, section, format_name) for path in binaries)
    if before and after:
        result['static'] = {
            'scope': f'whole bench {section}; branch mnemonics exclude calls and returns',
            'base': before,
            'worktree': after,
        }
    return result
