"""Offline bundle checks using inert ZIP fixtures for both app packagers."""

import binascii
from contextlib import ExitStack, redirect_stdout
import io
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import bundled_cores as bundle


def archive(name, data):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w') as out:
        out.writestr(name, data)
        out.writestr('../unexpected', b'ignore')
    return buf.getvalue()


class LockTests(unittest.TestCase):
    def test_checked_in_lock_covers_both_targets(self):
        pins = bundle.read_lock(bundle.LOCK.read_text())
        for target in bundle.SUFFIX:
            names = {p.name for p in pins if p.target == target}
            self.assertEqual(len(names), len(bundle.cores()))

    def test_rejects_incomplete_duplicate_unknown_or_invalid_pins(self):
        text = bundle.LOCK.read_text()
        row = text.splitlines()[1]
        for replacement in ('', row + '\n' + row, 'unknown ' + row.split(' ', 1)[1], row[:-1]):
            with self.subTest(replacement=replacement), self.assertRaises(ValueError):
                bundle.read_lock(text.replace(row + '\n', replacement + '\n' if replacement else ''))


class FetchTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(redirect_stdout(io.StringIO()))
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        third = root / 'third_party.txt'
        third.write_text('example\n')
        stack.enter_context(patch.multiple(bundle, LOCK=root / 'lock', CACHE=root / 'cache',
                                           THIRD_PARTY=third, OWN=('retroflux_p8',)))
        stack.enter_context(patch.dict(os.environ, RETROFLUX_BUNDLED_MIRROR=''))
        self.out = root / 'out'
        self.urls = {'https://api.github.com/repos/nchapman/retroflux-p8/releases/latest': b'{"tag_name":"v0.1.1"}'}
        release = 'https://github.com/nchapman/retroflux-p8/releases/download/v0.1.1'
        self.sums = release + '/SHA256SUMS'
        self.urls[self.sums] = b''
        for target, suffix in bundle.SUFFIX.items():
            name = 'retroflux_pico' + suffix
            data = archive(name, name.encode())
            filename = f'retroflux-pico-0.1.1-{target}.zip'
            self.urls[f'{release}/{filename}'] = data
            self.urls[self.sums] += f'{bundle.digest(data)}  {filename}\n'.encode()
            name = 'example' + suffix
            base = bundle.NIGHTLY[target]
            self.urls[f'{base}/{name}.zip'] = archive(name, name.encode())
            crc = binascii.crc32(name.encode())
            self.urls[f'{base}/.index-extended'] = f'2026-01-05 {crc:08x} {name}.zip\n'.encode()
        self.get = stack.enter_context(patch.object(bundle, 'download', side_effect=self.urls.__getitem__))

    def test_update_then_reproduce_offline_with_legacy_release_name(self):
        bundle.update()
        self.get.reset_mock()
        for target, suffix in bundle.SUFFIX.items():
            dest = self.out.with_name(target)
            bundle.fetch(target, dest)
            self.assertEqual({f.name: f.read_bytes() for f in dest.iterdir()},
                             {n + suffix: (n + suffix).encode() for n in ('retroflux_pico', 'example')})
            with self.assertRaises(FileExistsError):
                bundle.fetch(target, dest)
        self.get.assert_not_called()

    def test_cold_build_uses_tagged_assets_without_release_discovery(self):
        bundle.update()
        for path in bundle.CACHE.glob('*.zip'):
            path.unlink()
        self.get.reset_mock()
        bundle.fetch('android-arm64', self.out)
        urls = {call.args[0] for call in self.get.call_args_list}
        self.assertEqual(urls, {
            'https://github.com/nchapman/retroflux-p8/releases/download/v0.1.1/retroflux-pico-0.1.1-android-arm64.zip',
            bundle.NIGHTLY['android-arm64'] + '/example_libretro_android.so.zip',
        })

    def test_md_keeps_the_published_genesis_names_only_for_v0_3_0(self):
        release = 'https://github.com/nchapman/retroflux-md/releases/download/'
        for version, repo, name in [('v0.3.0', 'retroflux-genesis', 'retroflux_genesis'),
                                    ('v0.4.0', 'retroflux-md', 'retroflux_md')]:
            asset = bundle.Asset('macos-arm64', 'retroflux_md', version)
            self.assertEqual(asset.name, name + '_libretro.dylib')
            with patch.object(bundle, 'OWN', ('retroflux_md',)):
                url = asset.url
            self.assertEqual(url, f'{release}{version}/{repo}-{version[1:]}-macos-arm64.zip')

    def test_bad_release_or_nightly_rollover_preserves_lock(self):
        bundle.LOCK.write_text('previous')
        for url, value, message in [
            (self.sums, b'0' * 64 + self.urls[self.sums][64:], 'SHA-256 mismatch'),
            (bundle.NIGHTLY['macos-arm64'] + '/example_libretro.dylib.zip',
             archive('example_libretro.dylib', b'changed'), 'CRC mismatch'),
        ]:
            with patch.dict(self.urls, {url: value}), self.assertRaisesRegex(ValueError, message):
                bundle.update()
            self.assertEqual(bundle.LOCK.read_text(), 'previous')

    def test_changed_cache_or_download_never_stages_partial_output(self):
        bundle.update()
        pin = bundle.read_lock(bundle.LOCK.read_text())[0]
        pin.cache.write_bytes(b'corrupt')
        with self.assertRaisesRegex(ValueError, 'SHA-256 mismatch'):
            bundle.fetch(pin.target, self.out)
        self.assertFalse(self.out.exists())
        pin.cache.unlink()
        self.urls[pin.url] = b'changed'
        with self.assertRaisesRegex(ValueError, 'SHA-256 mismatch'):
            bundle.fetch(pin.target, self.out)
        self.assertFalse(self.out.exists())
        self.assertFalse(pin.cache.exists())

    def test_mirror_by_archive_digest_and_independent_library_check(self):
        bundle.update()
        text = bundle.LOCK.read_text()
        pin = bundle.read_lock(text)[0]
        self.urls['https://mirror.invalid/' + pin.cache.name] = pin.cache.read_bytes()
        pin.cache.unlink()
        os.environ['RETROFLUX_BUNDLED_MIRROR'] = 'https://mirror.invalid/'
        bundle.LOCK.write_text(text.replace(pin.lib_sha, '0' * 64))
        with self.assertRaisesRegex(ValueError, 'SHA-256 mismatch'):
            bundle.fetch(pin.target, self.out)
        self.assertFalse(self.out.exists())
        bundle.LOCK.write_text(text)
        bundle.fetch(pin.target, self.out)
        self.assertEqual((self.out / pin.name).read_bytes(), pin.name.encode())

    def test_wrong_zip_member_rejected(self):
        with self.assertRaisesRegex(ValueError, 'expected exactly one'):
            bundle.library(archive('other', b'wrong'), 'example_libretro.dylib')


if __name__ == '__main__':
    unittest.main()
