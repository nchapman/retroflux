"""Build and sign one stable ARM64 APK locally. Never create a key or publish."""

import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile

from package_core import check_library


PACKAGE = 'org.retroflux.handheld'
OUTPUT = Path('target/android/releases')


def version_code(tag):
    # Reserve three decimal places apiece for minor and patch. Android's
    # versionCode, not a comparison of release titles, controls upgrades.
    part = r'(?:0|[1-9][0-9]{0,2})'
    if not re.fullmatch(rf'v{part}\.{part}\.{part}', tag):
        raise ValueError('expected a stable tag vX.Y.Z with components 0–999')
    major, minor, patch = map(int, tag[1:].split('.'))
    code = (major * 1000 + minor) * 1000 + patch
    if code <= 3:
        raise ValueError('versionCode must exceed the development baseline (3)')
    return code


def fingerprint(value):
    value = value.replace(':', '').lower()
    if not re.fullmatch('[0-9a-f]{64}', value):
        raise ValueError('expected a SHA-256 signing certificate fingerprint')
    return value


def inspect_apk(apk, expected):
    certs = subprocess.check_output(['apksigner', 'verify', '--print-certs', apk], text=True)
    signers = re.findall(r'^Signer #\d+ certificate SHA-256 digest: (\S+)$', certs, re.M)
    if (len(signers) != 1 or fingerprint(signers[0]) != expected
            or 'CN=Retroflux Local Development' in certs or 'CN=Android Debug' in certs):
        raise ValueError(f'{apk}: expected one release signer matching the pinned certificate')
    return apk_identity(apk)


def apk_identity(apk):
    info = subprocess.check_output(['aapt2', 'dump', 'badging', apk], text=True)
    identity = re.search(r"^package: name='([^']+)' versionCode='([0-9]+)' versionName='([^']+)'", info, re.M)
    if not identity or identity[1] != PACKAGE or "native-code: 'arm64-v8a'" not in info.splitlines():
        raise ValueError(f'{apk}: expected {PACKAGE} for ARM64 only')
    return identity[3], int(identity[2])


def verify_unsigned(apk, tag):
    if apk_identity(apk) != (tag[1:], version_code(tag)):
        raise ValueError('unsigned APK version does not match the release tag')
    subprocess.run(['zipalign', '-c', '-P', '16', '4', apk], check=True)
    # ZIP alignment alone says nothing about the ELF LOAD segments.
    with zipfile.ZipFile(apk) as archive:
        libraries = set()
        remaining = 1 << 30  # Bound aggregate native data before decompressing it.
        for item in archive.infolist():
            if not item.filename.startswith('lib/') or item.is_dir():
                continue
            remaining -= item.file_size
            if (not re.fullmatch(r'lib/arm64-v8a/lib[\w.-]+\.so', item.filename)
                    or item.filename in libraries or item.file_size > 256 << 20
                    or remaining < 0 or len(libraries) >= 256):
                raise ValueError(f'unexpected native library: {item.filename}')
            try:
                check_library(archive.read(item), 'android-arm64')
            except (RuntimeError, zipfile.LargeZipFile) as error:
                raise ValueError(f'unreadable APK library: {item.filename}') from error
            libraries.add(item.filename)
        for stem in ('retroflux_android', 'retroflux_pulse_libretro'):
            if f'lib/arm64-v8a/lib{stem}.so' not in libraries:
                raise ValueError(f'missing {stem} in unsigned APK')


def build(args):
    code = version_code(args.tag)
    version = args.tag[1:]
    expected = fingerprint(args.certificate)
    if not args.keystore.is_file() or args.alias.lower() == 'androiddebugkey':
        raise ValueError('supply an existing release keystore and non-debug alias')
    if args.previous:
        name, old = inspect_apk(args.previous, expected)
        if old != version_code('v' + name) or old >= code:
            raise ValueError('expected a lower, correctly versioned previous release')
    destination = OUTPUT / args.tag
    if destination.exists():
        raise ValueError(f'refusing to replace {destination}')
    OUTPUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUTPUT) as directory:
        stage = Path(directory)
        unsigned = args.unsigned_apk
        if unsigned is None:
            unsigned = stage / 'unsigned.apk'
            subprocess.run(['sh', 'apps/retroflux-android/build.sh', '--unsigned-release',
                            version, str(code), unsigned], check=True)
        else:
            verify_unsigned(unsigned, args.tag)
        assets = stage / 'assets'
        assets.mkdir()
        apk = assets / f'Retroflux-{version}-arm64-v8a.apk'
        # Let apksigner prompt. Never pass a password on the command line.
        subprocess.run(['apksigner', 'sign', '--ks', args.keystore, '--ks-key-alias', args.alias,
                        '--v4-signing-enabled', 'false', '--out', apk, unsigned], check=True)
        if inspect_apk(apk, expected) != (version, code):
            raise ValueError('signed APK version does not match the release tag')
        digest = hashlib.sha256(apk.read_bytes()).hexdigest()
        (assets / (apk.name + '.sha256')).write_text(f'{digest}  {apk.name}\n', encoding='ascii')
        assets.rename(destination)
    print(f'{destination / apk.name} (versionCode {code})\nCertificate SHA-256: {expected}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tag', help='stable GitHub release tag, e.g. v0.3.0')
    parser.add_argument('--unsigned-apk', type=Path, help='sign an already built release APK on an isolated runner')
    parser.add_argument('--keystore', type=Path, required=True)
    parser.add_argument('--alias', required=True)
    parser.add_argument('--certificate', required=True, help='pinned signer SHA-256')
    prior = parser.add_mutually_exclusive_group(required=True)
    prior.add_argument('--first', action='store_true', help='first public APK only')
    prior.add_argument('--previous', type=Path, help='last published APK')
    args = parser.parse_args()
    try:
        build(args)
    except (OSError, ValueError, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
