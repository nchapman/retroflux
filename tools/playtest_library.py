"""Split a flat cartridge library into V2 playtests and neutral boot checks."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re

from playtest_campaign import validate_cases
from playtest_research import write_json


def prepare(folder, extension, selection, count, frames, options, output):
    if not re.fullmatch(r'\.[a-zA-Z0-9]+', extension):
        raise ValueError('expected a cartridge extension like .nes')
    if not isinstance(selection, list) or len(selection) != count or count < 1:
        raise ValueError(f'expected exactly {count} playtest titles')
    if not 1 <= frames <= 10000:
        raise ValueError('expected 1–10000 boot frames')

    # Match editions, not normalized titles: revisions and regions are distinct inputs.
    catalog = {}
    for path in sorted(folder.resolve(strict=True).iterdir()):
        if path.name.startswith('.'):
            continue
        name = path.name.removesuffix('.zst')
        if path.is_symlink() or not path.is_file() or not name.endswith(extension):
            raise ValueError(f'unexpected library entry: {path.name}')
        title = name.removesuffix(extension)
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
    validate_cases([row.copy() for row in play], output)
    boot = [dict(id='boot-' + hashlib.sha256(title.encode()).hexdigest()[:20], content=path)
            for title, path in catalog.items()]
    output.mkdir(parents=True, exist_ok=False, mode=0o700)
    write_json(output / 'games.json', play)
    if boot:
        write_json(output / 'boot.json', dict(version=1, frames=frames, reference_options=options, cases=boot))
    return len(boot)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('library', type=Path)
    parser.add_argument('--extension', required=True, help='e.g. .nes (also accepts .nes.zst)')
    parser.add_argument('--selection', type=Path, required=True, help='ordered JSON list of {id, game}; pilot first')
    parser.add_argument('--count', type=int, default=100)
    parser.add_argument('--frames', type=int, default=600, help='neutral boot frames (default 600)')
    parser.add_argument('--option', action='append', default=[], help='boot reference KEY=VALUE (repeatable)')
    parser.add_argument('--output', type=Path, required=True, help='new private directory')
    args = parser.parse_args()
    os.umask(0o077)
    try:
        selection = json.loads(args.selection.read_text())
        boots = prepare(args.library, args.extension, selection, args.count, args.frames,
                        args.option, args.output)
    except (OSError, ValueError, TypeError, KeyError) as error:
        parser.error(str(error))
    print(f'{args.count} playtests (games.json), {boots} boot tests' + (' (boot.json)' if boots else ''))


if __name__ == '__main__':
    main()
