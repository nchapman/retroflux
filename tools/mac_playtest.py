"""Wrap a trusted private ARM64 playtest package for local use in Finder."""
import argparse
import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile

from playtest_package import ARCHIVE, PREVIEWS, VERSION, digest, inspect, sums


LAUNCHER = Path(__file__).resolve().parents[1] / 'apps/retroflux/macos'


def verify(stage):
    desktop = stage / 'macos-arm64'
    hashes = {}
    for line in (stage / 'SHA256SUMS').read_text().splitlines():
        checksum, name = line.split('  ', 1)
        if name in hashes:
            raise ValueError('duplicate checksum')
        hashes[name] = checksum
    for path in [stage / ARCHIVE, desktop / 'BUILD.json', desktop / 'retroflux',
                 *(desktop / 'notices').rglob('*')]:
        if path.is_symlink():
            raise ValueError('unexpected symlink')
        if not path.is_dir() and digest(path) != hashes.get(path.relative_to(stage).as_posix()):
            raise ValueError(f'checksum mismatch: {path.name}')
    record = json.loads((desktop / 'BUILD.json').read_bytes())
    previews = record['technical_previews']
    if (record['version'] != VERSION or record['target'] != desktop.name
            or record['source_sha256'] != hashes[ARCHIVE]
            or previews != [name for name in PREVIEWS if name in record['commits']]
            or record.get('native_profile') != ('full' if previews else 'nintendo')):
        raise ValueError('expected matching native macOS playtest package')
    return previews


def build(stage, output):
    if output.exists() or output.is_symlink():
        raise ValueError('choose a new output directory')
    previews = verify(stage)
    desktop = stage / 'macos-arm64'
    run = subprocess.check_call
    with tempfile.TemporaryDirectory() as workspace:
        work = Path(workspace)
        app = work / 'Retroflux.app'
        contents = app / 'Contents'
        resources = contents / 'Resources'
        resources.mkdir(parents=True)
        (contents / 'MacOS').mkdir()
        (contents / 'Helpers').mkdir()
        shutil.copytree(desktop / 'notices', resources / 'notices')
        shutil.copyfile(desktop / 'BUILD.json', resources / 'BUILD.json')
        helper = contents / 'Helpers/retroflux'
        shutil.copy2(desktop / 'retroflux', helper)
        run(['codesign', '--verify', '--strict', helper])
        # Fail early on a historical native binary that predates ZIP loading.
        help_text = subprocess.check_output([helper, 'run', '--help'], text=True)
        if '--native' not in help_text or 'ZIP' not in help_text.rpartition('--native')[2].split('--', 1)[0]:
            raise ValueError('rebuild the native desktop package with ZIP support')
        launcher = contents / 'MacOS/Retroflux'
        run(['xcrun', 'swiftc', '-swift-version', '6', '-O', '-target', 'arm64-apple-macosx13.0',
             '-warnings-as-errors', LAUNCHER / 'main.swift', '-o', launcher])
        inspect(launcher, [])
        icons = work / 'Retroflux.iconset'
        icons.mkdir()
        # Preserve the designer's pixel-aligned small rendition, not a downscale.
        for points in (16, 32, 128, 256, 512):
            for scale, suffix in ((1, ''), (2, '@2x')):
                shutil.copyfile(LAUNCHER / 'icons' / f'Retroflux-{points * scale}.png',
                                icons / f'icon_{points}x{points}{suffix}.png')
        run(['iconutil', '-c', 'icns', icons, '-o', resources / 'Retroflux.icns'])
        (contents / 'Info.plist').write_bytes(plistlib.dumps(dict(
            CFBundleIdentifier='org.retroflux.playtest', CFBundleExecutable='Retroflux',
            CFBundleName='Retroflux', CFBundleIconFile='Retroflux.icns', CFBundlePackageType='APPL',
            CFBundleShortVersionString=VERSION.split('-')[0], CFBundleVersion='1',
            NSHighResolutionCapable=True, RetrofluxPreviews=previews)))
        run(['codesign', '--force', '--sign', '-', app])
        run(['codesign', '--verify', '--deep', '--strict', app])
        archive = work / f'Retroflux-{VERSION}-macos-arm64-private.zip'
        run(['ditto', '-c', '-k', '--norsrc', '--keepParent', app, archive])
        output.mkdir(parents=True, mode=0o700)
        run(['ditto', '-x', '-k', archive, output])
        run(['codesign', '--verify', '--deep', '--strict', output / app.name])
        shutil.copyfile(archive, output / archive.name)
        (output / 'SHA256SUMS').write_bytes(sums({archive.name: digest(archive)}))
        print('Local playtest only:', output / app.name)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path, help='trusted directory containing SHA256SUMS and macos-arm64')
    parser.add_argument('output', type=Path, help='new private directory')
    args = parser.parse_args()
    build(args.stage, args.output)
