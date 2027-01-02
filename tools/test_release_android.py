"""Offline tests for Android update identity and release naming."""

import json
from pathlib import Path
import zipfile
from types import SimpleNamespace
import tempfile
import unittest
from unittest.mock import patch

import release_android as release
from release_android_ci import fetch_previous, previous_tag
from test_package_core import elf


class AndroidRelease(unittest.TestCase):
    def test_version_order_survives_minor_and_major_rollover(self):
        tags = ['v0.3.0', 'v0.3.1', 'v0.3.999', 'v0.4.0', 'v0.999.999', 'v1.0.0']
        codes = list(map(release.version_code, tags))
        self.assertEqual(codes, [3000, 3001, 3999, 4000, 999999, 1000000])

    def test_rejects_ambiguous_tags_and_out_of_range_components(self):
        for tag in ['0.3.0', 'v0.03.0', 'v0.3.0-rc', 'v0.0.3', 'v0.1.1000', 'v0.1000.0', '']:
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release.version_code(tag)

    def test_apk_identity_includes_certificate_package_and_abi(self):
        signer = 'Signer #1 certificate SHA-256 digest: ' + 'ab' * 32 + '\n'
        info = ("package: name='org.retroflux.handheld' versionCode='3000' versionName='0.3.0'\n"
                "native-code: 'arm64-v8a'\n")
        cert = release.fingerprint(':'.join(['AB'] * 32))
        with patch('subprocess.check_output', side_effect=[signer, info]):
            self.assertEqual(release.inspect_apk('app.apk', cert), ('0.3.0', 3000))
        for signature, metadata in [
            (signer + signer, info), (signer.replace('ab', 'cd'), info),
            (signer + 'Signer #1 certificate DN: CN=Retroflux Local Development', info),
            (signer, info.replace('handheld', 'other')), (signer, info.replace('arm64-v8a', 'x86')),
        ]:
            with patch('subprocess.check_output', side_effect=[signature, metadata]), self.assertRaises(ValueError):
                release.inspect_apk('app.apk', cert)

    def test_upgrade_baseline_uses_highest_stable_apk_not_the_latest_desktop_tag(self):
        def published(tag, **flags):
            return dict({'tag_name': tag, 'draft': False, 'prerelease': False,
                         'assets': [{'name': f'Retroflux-{tag[1:]}-arm64-v8a.apk'}]}, **flags)

        releases = [published('v0.2.0', assets=[{'name': 'desktop.zip'}]),
                    published('v0.5.0', draft=True), published('v0.6.0', prerelease=True)]
        self.assertIsNone(previous_tag('v0.3.0', releases))
        releases.extend([published('v0.3.2'), published('v0.3.0'), published('v0.4.0')])
        self.assertEqual(previous_tag('v0.4.0', releases), 'v0.3.2')
        with self.assertRaisesRegex(ValueError, 'newer Android release'):
            previous_tag('v0.3.1', releases)
        with self.assertRaisesRegex(ValueError, 'unexpected APK'):
            previous_tag('v0.5.0', [published('v0.4.0', assets=[{'name': 'other.apk'}])])

    def test_misaligned_download_never_reaches_signer(self):
        with tempfile.TemporaryDirectory() as directory:
            key = Path(directory) / 'key.p12'
            key.touch()
            apk = Path(directory) / 'unsigned.apk'
            with zipfile.ZipFile(apk, 'w') as archive:
                archive.writestr('lib/arm64-v8a/libretroflux_android.so', elf(183, 0x4000))
                archive.writestr('lib/arm64-v8a/libretroflux_pulse_libretro.so', elf(183, 0x1000))
            args = SimpleNamespace(tag='v0.3.0', keystore=key, alias='test', certificate='ab' * 32,
                                   previous=None, unsigned_apk=apk)
            info = ("package: name='org.retroflux.handheld' versionCode='3000' versionName='0.3.0'\n"
                    "native-code: 'arm64-v8a'\n")
            with patch.object(release, 'OUTPUT', Path(directory)), patch('subprocess.run') as run:
                with patch('subprocess.check_output', return_value=info), self.assertRaisesRegex(
                        ValueError, '16 KB pages'):
                    release.build(args)
                self.assertNotIn('apksigner', [call.args[0][0] for call in run.call_args_list])

    def test_previous_apk_on_later_page_must_match_tag(self):
        history = [[], [dict(tag_name='v0.3.0', draft=False, prerelease=False,
                             assets=[dict(name='Retroflux-0.3.0-arm64-v8a.apk')])]]
        info = ("package: name='org.retroflux.handheld' versionCode='3001' versionName='0.3.1'\n"
                "native-code: 'arm64-v8a'\n")
        def download(command, **kwargs):
            self.assertIn('v0.3.0', command)
            Path(command[command.index('--output') + 1]).write_bytes(b'wrong version')

        with tempfile.TemporaryDirectory() as directory, \
                patch('subprocess.check_output', side_effect=[json.dumps(history), info]), \
                patch('subprocess.run', download):
            output = Path(directory) / 'previous.apk'
            with self.assertRaisesRegex(ValueError, 'previous release tag'):
                fetch_previous('v0.4.0', output)
            self.assertFalse(output.exists())

    def test_mismatched_build_artifact_never_reaches_signer(self):
        info = ("package: name='org.retroflux.handheld' versionCode='3001' versionName='0.3.1'\n"
                "native-code: 'arm64-v8a'\n")
        with tempfile.TemporaryDirectory() as directory:
            key = Path(directory) / 'test.p12'
            key.touch()
            args = SimpleNamespace(tag='v0.4.0', keystore=key, alias='test', certificate='ab' * 32,
                                   previous=None, unsigned_apk='unsigned.apk')
            with patch.object(release, 'OUTPUT', Path(directory)), patch('subprocess.run') as run:
                with patch('subprocess.check_output', return_value=info), self.assertRaisesRegex(
                        ValueError, 'unsigned APK version'):
                    release.build(args)
                run.assert_not_called()

    def test_downgrade_fails_before_build_or_signing(self):
        with tempfile.TemporaryDirectory() as directory:
            key = Path(directory) / 'test.p12'
            key.touch()
            args = SimpleNamespace(tag='v0.3.1', keystore=key, alias='test',
                                   certificate='ab' * 32, previous='old.apk')
            signer = 'Signer #1 certificate SHA-256 digest: ' + args.certificate + '\n'
            with patch('subprocess.run') as run:
                for name, code in [('0.3.1', 3001), ('0.4.0', 4000), ('0.2.0', 123)]:
                    info = (f"package: name='org.retroflux.handheld' versionCode='{code}' versionName='{name}'\n"
                            "native-code: 'arm64-v8a'\n")
                    with patch('subprocess.check_output', side_effect=[signer, info]), self.assertRaises(ValueError):
                        release.build(args)
                run.assert_not_called()
