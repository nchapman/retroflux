"""List emulator metadata and resolve download links offline; never authorize code."""

import argparse
import json
from pathlib import Path
import re
import sys


CATALOG = Path(__file__).with_name('core-catalog.json')
APP_TARGETS = ('android-arm64', 'macos-arm64')
ID = re.compile(r'[A-Za-z0-9_-]+')
REPO = re.compile(r'https://(?:github\.com|gitlab\.com|git\.libretro\.com|codeberg\.org)/[\w.-]+/[\w.-]+')


def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f'duplicate catalog key: {key}')
        result[key] = value
    return result


def validate_tag(version):
    if not isinstance(version, str) or not re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+', version):
        raise ValueError(f'invalid release tag: {version}')


class Catalog:
    def __init__(self, data):
        for key in ('targets', 'cores'):
            if not isinstance(data[key], dict):
                raise ValueError(f'expected an object for {key}')
        self.targets = data['targets']
        self.cores = data['cores']
        for target, spec in self.targets.items():
            if (not ID.fullmatch(target) or not re.fullmatch(
                    r'https://buildbot\.libretro\.com/nightly/[a-z0-9_/-]+', spec['buildbot'])
                    or spec['suffix'] not in ('_libretro_android.so', '_libretro.so',
                                              '_libretro.dylib', '_libretro.dll')):
                raise ValueError(f'invalid catalog target: {target}')
        for core, entry in self.cores.items():
            self.validate(core, entry)
        if not self.defaults():
            raise ValueError('empty app bundle')

    @classmethod
    def load(cls, path=CATALOG):
        return cls(json.loads(path.read_text(encoding='utf-8'), object_pairs_hook=unique_keys))

    def validate(self, core, entry):
        targets = entry['targets']
        repo = entry['repository']
        if (not ID.fullmatch(core) or not isinstance(entry['default'], bool)
                or not all(isinstance(entry[k], str) and entry[k].strip() for k in ('name', 'license'))
                or (repo is not None and not REPO.fullmatch(repo))
                or not isinstance(targets, list) or len(set(targets)) != len(targets)
                or not set(targets) <= self.targets.keys()):
            raise ValueError(f'invalid catalog entry: {core}')
        for key, provider in (('asset_ids', 'github'), ('archives', 'buildbot')):
            if key in entry and (entry['provider'] != provider or not isinstance(entry[key], dict)):
                raise ValueError(f'invalid {key} for {core}')
        if 'app_targets' in entry:
            apps = entry['app_targets']
            if (not entry['default'] or entry['provider'] != 'buildbot'
                    or not isinstance(apps, list) or not apps
                    or not all(app in APP_TARGETS for app in apps) or len(set(apps)) != len(apps)):
                raise ValueError(f'invalid app_targets for {core}')
        if core == 'retroflux_pulse':
            if entry['provider'] != 'sdk' or not entry['default'] or targets:
                raise ValueError('Pulse must be built from the SDK')
            return
        if entry['default'] and (not repo or not re.fullmatch('[a-z0-9_]+', core)
                                 or not set(entry.get('app_targets', APP_TARGETS)) <= set(targets)):
            raise ValueError(f'invalid or unavailable app default: {core}')
        if entry['provider'] == 'github':
            if not core.startswith('retroflux_') or repo != 'https://github.com/nchapman/' + core.replace('_', '-'):
                raise ValueError(f'invalid release repository for {core}')
            validate_tag(entry['tag'])
            for tag, alias in entry.get('asset_ids', {}).items():
                validate_tag(tag)
                if not re.fullmatch('retroflux_[a-z0-9_]+', alias):
                    raise ValueError(f'invalid release alias for {core}')
        elif entry['provider'] == 'buildbot' and not core.startswith('retroflux_'):
            for target, name in entry.get('archives', {}).items():
                if (target not in targets or not re.fullmatch(core + r'_libretro(?:_android)?\.(?:so|dll|dylib)\.zip', name)
                        or entry['default']):
                    raise ValueError(f'invalid or unsupported archive for {core}: {name}')
        else:
            raise ValueError(f'invalid provider for {core}')

    @staticmethod
    def is_default(entry, target):
        return entry['default'] and (target is None or target in entry.get('app_targets', APP_TARGETS))

    def defaults(self, target=None):
        return [k for k, v in self.cores.items() if v['provider'] != 'sdk' and self.is_default(v, target)]

    def asset_id(self, core, tag):
        # Preserve filenames on tags published before a project rename.
        entry = self.cores[core]
        return entry.get('asset_ids', {}).get(tag, core) if entry['provider'] == 'github' else core

    def url(self, core, target, version=None):
        entry = self.cores[core]
        if target not in entry['targets']:
            raise ValueError(f'no download for {core} on {target}')
        if entry['provider'] == 'github':
            tag = entry['tag'] if version is None else version
            validate_tag(tag)
            product = self.asset_id(core, tag).replace('_', '-')
            return f"{entry['repository']}/releases/download/{tag}/{product}-{tag[1:]}-{target}.zip"
        spec = self.targets[target]
        filename = entry.get('archives', {}).get(target, core + spec['suffix'] + '.zip')
        return f"{spec['buildbot']}/{filename}"

    def listing(self, target=None, defaults=False):
        for core, entry in self.cores.items():
            if defaults and not self.is_default(entry, target):
                continue
            if target and target not in entry['targets']:
                continue
            targets = [target] if target else entry['targets']
            yield core, {**entry, 'downloads': {t: self.url(core, t) for t in targets}}


def main():
    catalog = Catalog.load()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('core', nargs='?', help='exact core ID (default: all)')
    parser.add_argument('--target', choices=catalog.targets, help='only downloads available for this target')
    parser.add_argument('--defaults', action='store_true', help='only app defaults')
    args = parser.parse_args()
    entries = dict(catalog.listing(args.target, args.defaults))
    if args.core:
        if args.core not in entries:
            parser.error(f'no matching entry for {args.core}')
        entries = {args.core: entries[args.core]}
    print(json.dumps(entries, indent=2, ensure_ascii=False))


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(f'Emulator catalog error: {error}')
