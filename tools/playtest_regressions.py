"""Promote reviewed cartridge inputs and restore Lab's disposable replay files."""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from playtest_campaign import checksum
from playtest_research import write_json


LAB = Path('target/release/retroflux-lab')


def read(path):
    return json.loads(path.read_text())


def portable(plan, gameplay):
    """Only the exact cartridge filename belongs in Git, never a library root."""
    cases = []
    for row in plan['cases']:
        name = row['id']
        filename = Path(row['content']).name
        if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]*', name) or filename in ('', '..'):
            raise ValueError('invalid case ID or cartridge filename')
        if gameplay:
            if row['recording'] != f'recordings/{name}.rfr' or not row['milestones']:
                raise ValueError(f'{name}: expected reviewed recordings/<id>.rfr and milestones')
        else:
            row = {'id': name}
        cases.append(dict(row, content=f'roms/{filename}'))
    return dict(plan, cases=cases)


def validate_split(gameplay, boot):
    rows = gameplay['cases'] + boot['cases']
    if not gameplay['cases'] or not boot['cases']:
        raise ValueError('expected gameplay and boot cases')
    for key in ('id', 'content'):
        if len({r[key].casefold() for r in rows}) != len(rows):
            raise ValueError(f'duplicate {key} in library split')
    if gameplay['reference_options'] != boot['reference_options']:
        raise ValueError('inconsistent reference options')


def promote(source, output):
    lock = read(source / 'lock.json')
    plan = read(source / 'plan.json')
    # Lab expands defaults when freezing. Require each supplied field to match.
    frozen = lock['plan']
    if (any(v != frozen[k] for k, v in plan.items() if k != 'cases')
            or any(v != approved[k] for row, approved in zip(plan['cases'], frozen['cases'], strict=True)
                   for k, v in row.items())):
        raise ValueError('working plan differs from frozen gameplay')
    gameplay = portable(plan, True)
    boot = portable(read(source / 'boot.json'), False)
    validate_split(gameplay, boot)
    report = read(source / 'inspect.json')
    ids = {r['id'] for r in gameplay['cases']}
    if (report['action'] != 'inspect' or report['version'] != 1
            or set(report['reviewed']) != ids or set(lock['expected']) != ids
            or lock['reference_blake3'] != report['reference_blake3']
            or read(source / 'freeze.json')['lock_checksum'] != lock['checksum']):
        raise ValueError('expected a matching inspection and frozen gameplay suite')
    # Lab accepts a trimmed inspection. Each review ID covers the recording,
    # content, effective options and the entire ordered reference output.
    baseline = {k: report[k] for k in ('version', 'action', 'reference_blake3', 'reviewed')}
    baseline['recordings_sha256'] = {}
    (output / 'recordings').mkdir()
    for row in gameplay['cases']:
        name = row['id']
        path = source / row['recording']
        dest = output / row['recording']
        shutil.copyfile(path, dest)
        info = json.loads(subprocess.check_output([LAB, 'recording', 'info', dest, '--json']))
        pin = lock['expected'][name]
        if (not info['verified'] or info['checksum'] != pin['recording_checksum']
                or info['content_id'] != pin['content'] or info['frames'] != pin['frames']):
            raise ValueError(f'{name}: recording differs from frozen gameplay')
        baseline['recordings_sha256'][name] = checksum(dest)

    record = read(source / 'record.json')
    pins = baseline['boot_checksums'] = {}
    for row in boot['cases']:
        name = row['id']
        status = record['cases'][name]['status']
        path = source / 'boots' / name / 'lock.json'
        if status == 'blocked' and not path.exists():
            pins[name] = None
            continue
        local = read(path)
        pin = local['baseline']
        if (status != 'pass' or pin['id'] != name or pin['expected']['frames'] != boot['frames']
                or pin['reference_blake3'] != baseline['reference_blake3']
                or pin['reference_options'] != boot['reference_options']):
            raise ValueError(f'{name}: boot lock differs from campaign')
        pins[name] = local['checksum']
    write_json(output / 'gameplay.json', gameplay)
    write_json(output / 'boot.json', boot)
    write_json(output / 'baseline.json', baseline)


def restore(source, output, library, reference, jobs):
    gameplay = read(source / 'gameplay.json')
    boot = read(source / 'boot.json')
    baseline = read(source / 'baseline.json')
    validate_split(gameplay, boot)
    ids = {r['id'] for r in gameplay['cases']}
    if (ids != set(baseline['reviewed']) or ids != set(baseline['recordings_sha256'])
            or {r['id'] for r in boot['cases']} != set(baseline['boot_checksums'])):
        raise ValueError('plans differ from approved case list')
    if gameplay != portable(gameplay, True) or boot != portable(boot, False):
        raise ValueError('expected portable cartridge paths')
    (output / 'roms').symlink_to(library.resolve(strict=True), target_is_directory=True)
    (output / 'recordings').mkdir()
    for row in gameplay['cases']:
        dest = output / row['recording']
        shutil.copyfile(source / row['recording'], dest)
        if checksum(dest) != baseline['recordings_sha256'][row['id']]:
            raise ValueError(f"{row['id']}: recording checksum mismatch")
    write_json(output / 'gameplay.json', gameplay)
    subprocess.run([LAB, 'suite', 'freeze', output / 'gameplay.json', '--reference', reference,
                    '--review', source / 'baseline.json', '--output', output / 'lock.json'], check=True)

    # Don't retry unsupported cartridges or silently turn them into new pins.
    pins = baseline['boot_checksums']
    supported = [r for r in boot['cases'] if pins[r['id']] is not None]
    plan = output / 'boot.json'
    if supported:
        write_json(plan, dict(boot, cases=supported))
        subprocess.run([LAB, 'boot', 'record', plan, '--reference', reference, '-j', str(jobs)], check=True)
        for row in supported:
            name = row['id']
            if read(output / 'boots' / name / 'lock.json')['checksum'] != pins[name]:
                raise ValueError(f'{name}: boot checksum differs from approved baseline')
    write_json(plan, boot)
    print(f"Restored {len(gameplay['cases'])} routes and {len(supported)} boots; "
          f"{len(boot['cases']) - len(supported)} reference boots remain blocked.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest='action', required=True)
    restore_cmd = actions.add_parser('restore')
    for sub in (actions.add_parser('promote'), restore_cmd):
        sub.add_argument('source', type=Path)
        sub.add_argument('--output', type=Path, required=True, help='new directory')
    restore_cmd.add_argument('--library', type=Path, required=True)
    restore_cmd.add_argument('--reference', type=Path, required=True, help='trusted pinned libretro core')
    restore_cmd.add_argument('-j', '--jobs', type=int, default=6, help='parallel boot workers (1–32)')
    args = parser.parse_args()
    os.umask(0o077)
    try:
        if os.path.lexists(args.output):
            raise ValueError('expected a new output directory')
        args.output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=args.output.parent) as temp:
            out = Path(temp) / 'corpus'
            out.mkdir()
            if args.action == 'promote':
                promote(args.source, out)
            else:
                restore(args.source, out, args.library, args.reference, args.jobs)
            out.rename(args.output)
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
