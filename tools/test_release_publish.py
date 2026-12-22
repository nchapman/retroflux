import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

from release_publish import missing_assets, release_notes, verify


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        self.sha = 'a' * 40
        self.args = self.folder, 'retroflux-nes', 'v0.2.0', self.sha
        (self.folder / 'retroflux-nes-0.2.0-source-vendored.tar.gz').write_bytes(b'source')
        for target in ('linux-x86_64', 'macos-arm64', 'windows-x86_64', 'android-arm64'):
            with zipfile.ZipFile(self.folder / f'retroflux-nes-0.2.0-{target}.zip', 'w') as out:
                out.writestr('REVISION', self.sha + '\n')

    def test_pico_standalone_asset_set(self):
        for path in self.folder.iterdir():
            path.rename(path.with_name(path.name.replace('nes-0.2.0', 'pico-0.1.0')))
        source, hashes = verify(self.folder, 'retroflux-pico', 'v0.1.0', self.sha)
        self.assertEqual(source, 'retroflux-pico-0.1.0-source-vendored.tar.gz')
        self.assertEqual(len(hashes), 6)

    def test_complete_set_binds_each_build_to_one_commit(self):
        with self.assertRaisesRegex(ValueError, 'wrong commit'):
            verify(*self.args[:-1], 'b' * 40)
        source, hashes = verify(*self.args)
        self.assertEqual(len(hashes), 6)
        self.assertIn(source, (self.folder / 'SHA256SUMS').read_text())
        self.assertEqual(verify(*self.args), (source, hashes))
        (self.folder / source).write_bytes(b'different')
        with self.assertRaisesRegex(ValueError, 'changed'):
            verify(*self.args)

    def test_interrupted_manifest_write_does_not_poison_retry(self):
        write = Path.write_bytes

        def interrupt(path, data):
            write(path, data[:4])
            raise OSError('full disk')

        with patch.object(Path, 'write_bytes', interrupt), self.assertRaises(OSError):
            verify(*self.args)
        self.assertFalse((self.folder / 'SHA256SUMS').exists())
        verify(*self.args)

    def test_core_requires_android_and_rejects_unexpected_files(self):
        next(self.folder.glob('*android*.zip')).rename(self.folder / 'unrelated.zip')
        with self.assertRaisesRegex(ValueError, 'missing artifacts'):
            verify(*self.args)

    def test_only_resume_identical_assets(self):
        hashes = {'core.zip': 'abc', 'SHA256SUMS': 'xyz'}
        asset = dict(name='core.zip', state='uploaded', digest='sha256:abc')
        self.assertEqual(missing_assets(hashes, [asset]), ['SHA256SUMS'])
        for change in [dict(state='starter'), dict(digest='sha256:def')]:
            with self.assertRaisesRegex(ValueError, 'refusing to overwrite'):
                missing_assets(hashes, [asset | change])

    def test_preserve_release_notes_and_highlight_noncommercial_terms_once(self):
        body = 'Preview\n\nSource release only. [Build instructions](url).'
        notes = release_notes('retroflux-genesis', body)
        self.assertNotIn('Source release only', notes)
        self.assertIn('Preview', notes)
        self.assertIn('[Build instructions](url)', notes)
        self.assertIn('Non-commercial use only', notes)
        self.assertEqual(notes.strip(), release_notes('retroflux-genesis', notes))


if __name__ == '__main__':
    unittest.main()
