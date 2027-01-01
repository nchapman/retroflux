"""Offline tests for Android update identity and release naming."""

from pathlib import Path
from types import SimpleNamespace
import tempfile
import unittest
from unittest.mock import patch

import release_android as release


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
