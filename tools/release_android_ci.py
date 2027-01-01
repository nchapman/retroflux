"""Prepare the unsigned APK and find the upgrade baseline without signing credentials."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import zipfile

from release_android import apk_identity, verify_unsigned, version_code


REPO = 'nchapman/retroflux'


def build_unsigned(tag, root, output):
    code = version_code(tag)
    subprocess.run(['sh', 'apps/retroflux-android/build.sh', '--vendored-release',
                    tag[1:], str(code), output.resolve()], cwd=root, check=True)
    verify_unsigned(output, tag)


def previous_tag(tag, releases):
    candidate = version_code(tag)
    previous = None
    for release in releases:
        if release['draft'] or release['prerelease']:
            continue
        names = [asset['name'] for asset in release['assets'] if asset['name'].lower().endswith('.apk')]
        if not names:
            continue
        other = release['tag_name']
        code = version_code(other)
        if names != [f'Retroflux-{other[1:]}-arm64-v8a.apk']:
            raise ValueError(f'unexpected APK assets on {other}')
        if code > candidate:
            raise ValueError(f'cannot publish {tag} behind newer Android release {other}')
        if code < candidate and (previous is None or code > version_code(previous)):
            previous = other
    return previous


def fetch_previous(tag, output):
    pages = json.loads(subprocess.check_output([
        'gh', 'api', '--paginate', '--slurp', f'repos/{REPO}/releases?per_page=100',
    ], timeout=300))
    previous = previous_tag(tag, (release for page in pages for release in page))
    if previous:
        with tempfile.TemporaryDirectory(dir=output.parent) as stage:
            apk = Path(stage) / 'previous.apk'
            subprocess.run(['gh', 'release', 'download', previous, '--repo', REPO,
                            '--pattern', f'Retroflux-{previous[1:]}-arm64-v8a.apk',
                            '--output', apk], check=True, timeout=300)
            if apk_identity(apk) != (previous[1:], version_code(previous)):
                raise ValueError('previous release tag does not match its APK')
            apk.rename(output)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tag')
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--source', type=Path, help='build the extracted source archive')
    mode.add_argument('--previous', action='store_true', help='fetch the last stable APK, if any')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.output.exists():
        parser.error('refusing to overwrite an existing file')
    try:
        if args.previous:
            fetch_previous(args.tag, args.output)
        else:
            build_unsigned(args.tag, args.source, args.output)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError, zipfile.BadZipFile) as error:
        parser.error(str(error))
