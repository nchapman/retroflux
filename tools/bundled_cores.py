"""Fetch locked app emulators, or refresh both platforms explicitly."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from datetime import date
from functools import lru_cache
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile

from core_catalog import APP_TARGETS, Catalog, validate_tag


LOCK = Path('tools/bundled-cores.lock')
CACHE = Path('.retroflux/bundled-cores')
HEADER = '# target core version zip_sha256 library_sha256'


@lru_cache(maxsize=1)
def catalog():
    return Catalog.load()


def is_release(core):
    return catalog().cores[core]['provider'] == 'github'


def download(url):
    return subprocess.check_output([
        'curl', '-q', '-gfsSL', '--proto', '=https', '--retry', '3', '--connect-timeout', '20',
        '--max-time', '180', '--max-filesize', str(128 << 20), url,
    ])


def digest(data):
    return hashlib.sha256(data).hexdigest()


def check(name, data, expected):
    actual = digest(data)
    if actual != expected:
        raise ValueError(f'{name}: SHA-256 mismatch: expected {expected}, got {actual}')


def library(data, name, crc=None):
    # Never unpack paths from the archive, including other release assets.
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        if archive.namelist().count(name) != 1:
            raise ValueError(f'expected exactly one {name}')
        info = archive.getinfo(name)
        if not 0 < info.file_size <= 256 << 20:
            raise ValueError(f'invalid library size for {name}')
        if crc is not None and info.CRC != crc:
            raise ValueError(f'{name}: buildbot index CRC mismatch; retry after nightly rollover')
        return archive.read(info)


def atomic_write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        new = Path(tmp) / path.name
        new.write_bytes(data)
        new.replace(path)


@dataclass(frozen=True)
class Asset:
    target: str
    core: str
    version: str

    @property
    def name(self):
        return catalog().asset_id(self.core, self.version) + catalog().targets[self.target]['suffix']

    @property
    def url(self):
        return catalog().url(self.core, self.target, self.version)


@dataclass(frozen=True)
class Pin(Asset):
    zip_sha: str
    lib_sha: str

    @property
    def cache(self):
        return CACHE / f'{self.zip_sha}.zip'

    def stage(self, folder):
        mirror = os.environ.get('RETROFLUX_BUNDLED_MIRROR')
        if mirror and not mirror.startswith('https://'):
            raise ValueError('RETROFLUX_BUNDLED_MIRROR must be an HTTPS base URL')
        url = f"{mirror.rstrip('/')}/{self.cache.name}" if mirror else self.url
        cached = self.cache.is_file()
        data = self.cache.read_bytes() if cached else download(url)
        source = self.cache if cached else url
        check(f'{source} (restore {self.cache} from backup)', data, self.zip_sha)
        binary = library(data, self.name)
        check(self.name, binary, self.lib_sha)
        if not cached:
            atomic_write(self.cache, data)
        (folder / self.name).write_bytes(binary)


def read_lock(text):
    expected = {(target, core) for target in APP_TARGETS for core in catalog().defaults()}
    pins = []
    lines = text.splitlines()
    if not lines or lines[0] != HEADER:
        raise ValueError(f'invalid header in {LOCK}')
    for number, line in enumerate(lines[1:], 2):
        fields = line.split()
        if len(fields) != 5 or not all(re.fullmatch('[0-9a-f]{64}', s) for s in fields[-2:]):
            raise ValueError(f'{LOCK}:{number}: malformed pin')
        pin = Pin(*fields)
        key = pin.target, pin.core
        if key not in expected:
            raise ValueError(f'{LOCK}:{number}: unexpected or duplicate {key}')
        expected.remove(key)
        if is_release(pin.core):
            validate_tag(pin.version)
        elif date.fromisoformat(pin.version).isoformat() != pin.version:
            raise ValueError(f'invalid nightly date: {pin.version}')
        pins.append(pin)
    if expected:
        raise ValueError(f'{LOCK}: missing pins for {sorted(expected)}')
    return pins


def fetch(target, out):
    pins = [p for p in read_lock(LOCK.read_text()) if p.target == target]
    if out.exists() or out.is_symlink():
        raise FileExistsError(f'expected a new directory: {out}')
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        stage = Path(tmp) / 'verified'
        stage.mkdir()
        with ThreadPoolExecutor(max_workers=6) as pool:
            list(pool.map(lambda pin: pin.stage(stage), pins))
        stage.rename(out)
    for pin in pins:
        print(f'{pin.lib_sha}  {pin.name}')


def unique_entry(text, filename):
    matches = [row[:-1] for line in text.splitlines() if (row := line.split()) and row[-1] == filename]
    if len(matches) != 1:
        raise ValueError(f'expected one upstream checksum for {filename}')
    return matches[0]


def refresh(core, indexes):
    if is_release(core):
        repo = catalog().cores[core]['repository']
        slug = repo[len('https://github.com/'):]
        version = json.loads(download(f'https://api.github.com/repos/{slug}/releases/latest'))['tag_name']
        validate_tag(version)
        sums = download(f'{repo}/releases/download/{version}/SHA256SUMS').decode()
    pins = []
    for target in APP_TARGETS:
        crc = None
        if not is_release(core):
            # RetroArch 64abd1eb, core_updater_list.c: date, uncompressed CRC, filename.
            filename = catalog().url(core, target).rsplit('/', 1)[1]
            version, checksum = unique_entry(indexes[target], filename)
            crc = int(checksum, 16)
        asset = Asset(target, core, version)
        data = download(asset.url)
        if is_release(core):
            expected, = unique_entry(sums, asset.url.split('/')[-1])
            check(asset.url, data, expected)
        binary = library(data, asset.name, crc)
        pin = Pin(target, core, version, digest(data), digest(binary))
        atomic_write(pin.cache, data)
        pins.append(pin)
    return pins


def update():
    cores = catalog().defaults()
    indexes = {}
    if any(not is_release(core) for core in cores):
        for target in APP_TARGETS:
            base = catalog().targets[target]['buildbot']
            indexes[target] = download(f'{base}/.index-extended').decode()
    with ThreadPoolExecutor(max_workers=6) as pool:
        groups = pool.map(lambda core: refresh(core, indexes), cores)
        lines = [f'{p.target} {p.core} {p.version} {p.zip_sha} {p.lib_sha}' for group in groups for p in group]
    text = '\n'.join([HEADER, *sorted(lines), ''])
    read_lock(text)
    atomic_write(LOCK, text.encode())
    print(f'Updated {LOCK}. Review the diff and retain the matching ZIPs from {CACHE}.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('update')
    build = commands.add_parser('fetch')
    build.add_argument('target', choices=APP_TARGETS)
    build.add_argument('out', type=Path)
    args = parser.parse_args()
    if args.command == 'update':
        update()
    else:
        fetch(args.target, args.out)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError, zipfile.BadZipFile) as error:
        sys.exit(f'Bundled emulator error: {error}')
