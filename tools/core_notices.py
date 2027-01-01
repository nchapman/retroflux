"""Rebuild the offline core notices from both applications' verified release ZIPs."""

import io
import json
from pathlib import Path
import re
import zipfile

import bundled_cores as bundle


OUTPUT = Path('crates/retroflux-frontend/licenses/releases.json')


def read_release(pin):
    # Retroflux DB distributes only the library. Notices must come from the
    # original release asset, including any pre-rename member like Genesis.
    catalog = bundle.catalog()
    path = bundle.CACHE / f'{pin.zip_sha}.zip'
    cached = path.is_file()
    data = path.read_bytes() if cached else bundle.download(catalog.url(pin.core, pin.target, pin.version))
    bundle.check(path, data, pin.zip_sha)
    member = catalog.asset_id(pin.core, pin.version) + catalog.targets[pin.target]['suffix']
    notices = {}
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        if archive.namelist().count(member) != 1 or archive.getinfo(member).file_size > bundle.MAX_LIBRARY:
            raise ValueError(f'invalid release member: {member}')
        bundle.check(member, archive.read(member), pin.lib_sha)
        revision = archive.read('REVISION').decode('ascii').strip()
        if not re.fullmatch('[0-9a-f]{40}', revision):
            raise ValueError(f'invalid revision for {pin.name}')
        for item in archive.infolist():
            name = item.filename
            if item.is_dir() or not name.startswith(('LICENSE', 'COPYING', 'NOTICE', 'notices/')):
                continue
            if name in notices or item.file_size > 2 << 20:
                raise ValueError(f'unexpected notice: {name}')
            text = archive.read(item).decode('utf-8')
            if name.endswith('/libretro.h'):
                # The header is included for its opening MIT notice, not its API declarations.
                header, end, _ = text.partition('*/')
                if not end or 'Permission is hereby granted' not in header:
                    raise ValueError('missing libretro header license')
                text = header + end
            notices[name] = text
    if 'LICENSE' not in notices:
        raise ValueError(f'missing license for {pin.name}')
    if not cached:
        bundle.atomic_write(path, data)
    return pin.version, revision, notices


def dependencies(projects, by_core, texts):
    # Some crates refer to shared terms instead of carrying their own copy.
    # Present each by package name, not by the archive's staging directory.
    entries = {}
    for core, project in projects.items():
        vendors = by_core[core]
        inventory = texts[project['files']['notices/DEPENDENCIES.txt']]
        for line in inventory.splitlines():
            name, version, license, path = line.split('\t')
            entry = entries.setdefault(name, dict(versions=[], files={}))
            label = f'{version}  ·  {license}'
            if label not in entry['versions']:
                entry['versions'].append(label)
            files = {}
            if path.startswith('vendor/'):
                folder, _, file = path[7:].partition('/')
                if file:
                    files[file] = vendors[folder][file]
                else:
                    for file, index in vendors[folder].items():
                        files[f'{folder}/{file}'] = index
            else:
                files[path] = project['files'][path]
            for file, index in vendors.get(name, {}).items():
                files[f'{name}/{file}'] = index
            for file, index in files.items():
                if entry['files'].setdefault(file, index) != index:
                    entry['files'][f'{file} ({core})'] = index
    return dict(sorted(entries.items()))


def collect(pins):
    releases = {}
    versions = {}
    for pin in pins:
        versions.setdefault(pin.core, {})[pin.target] = pin.version
        if bundle.is_release(pin.core):
            release = read_release(pin)
            if releases.setdefault(pin.core, release) != release:
                raise ValueError(f'notices differ between platforms for {pin.core}')

    # Store shared licenses once but keep the attribution to each dependency.
    texts = {}
    projects = {}
    by_core = {}
    for core, (tag, revision, notices) in sorted(releases.items()):
        project = projects[core] = dict(tag=tag, revision=revision, files={})
        vendors = by_core[core] = {}
        for path, text in sorted(notices.items()):
            if path.startswith('notices/vendor/'):
                vendor, name = path.split('/', 3)[2:]
                files = vendors.setdefault(vendor, {})
            else:
                files, name = project['files'], path
            files[name] = texts.setdefault(text, len(texts))
    values = list(texts)
    return dict(versions=versions, projects=projects, vendors=dependencies(projects, by_core, values), texts=values)


if __name__ == '__main__':
    result = collect(bundle.read_lock(bundle.LOCK.read_text()))
    bundle.atomic_write(OUTPUT, (json.dumps(result, ensure_ascii=False, indent=2) + '\n').encode())
