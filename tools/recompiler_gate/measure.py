# SPDX-License-Identifier: MIT
"""Compare what each case costs in two builds."""

from concurrent.futures import ThreadPoolExecutor
import os
from statistics import geometric_mean, median


def _cost(counter, binary, name, rounds):
    def once():
        return (counter.count(binary, [name, str(counter.first + rounds)])
                - counter.count(binary, [name, str(counter.first)]))
    return median(once() for _ in range(counter.trials)) / rounds


def _rounds(counter, binary, name):
    """How many it takes to count enough, and what one costs then."""
    rounds = counter.first
    while rounds < counter.enough:
        cost = _cost(counter, binary, name, rounds)
        if cost * rounds >= counter.enough / 20:
            # A few that stand out already tell how many.
            enough = max(rounds, round(counter.enough / cost))
            return enough, cost if enough == rounds else _cost(counter, binary, name, enough)
        rounds *= 4
    raise ValueError(f'{name} costs nothing')


def compare_case(counter, base, new, name):
    """Instructions per round, before and after."""
    rounds, before = _rounds(counter, base, name)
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
    with ThreadPoolExecutor(jobs or max(1, (os.cpu_count() or 2) // counter.share)) as pool:
        rows = list(pool.map(lambda name: compare_case(counter, base, new, name), names))
    return rows, others


def mean(rows):
    """By how many percent they all changed, each with the same weight."""
    return 100 * (geometric_mean(row['new'] / row['base'] for row in rows) - 1)


def problems(rows, limit, mean_limit):
    """What should stop a change."""
    for row in rows:
        if not row['same']:
            yield f"{row['name']}: the guest ends in another state"
        if row['change'] > limit:
            yield f"{row['name']}: {row['change']:+.1f}% instructions"
    # Little by little adds up, and so does a little everywhere.
    if mean(rows) > mean_limit:
        yield f'all cases: {mean(rows):+.1f}% instructions'


def slower(rows, limit, least=2):
    """What a change should explain."""
    return [f"{row['name']} {row['change']:+.1f}%" for row in rows
            if least < row['change'] <= limit]


def markdown(rows):
    lines = ['| Case | Before | After | Change |', '|---|---:|---:|---:|']
    for row in rows:
        state = '' if row['same'] else ' **another state**'
        lines.append(f"| {row['name']} | {row['base']:,.0f} | {row['new']:,.0f} "
                     f"| {row['change']:+.1f}%{state} |")
    lines.append(f'| **All** | | | {mean(rows):+.1f}% |')
    return '\n'.join(lines)
