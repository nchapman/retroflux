"""Fetch locked app emulators, or refresh both platforms explicitly."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from datetime import date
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


LOCK = Path('tools/bundled-cores.lock')
CACHE = Path('.retroflux/bundled-cores')
THIRD_PARTY = Path('crates/retroflux-frontend/src/emulators/third_party.txt')
OWN = tuple('retroflux_' + name for name in 'gb gba md nes p8 psx snes'.split())
SUFFIX = {'android-arm64': '_libretro_android.so', 'macos-arm64': '_libretro.dylib'}
NIGHTLY = {
    'android-arm64': 'https://buildbot.libretro.com/nightly/android/latest/arm64-v8a',
    'macos-arm64': 'https://buildbot.libretro.com/nightly/apple/osx/arm64/latest',
}
RENAMED = {
    ('retroflux_p8', 'v0.1.1'): 'retroflux_pico',
    ('retroflux_md', 'v0.3.0'): 'retroflux_genesis',
}
HEADER = '# target core version zip_sha256 library_sha256'


def cores():
    names = THIRD_PARTY.read_text().splitlines()
    if (not names or len(set(names)) != len(names) or
            any(not re.fullmatch('[a-z0-9_]+', n) or n.startswith('retroflux_') for n in names)):
        raise ValueError(f'invalid or duplicate core in {THIRD_PARTY}')
    return [*OWN, *names]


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


def validate_tag(version):
    if not isinstance(version, str) or not re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+', version):
        raise ValueError(f'invalid release tag: {version}')


def release_url(core, version):
    repo = core.replace('_', '-')
    return f'https://github.com/nchapman/{repo}/releases/download/{version}'


def asset_id(core, version):
    # These tags predate the repo renames; keep the published filename on disk.
    return RENAMED.get((core, version), core)


@dataclass(frozen=True)
class Asset:
    target: str
    core: str
    version: str

    @property
    def name(self):
        return asset_id(self.core, self.version) + SUFFIX[self.target]

    @property
    def url(self):
        if self.core in OWN:
            repo = asset_id(self.core, self.version).replace('_', '-')
            return f'{release_url(self.core, self.version)}/{repo}-{self.version[1:]}-{self.target}.zip'
        return f'{NIGHTLY[self.target]}/{self.name}.zip'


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
    expected = {(target, core) for target in SUFFIX for core in cores()}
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
        if pin.core in OWN:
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
    if core in OWN:
        repo = core.replace('_', '-')
        version = json.loads(download(f'https://api.github.com/repos/nchapman/{repo}/releases/latest'))['tag_name']
        validate_tag(version)
        sums = download(f'{release_url(core, version)}/SHA256SUMS').decode()
    pins = []
    for target, suffix in SUFFIX.items():
        crc = None
        if core not in OWN:
            # RetroArch 4e9f438, core_updater_list.c: date, uncompressed CRC, filename.
            version, checksum = unique_entry(indexes[target], core + suffix + '.zip')
            crc = int(checksum, 16)
        asset = Asset(target, core, version)
        data = download(asset.url)
        if core in OWN:
            expected, = unique_entry(sums, asset.url.split('/')[-1])
            check(asset.url, data, expected)
        binary = library(data, asset.name, crc)
        pin = Pin(target, core, version, digest(data), digest(binary))
        atomic_write(pin.cache, data)
        pins.append(pin)
    return pins


def update():
    indexes = {target: download(f'{url}/.index-extended').decode() for target, url in NIGHTLY.items()}
    with ThreadPoolExecutor(max_workers=6) as pool:
        groups = pool.map(lambda core: refresh(core, indexes), cores())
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
    build.add_argument('target', choices=SUFFIX)
    build.add_argument('out', type=Path)
    args = parser.parse_args()
    if args.command == 'update':
        update()
    else:
        fetch(args.target, args.out)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError, zipfile.BadZipFile) as error:
        sys.exit(f'Bundled emulator error: {error}')
