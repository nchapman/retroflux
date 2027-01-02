"""Pin one Retroflux DB snapshot or stage the app's reviewed native libraries."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from datetime import date
from functools import lru_cache
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from core_catalog import APP_TARGETS, Catalog, unique_keys, validate_tag


BASE = 'https://db.retroflux.io'
LOCK = Path('tools/bundled-cores.lock')
CACHE = Path('.retroflux/bundled-cores')
SHA = re.compile('[0-9a-f]{64}')
MAX_DOWNLOAD = 128 << 20
MAX_LIBRARY = 256 << 20


@lru_cache(maxsize=1)
def catalog():
    return Catalog.load()


def is_release(core):
    return catalog().cores[core]['provider'] == 'github'


def download(url, limit=MAX_DOWNLOAD):
    return subprocess.check_output([
        'curl', '-q', '-gfsSL', '--proto', '=https', '--retry', '3', '--connect-timeout', '20',
        '--max-time', '180', '--max-filesize', str(limit), url,
    ])


def digest(data):
    return hashlib.sha256(data).hexdigest()


def check(name, data, expected):
    actual = digest(data)
    if actual != expected:
        raise ValueError(f'{name}: SHA-256 mismatch: expected {expected}, got {actual}')


def atomic_write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        new = Path(tmp) / path.name
        new.write_bytes(data)
        new.replace(path)


def unpack(data, size):
    # Bound the decoder window and the output independently. Never trust a frame
    # header to specify the installed size (streamed frames may omit it entirely).
    with tempfile.TemporaryFile() as source:
        source.write(data)
        source.seek(0)
        with subprocess.Popen(['zstd', '-qdc', '-M64MB'], stdin=source, stdout=subprocess.PIPE) as proc:
            library = proc.stdout.read(size + 1)
            if len(library) != size:
                proc.kill()
                raise ValueError(f'decompressed size mismatch: expected {size} bytes')
            if proc.wait():
                raise ValueError('invalid Zstandard library')
            return library


def valid_date(value):
    try:
        return isinstance(value, str) and date.fromisoformat(value).isoformat() == value
    except ValueError:
        return False


def valid_sha(value):
    return isinstance(value, str) and SHA.fullmatch(value) is not None


@dataclass(frozen=True)
class Pin:
    target: str
    core: str
    version: str
    sha: str
    lib_sha: str
    download_size: int
    installed_size: int
    zip_sha: str

    @property
    def name(self):
        return self.core + catalog().targets[self.target]['suffix']

    @property
    def url(self):
        return f'{BASE}/cores/{self.sha}.zst'

    @property
    def cache(self):
        return CACHE / f'{self.sha}.zst'

    def validate(self):
        if not valid_sha(self.sha) or not valid_sha(self.lib_sha):
            raise ValueError('invalid library or download digest')
        if (type(self.download_size) is not int or not 0 < self.download_size <= MAX_DOWNLOAD
                or type(self.installed_size) is not int or not 0 < self.installed_size <= MAX_LIBRARY):
            raise ValueError('invalid download or installed size')
        if is_release(self.core):
            validate_tag(self.version)
            if not valid_sha(self.zip_sha):
                raise ValueError('missing release ZIP digest')
        elif self.zip_sha != '-' or not valid_date(self.version):
            raise ValueError('invalid nightly provenance')

    def row(self):
        return (f'{self.target} {self.core} {self.version} {self.sha} {self.lib_sha} '
                f'{self.download_size} {self.installed_size} {self.zip_sha}')

    def stage(self, folder):
        cached = self.cache.is_file()
        if cached:
            with self.cache.open('rb') as f:
                data = f.read(self.download_size + 1)
        else:
            data = download(self.url, self.download_size)
        if len(data) != self.download_size:
            raise ValueError(f'{self.cache}: expected {self.download_size} bytes, got {len(data)}')
        check(self.cache, data, self.sha)
        binary = unpack(data, self.installed_size)
        check(self.name, binary, self.lib_sha)
        if not cached:
            atomic_write(self.cache, data)
        if folder is not None:
            (folder / self.name).write_bytes(binary)


def read_lock(text):
    expected = {(target, core) for target in APP_TARGETS for core in catalog().defaults(target)}
    pins = []
    lines = text.splitlines()
    header = lines[0].split() if lines else []
    if len(header) != 3 or header[:2] != ['#', 'retroflux-db'] or not valid_sha(header[2]):
        raise ValueError(f'invalid snapshot header in {LOCK}')
    for number, line in enumerate(lines[1:], 2):
        fields = line.split()
        try:
            if tuple(fields[:2]) not in expected:
                raise ValueError('unexpected or duplicate core')
            target, core, version, sha, lib_sha, size, installed, original = fields
            pin = Pin(target, core, version, sha, lib_sha, int(size), int(installed), original)
            pin.validate()
        except (TypeError, ValueError) as error:
            raise ValueError(f'{LOCK}:{number}: {error}') from error
        expected.remove((pin.target, pin.core))
        pins.append(pin)
    if expected:
        raise ValueError(f'{LOCK}: missing pins for {sorted(expected)}')
    return pins


def stage(pins, folder=None):
    with ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(lambda pin: pin.stage(folder), pins))


def fetch(target, out):
    pins = [p for p in read_lock(LOCK.read_text()) if p.target == target]
    if out.exists() or out.is_symlink():
        raise FileExistsError(f'expected a new directory: {out}')
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        folder = Path(tmp) / 'verified'
        folder.mkdir()
        stage(pins, folder)
        folder.rename(out)
    for pin in pins:
        print(f'{pin.lib_sha}  {pin.name}')


def manifest(path):
    url = f'{BASE}/v1/cores/{path}'
    try:
        return json.loads(download(url, 8 << 20), object_pairs_hook=unique_keys)
    except (ValueError, subprocess.CalledProcessError) as error:
        raise ValueError(f'could not retrieve Retroflux DB manifest: {url}') from error


def from_entry(target, core, entry):
    version = entry['build_date']
    if not valid_date(version):
        raise ValueError('invalid build date')
    original = '-'
    if is_release(core):
        # The release member may predate a rename, e.g. Genesis -> MD. Only
        # the canonical DB filename is installed; the ZIP supplies notices.
        github = entry['github']
        version = github['tag']
        validate_tag(version)
        original = github['sha256']
        url = catalog().url(core, target, version)
        member = catalog().asset_id(core, version) + catalog().targets[target]['suffix']
        if (github['repository'] != catalog().cores[core]['repository'][len('https://github.com/'):]
                or github['asset'] != url.rsplit('/', 1)[1] or github['member'] != member):
            raise ValueError('release provenance does not match catalog')
    elif 'github' in entry:
        raise ValueError('unexpected release provenance')
    pin = Pin(target, core, version, entry['sha256'], entry['library_sha256'],
              entry['download_size'], entry['installed_size'], original)
    pin.validate()
    if entry['filename'] != pin.name or BASE + entry['url'] != pin.url:
        raise ValueError('unexpected filename or download URL')
    return pin


# retroflux-db cca7f40, src/cores.rs: refresh and capture_target. IDs hash
# ordered JSON tuples, not the response bytes. Rebuild the field order even
# if an intermediary reorders object keys. Dates are not part of identity.
def identity(value):
    return digest(json.dumps(value, ensure_ascii=False, separators=(',', ':')).encode())


def collection_id(targets):
    keys = ('snapshot', 'core_count', 'download_size', 'installed_size')
    return identity([1, {t: {k: row[k] for k in keys} for t, row in sorted(targets.items())}])


def target_id(target, cores):
    files = []
    for core, entry in sorted(cores.items()):
        github = entry.get('github')
        if github is not None:
            github = {k: github[k] for k in ('repository', 'tag', 'asset', 'member', 'sha256')}
        binary = [entry['filename'], entry['library_sha256'], entry['sha256'], github]
        credits = {k: entry[k] for k in ('name', 'authors', 'source', 'license')}
        if credits['license'] is not None:
            credits['license'] = {k: credits['license'][k] for k in ('name', 'url')}
        files.append([core, binary, credits])
    return identity([2, target, files])


def resolve(selector):
    if selector != 'latest' and not valid_sha(selector) and not valid_date(selector):
        raise ValueError('expected latest, YYYY-MM-DD or a snapshot ID')
    index = manifest(selector)
    snapshot = index['snapshot']
    if (index['schema'] != 1 or snapshot != collection_id(index['targets'])
            or (valid_sha(selector) and selector != snapshot)
            or (valid_date(selector) and selector != index.get('date'))):
        raise ValueError('unexpected Retroflux DB collection')
    rows = [f'# retroflux-db {snapshot}']
    for target in APP_TARGETS:
        summary = index['targets'][target]
        data = manifest(f'{snapshot}/{target}')
        if (data['schema'] != 2 or data['target'] != target or not valid_sha(summary['snapshot'])
                or any(data[k] != summary[k] for k in ('snapshot', 'core_count', 'download_size', 'installed_size'))
                or data['core_count'] != len(data['cores'])
                or target_id(target, data['cores']) != summary['snapshot']):
            raise ValueError(f'inconsistent Retroflux DB manifest for {target}')
        for core in sorted(catalog().defaults(target)):
            try:
                rows.append(from_entry(target, core, data['cores'][core]).row())
            except (KeyError, ValueError, TypeError) as error:
                raise ValueError(f'{target}/{core}: invalid or missing snapshot entry: {error}') from error
    return '\n'.join(rows) + '\n'


def update(snapshot):
    if not valid_sha(snapshot):
        raise ValueError('update requires an approved global snapshot ID')
    text = resolve(snapshot)
    pins = read_lock(text)
    stage(pins)
    atomic_write(LOCK, text.encode())
    print(f'Updated {LOCK} from {text.splitlines()[0][2:]}. Review the pins and refresh notices.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    preview = commands.add_parser('preview', help='print candidate pins without installing or locking them')
    preview.add_argument('--snapshot', default='latest', help='latest, YYYY-MM-DD or global snapshot ID')
    refresh = commands.add_parser('update')
    refresh.add_argument('--snapshot', required=True, help='approved global snapshot ID')
    build = commands.add_parser('fetch')
    build.add_argument('target', choices=APP_TARGETS)
    build.add_argument('out', type=Path)
    args = parser.parse_args()
    if args.command == 'preview':
        sys.stdout.write(resolve(args.snapshot))
    elif args.command == 'update':
        update(args.snapshot)
    else:
        fetch(args.target, args.out)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        sys.exit(f'Bundled emulator error: {error}')
