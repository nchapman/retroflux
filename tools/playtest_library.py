"""Split a cartridge library into V2 playtests and neutral boot checks."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re

from playtest_campaign import validate_cases
from playtest_research import write_json


def bundle_cartridge(folder, extensions):
    cartridge = None
    for path in folder.iterdir():
        if path.is_symlink() or not path.is_file():
            raise ValueError(f'unexpected bundle entry: {path.name}')
        if path.name == f'{folder.name} (Lock-on).bin':
            continue
        if not any(path.name.removesuffix('.zst') == folder.name + ext for ext in extensions):
            raise ValueError(f'unexpected bundle entry: {path.name}')
        if cartridge is not None:
            raise ValueError(f'ambiguous cartridge: {folder.name}')
        cartridge = path
    if cartridge is None:
        raise ValueError(f'missing cartridge: {folder.name}')
    return cartridge


def prepare(folder, extension, selection, count, frames, options, output, bundles=False, skip_sf7000=False):
    extensions = [extension] if isinstance(extension, str) else extension
    if (not isinstance(extensions, list) or not extensions
            or any(not isinstance(ext, str) or not re.fullmatch(r'\.[a-zA-Z0-9]+', ext) for ext in extensions)):
        raise ValueError('expected a cartridge extension like .nes')
    if skip_sf7000 and extensions != ['.sg']:
        raise ValueError('SF-7000 disk exclusion requires an SG-1000 cartridge library')
    if not isinstance(selection, list) or len(selection) != count or count < 0:
        raise ValueError(f'expected exactly {count} playtest titles')
    if not 1 <= frames <= 10000:
        raise ValueError('expected 1–10000 boot frames')

    # Match editions, not normalized titles: revisions and regions are distinct inputs.
    catalog = {}
    for path in sorted(folder.resolve(strict=True).iterdir()):
        if path.is_symlink():
            raise ValueError(f'unexpected library entry: {path.name}')
        if path.name.startswith('.'):
            continue
        if skip_sf7000 and path.is_file() and path.suffix == '.sf':
            print(f'Not a cartridge (SF-7000 disk): {path.name}')
            continue
        if bundles and path.is_dir():
            path = bundle_cartridge(path, extensions)
        title, dot, suffix = path.name.removesuffix('.zst').rpartition('.')
        if not path.is_file() or dot + suffix not in extensions:
            raise ValueError(f'unexpected library entry: {path.name}')
        if not title or title in catalog:
            raise ValueError(f'ambiguous cartridge: {path.name}')
        catalog[title] = str(path)

    play = []
    for row in selection:
        title = row['game']
        if title not in catalog:
            raise ValueError(f'missing or repeated playtest title: {title}')
        play.append(dict(id=row['id'], game=title, content=catalog.pop(title)))
    # Validate using the campaign's own rules before creating the output directory.
    if play:
        validate_cases([row.copy() for row in play], output)
    elif not catalog:
        raise ValueError('expected a nonempty library')
    boot = [dict(id='boot-' + hashlib.sha256(title.encode()).hexdigest()[:20], content=path)
            for title, path in catalog.items()]
    output.mkdir(parents=True, exist_ok=False, mode=0o700)
    if play:
        write_json(output / 'games.json', play)
    if boot:
        write_json(output / 'boot.json', dict(version=1, frames=frames, reference_options=options, cases=boot))
    return len(boot)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('library', type=Path)
    parser.add_argument('--extension', action='append', required=True,
                        help='e.g. .nes (repeatable; also accepts .nes.zst)')
    parser.add_argument('--bundles', action='store_true', help='also accept title/title.ext bundles')
    parser.add_argument('--skip-sf7000', action='store_true', help='report and exclude .sf disks from an .sg library')
    split = parser.add_mutually_exclusive_group(required=True)
    split.add_argument('--selection', type=Path, help='ordered JSON list of {id, game}; pilot first')
    split.add_argument('--boot-only', action='store_true', help='test every title without recording gameplay')
    parser.add_argument('--count', type=int, help='expected selection size (default 100)')
    parser.add_argument('--frames', type=int, default=600, help='neutral boot frames (default 600)')
    parser.add_argument('--option', action='append', default=[], help='boot reference KEY=VALUE (repeatable)')
    parser.add_argument('--output', type=Path, required=True, help='new private directory')
    args = parser.parse_args()
    os.umask(0o077)
    try:
        if args.boot_only and args.count is not None:
            parser.error('--count requires --selection')
        count = 100 if args.count is None else args.count
        if count < 1:
            parser.error('expected positive --count or use --boot-only')
        selection = [] if args.boot_only else json.loads(args.selection.read_text())
        boots = prepare(args.library, args.extension, selection, 0 if args.boot_only else count, args.frames,
                        args.option, args.output, bundles=args.bundles, skip_sf7000=args.skip_sf7000)
    except (OSError, ValueError, TypeError, KeyError) as error:
        parser.error(str(error))
    if selection:
        print(f'{len(selection)} playtests (games.json)')
    if boots:
        print(f'{boots} boot tests (boot.json)')


if __name__ == '__main__':
    main()
