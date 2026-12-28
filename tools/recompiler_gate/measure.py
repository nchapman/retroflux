# SPDX-License-Identifier: MIT
"""Compare what each case costs in two builds."""

from concurrent.futures import ThreadPoolExecutor
import os
from statistics import median

def _cost(counter, binary, name, rounds):
    def once():
        return (counter.count(binary, [name, str(counter.first + rounds)])
                - counter.count(binary, [name, str(counter.first)]))
    return median(once() for _ in range(counter.trials)) / rounds


def _rounds(counter, binary, name):
    """How many it takes to count enough, from a few that already stand out."""
    rounds = counter.first
    while rounds < counter.enough:
        cost = _cost(counter, binary, name, rounds)
        if cost * rounds >= counter.enough / 20:
            return max(rounds, round(counter.enough / cost))
        rounds *= 4
    raise ValueError(f'{name} costs nothing')


def compare_case(counter, base, new, name):
    """Instructions per round, before and after."""
    rounds = _rounds(counter, base, name)
    before = _cost(counter, base, name, rounds)
    after = _cost(counter, new, name, rounds)
    args = [name, str(counter.first + rounds)]
    results = {binary: counter.run(binary, args) for binary in (base, new)}
    if min(before, after) <= 0:
        raise ValueError(f'{name} costs nothing')
    return {'name': name, 'base': before, 'new': after,
            'change': 100 * (after / before - 1), 'same': results[base] == results[new]}


def compare(counter, base, new, only=None, jobs=None):
    """Compare the cases that both have. Also returns the names of the others."""
    lists = [counter.run(binary, []).split() for binary in (base, new)]
    names = [name for name in lists[1] if name in lists[0]]
    others = [name for name in dict.fromkeys(lists[0] + lists[1]) if name not in names]
    if only:
        unknown = set(only) - set(names)
        if unknown:
            raise ValueError(f'not in both versions: {", ".join(sorted(unknown))}')
        names, others = [name for name in names if name in only], []
    if not names:
        raise ValueError('no case to compare')
    with ThreadPoolExecutor(jobs or max(1, (os.cpu_count() or 2) // 2)) as pool:
        rows = list(pool.map(lambda name: compare_case(counter, base, new, name), names))
    return rows, others


def problems(rows, limit):
    """What should stop a change."""
    for row in rows:
        if not row['same']:
            yield f"{row['name']}: the guest ends in another state"
        if row['change'] > limit:
            yield f"{row['name']}: {row['change']:+.1f}% instructions"


def markdown(rows):
    lines = ['| Case | Before | After | Change |', '|---|---:|---:|---:|']
    for row in rows:
        state = '' if row['same'] else ' **another state**'
        lines.append(f"| {row['name']} | {row['base']:,.0f} | {row['new']:,.0f} "
                     f"| {row['change']:+.1f}%{state} |")
    return '\n'.join(lines)
