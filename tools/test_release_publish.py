import hashlib
import json
import os
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

from release_publish import missing_assets, publish, release_notes, verify


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        self.sha = 'a' * 40
        self.args = self.folder, 'retroflux-nes', 'v0.2.0', self.sha
        (self.folder / 'retroflux-nes-0.2.0-source-vendored.tar.gz').write_bytes(b'source')
        for target in ('linux-x86_64', 'linux-armv7', 'macos-arm64', 'windows-x86_64', 'android-arm64'):
            with zipfile.ZipFile(self.folder / f'retroflux-nes-0.2.0-{target}.zip', 'w') as out:
                out.writestr('REVISION', self.sha + '\n')

    def test_create_draft_uses_remote_tag_notes_not_recipe_checkout(self):
        repo = "nchapman/retroflux-nes"
        tag_sha = "b" * 40
        notes = "NES release\n\nA second paragraph."
        drafts = []

        def gh(command, **kwargs):
            if command[1:3] == ["api", "--paginate"]:
                return ""
            if command[1:3] == ["api", f"repos/{repo}/commits/v0.2.0"]:
                return self.sha
            if command[1:3] == ["api", f"repos/{repo}/git/ref/tags/v0.2.0"]:
                return json.dumps({"object": {"type": "tag", "sha": tag_sha}})
            if command[1:3] == ["api", f"repos/{repo}/git/tags/{tag_sha}"]:
                return json.dumps({"message": notes})
            if command[1:3] == ["release", "create"]:
                self.assertNotIn("--notes-from-tag", command)
                self.assertIn("--draft", command)
                self.assertIn(repo, command)
                self.assertIn("--notes-file", command)
                drafts.append(kwargs["input"])
                return ""
            if command[1:3] == ["release", "view"]:
                raise InterruptedError("stop after draft creation")
            self.fail(command)

        with patch.dict(os.environ, GITHUB_REPOSITORY=repo), patch("subprocess.check_output", gh):
            with self.assertRaises(InterruptedError):
                publish(*self.args, *verify(*self.args))
        self.assertEqual(drafts, [notes])

    def test_p8_standalone_asset_set(self):
        for path in self.folder.iterdir():
            path.rename(path.with_name(path.name.replace('nes-0.2.0', 'p8-0.1.0')))
        source, hashes = verify(self.folder, 'retroflux-p8', 'v0.1.0', self.sha)
        self.assertEqual(source, 'retroflux-p8-0.1.0-source-vendored.tar.gz')
        self.assertEqual(len(hashes), 7)

    def test_independent_dc_and_ng_assets_and_terms(self):
        for product in ("retroflux-dc", "retroflux-ng"):
            folder = self.folder / product
            folder.mkdir()
            for path in self.folder.glob("retroflux-nes-*"):
                (folder / path.name.replace("retroflux-nes-0.2.0", product + "-0.1.0")).write_bytes(path.read_bytes())
            source, hashes = verify(folder, product, "v0.1.0", self.sha)
            self.assertEqual(source, product + "-0.1.0-source-vendored.tar.gz")
            self.assertEqual(len(hashes), 7)
        notes = release_notes("retroflux-ng", "Preview")
        for term in ("Non-commercial use only", "LICENSE-FBNeo", "LICENSE-Genesis-Plus-GX.txt",
                     "complete corresponding source", "donation"):
            self.assertIn(term, notes)

    def test_complete_set_binds_each_build_to_one_commit(self):
        with self.assertRaisesRegex(ValueError, 'wrong commit'):
            verify(*self.args[:-1], 'b' * 40)
        source, hashes = verify(*self.args)
        self.assertEqual(len(hashes), 7)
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

    def test_core_requires_arm_linux_but_frontend_is_desktop_only(self):
        next(self.folder.glob('*linux-armv7.zip')).unlink()
        with self.assertRaisesRegex(ValueError, 'missing artifacts'):
            verify(*self.args)
        next(self.folder.glob('*android*.zip')).unlink()
        for path in self.folder.iterdir():
            path.rename(path.with_name(path.name.replace('retroflux-nes-', 'retroflux-')))
        _, hashes = verify(self.folder, 'retroflux', 'v0.2.0', self.sha)
        self.assertEqual(len(hashes), 5)

    def test_android_release_requires_apk_and_matching_sidecar_in_manifest(self):
        next(self.folder.glob('*linux-armv7.zip')).unlink()
        next(self.folder.glob('*android*.zip')).unlink()
        for path in self.folder.iterdir():
            path.rename(path.with_name(path.name.replace('retroflux-nes-0.2.0', 'retroflux-0.3.0')))
        identity = self.folder, 'retroflux', 'v0.3.0', self.sha
        apk = self.folder / 'Retroflux-0.3.0-arm64-v8a.apk'
        apk.write_bytes(b'signed bytes')
        with self.assertRaisesRegex(ValueError, 'missing artifacts'):
            verify(*identity, android=True)
        sidecar = apk.with_suffix('.apk.sha256')
        sidecar.write_bytes(b'wrong')
        with self.assertRaisesRegex(ValueError, 'incorrect APK checksum'):
            verify(*identity, android=True)
        digest = hashlib.sha256(apk.read_bytes()).hexdigest()
        sidecar.write_text(f'{digest}  {apk.name}\n', encoding='ascii', newline='\n')
        _, hashes = verify(*identity, android=True)
        self.assertEqual(hashes[apk.name], digest)
        self.assertIn(sidecar.name, hashes)
        self.assertIn(apk.name, (self.folder / 'SHA256SUMS').read_text())
        notes = release_notes('retroflux', 'Preview', android=True)
        self.assertIn('Obtainium', notes)
        self.assertEqual(notes.strip(), release_notes('retroflux', notes, android=True))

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
        notes = release_notes('retroflux-md', body)
        self.assertNotIn('Source release only', notes)
        self.assertIn('Preview', notes)
        self.assertIn('[Build instructions](url)', notes)
        self.assertIn('Non-commercial use only', notes)
        self.assertIn('Linux ARM 32-bit (linux-armv7)', notes)
        self.assertEqual(notes.strip(), release_notes('retroflux-md', notes))


if __name__ == '__main__':
    unittest.main()
