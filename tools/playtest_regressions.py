"""Promote reviewed gameplay inputs, restore Lab replay files and compare a port."""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from playtest_campaign import checksum
from playtest_library import bundle_cartridge
from playtest_research import write_json


LAB = Path('target/release/retroflux-lab')


def read(path):
    return json.loads(path.read_text())


def portable(plan, gameplay, bundles=False):
    """Keep only the filename and, for bundles, its exact title directory."""
    cases = []
    for row in plan['cases']:
        name = row['id']
        path = Path(row['content'])
        filename = path.name
        if (not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]*', name) or filename in ('', '..')
                or '\\' in filename or ':' in filename or '\0' in filename):
            raise ValueError('invalid case ID or cartridge filename')
        # Derive the only permitted subdirectory from the public filename, not the private root.
        title, _, extension = filename.removesuffix('.zst').rpartition('.')
        if ((bundles or path.parent.parent == Path('roms')) and title == path.parent.name
                and title not in ('', '.', '..') and re.fullmatch('[A-Za-z0-9]+', extension)):
            filename = f'{title}/{filename}'
        if gameplay:
            if row['recording'] != f'recordings/{name}.rfr' or not row['milestones']:
                raise ValueError(f'{name}: expected reviewed recordings/<id>.rfr and milestones')
        else:
            row = {'id': name}
        cases.append(dict(row, content=f'roms/{filename}'))
    return dict(plan, cases=cases)


def validate_split(gameplay, boot):
    rows = ([] if gameplay is None else gameplay['cases']) + boot['cases']
    if (gameplay is not None and not gameplay['cases']) or not boot['cases']:
        raise ValueError('expected nonempty plans')
    if len({r['id'].casefold() for r in rows}) != len(rows):
        raise ValueError('duplicate id in library split')
    if len({Path(r['content']).name.casefold() for r in rows}) != len(rows):
        raise ValueError('duplicate content in library split')
    if gameplay is not None:
        if gameplay['reference_options'] != boot['reference_options']:
            raise ValueError('inconsistent reference options')
        if gameplay.get('firmware', {}) != boot.get('firmware', {}):
            raise ValueError('inconsistent firmware pins')


def promote_gameplay(source, output, boot, bundles):
    lock = read(source / 'lock.json')
    plan = read(source / 'plan.json')
    # Lab expands defaults when freezing. Require each supplied field to match.
    frozen = lock['plan']
    if (any(v != frozen[k] for k, v in plan.items() if k != 'cases')
            or any(v != approved[k] for row, approved in zip(plan['cases'], frozen['cases'], strict=True)
                   for k, v in row.items())):
        raise ValueError('working plan differs from frozen gameplay')
    gameplay = portable(plan, True, bundles=bundles)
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

    write_json(output / 'gameplay.json', gameplay)
    return baseline


def promote(source, output, bundles=False, boot_only=False):
    boot = portable(read(source / 'boot.json'), False, bundles=bundles)
    if boot_only:
        if (source / 'plan.json').exists() or (source / 'lock.json').exists():
            raise ValueError('boot-only promotion cannot discard gameplay')
        validate_split(None, boot)
        baseline = dict(version=1, action='boot-only')
    else:
        baseline = promote_gameplay(source, output, boot, bundles)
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
        baseline.setdefault('reference_blake3', pin['reference_blake3'])
        if (status != 'pass' or pin['id'] != name or pin['expected']['frames'] != boot['frames']
                or pin['reference_blake3'] != baseline['reference_blake3']
                or pin.get('firmware', {}) != boot.get('firmware', {})
                or pin['reference_options'] != boot['reference_options']):
            raise ValueError(f'{name}: boot lock differs from campaign')
        pins[name] = local['checksum']
    if 'reference_blake3' not in baseline:
        raise ValueError('boot-only suite needs at least one reproducible pin')
    write_json(output / 'boot.json', boot)
    write_json(output / 'baseline.json', baseline)


def restore(source, output, library, reference, jobs, firmware=()):
    boot = read(source / 'boot.json')
    baseline = read(source / 'baseline.json')
    if baseline.get('action') == 'boot-only':
        if (source / 'gameplay.json').exists() or 'reviewed' in baseline or not any(baseline['boot_checksums'].values()):
            raise ValueError('invalid boot-only baseline')
        gameplay = None
        routes = []
    else:
        gameplay = read(source / 'gameplay.json')
        routes = gameplay['cases']
        ids = {r['id'] for r in routes}
        if ids != set(baseline['reviewed']) or ids != set(baseline['recordings_sha256']):
            raise ValueError('plans differ from approved case list')
    validate_split(gameplay, boot)
    if {r['id'] for r in boot['cases']} != set(baseline['boot_checksums']):
        raise ValueError('plans differ from approved case list')
    if (gameplay is not None and gameplay != portable(gameplay, True)) or boot != portable(boot, False):
        raise ValueError('expected portable cartridge paths')
    library = library.resolve(strict=True)
    for row in routes + boot['cases']:
        path = library / Path(row['content']).relative_to('roms')
        if path.parent.is_symlink() or path.is_symlink():
            raise ValueError('unexpected symlink in cartridge path')
        if path.parent != library:
            extension = Path(path.name.removesuffix('.zst')).suffix
            if bundle_cartridge(path.parent, [extension]) != path:
                raise ValueError('expected exact bundle cartridge path')
    (output / 'roms').symlink_to(library, target_is_directory=True)
    if routes:
        (output / 'recordings').mkdir()
    for row in routes:
        dest = output / row['recording']
        shutil.copyfile(source / row['recording'], dest)
        if checksum(dest) != baseline['recordings_sha256'][row['id']]:
            raise ValueError(f"{row['id']}: recording checksum mismatch")
    mappings = [arg for file in firmware for arg in ('--firmware', file)]
    if gameplay is not None:
        write_json(output / 'gameplay.json', gameplay)
        subprocess.run([LAB, 'suite', 'freeze', output / 'gameplay.json', '--reference', reference,
                        '--review', source / 'baseline.json', '--output', output / 'lock.json', *mappings], check=True)

    # Don't retry unsupported cartridges or silently turn them into new pins.
    pins = baseline['boot_checksums']
    supported = [r for r in boot['cases'] if pins[r['id']] is not None]
    plan = output / 'boot.json'
    if supported:
        write_json(plan, dict(boot, cases=supported))
        subprocess.run([LAB, 'boot', 'record', plan, '--reference', reference, '-j', str(jobs), *mappings], check=True)
        for row in supported:
            name = row['id']
            if read(output / 'boots' / name / 'lock.json')['checksum'] != pins[name]:
                raise ValueError(f'{name}: boot checksum differs from approved baseline')
    write_json(plan, boot)
    print(f"Restored {len(routes)} routes and {len(supported)} boots; "
          f"{len(boot['cases']) - len(supported)} reference boots remain blocked.")


# Candidate settings are deliberately separate from the approved reference pins.
_USA = 'retroflux_genesis_region=usa'
CANDIDATE_OPTIONS = {
    'nes': ('retroflux_nes_audio=reference',),
    'ng': ('retroflux_ng_clock=verification',),
    'psx': ('retroflux_psx_cpu=interpreter',),
    'dc': ('retroflux_dc_cpu=interpreter',),
    'snes': (), 'gb': (), 'gbc': (), 'gba': (),
    'segapico': ('retroflux_genesis_system=pico', 'retroflux_genesis_audio_filter=disabled'),
    'genesis': (_USA, 'retroflux_genesis_audio_filter=disabled'),
    'segacd': (_USA, 'retroflux_genesis_audio_filter=disabled'),
    'sms': (_USA, 'retroflux_genesis_sms_fm=disabled'),
    'gg': (_USA, 'retroflux_genesis_system=gg'),
    'sg1000': (_USA, 'retroflux_genesis_system=sg-1000', 'retroflux_genesis_sms_fm=disabled'),
}


def boot_groups(system, plan):
    if system != 'gg':
        return [('boot', CANDIDATE_OPTIONS[system], plan)]
    # Genesis Plus GX 51348f6 selects GGMS for SMS cartridges in Game Gear
    # hardware. The port needs an explicit model; Lab options apply per batch.
    groups = []
    for ext, model in (('.gg', 'gg'), ('.sms', 'gg-sms')):
        cases = [r for r in plan['cases'] if r['content'].removesuffix('.zst').endswith(ext)]
        if cases:
            groups.append(('boot-' + model, (_USA, 'retroflux_genesis_system=' + model), dict(plan, cases=cases)))
    if sum(len(p['cases']) for _, _, p in groups) != len(plan['cases']):
        raise ValueError('unexpected Game Gear cartridge extension')
    return groups


def compare(work, system, reference, candidate, jobs, firmware=()):
    source = Path(__file__).resolve().parents[1] / 'regressions' / system
    boot = read(work / 'boot.json')
    play = read(source / 'baseline.json').get('action') != 'boot-only'
    if (boot != read(source / 'boot.json') or (work / 'gameplay.json').exists() != play
            or (play and read(work / 'gameplay.json') != read(source / 'gameplay.json'))):
        raise ValueError('plans differ from the selected system; restore the current regression suite')
    reports = {}

    def run(label, command, options):
        args = [LAB, *command, '--candidate', candidate, '-j', str(jobs), '--json']
        for file in firmware:
            args.extend(['--firmware', file])
        for value in options:
            args.extend(['--candidate-option', value])
        result = subprocess.run(args, stdout=subprocess.PIPE)
        report = json.loads(result.stdout)
        if result.returncode not in (0, 1, 2) or report['exit_code'] != result.returncode:
            raise ValueError(f'{label}: unexpected Lab exit {result.returncode}')
        reports[label] = report

    groups = boot_groups(system, boot)
    if play:
        run('gameplay', ['suite', 'run', work / 'lock.json', '--reference', reference], CANDIDATE_OPTIONS[system])
    for label, options, plan in groups:
        if plan is boot:
            run(label, ['boot', 'check', work / 'boot.json'], options)
        else:
            # Lab resolves ROMs and locks relative to the plan. Never edit boot.json.
            with tempfile.NamedTemporaryFile(dir=work, mode='w', suffix='.json') as subset:
                json.dump(plan, subset)
                subset.flush()
                run(label, ['boot', 'check', subset.name], options)
    return reports


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest='action', required=True)
    restore_cmd = actions.add_parser('restore')
    promote_cmd = actions.add_parser('promote')
    promote_cmd.add_argument('--boot-only', action='store_true', help='publish boot pins without a gameplay suite')
    promote_cmd.add_argument('--bundles', action='store_true', help='preserve title/title.ext bundles')
    for sub in (promote_cmd, restore_cmd):
        sub.add_argument('source', type=Path)
        sub.add_argument('--output', type=Path, required=True, help='new directory')
    restore_cmd.add_argument('--library', type=Path, required=True)
    compare_cmd = actions.add_parser('compare', help='run both suites on a trusted candidate')
    compare_cmd.add_argument('work', type=Path, help='restored workspace')
    compare_cmd.add_argument('--system', choices=CANDIDATE_OPTIONS, required=True)
    compare_cmd.add_argument('--candidate', type=Path, required=True, help='trusted port libretro core')
    compare_cmd.add_argument('--json', action='store_true', help='include the full Lab reports')
    for sub in (restore_cmd, compare_cmd):
        sub.add_argument('--firmware', action='append', default=[], metavar='NAME=FILE',
                         help='trusted firmware matching the public pins (repeatable)')
        sub.add_argument('--reference', type=Path, required=True, help='trusted pinned libretro core')
        sub.add_argument('-j', '--jobs', type=int, default=6, help='parallel workers (1–32)')
    args = parser.parse_args()
    os.umask(0o077)
    try:
        if args.action == 'compare':
            reports = compare(args.work, args.system, args.reference, args.candidate, args.jobs, args.firmware)
            if args.json:
                print(json.dumps(reports))
            else:
                for label, r in reports.items():
                    print(f"{label}: {r['passed']} passed, {r['failed']} failed, {r['blocked']} blocked")
            raise SystemExit(max(r['exit_code'] for r in reports.values()))
        if os.path.lexists(args.output):
            raise ValueError('expected a new output directory')
        args.output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=args.output.parent) as temp:
            out = Path(temp) / 'corpus'
            out.mkdir()
            if args.action == 'promote':
                promote(args.source, out, bundles=args.bundles, boot_only=args.boot_only)
            else:
                restore(args.source, out, args.library, args.reference, args.jobs, args.firmware)
            out.rename(args.output)
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
