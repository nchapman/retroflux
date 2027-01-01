"""Offline catalog queries and the boundary between discovery and packaging."""

import json
from pathlib import Path
import tempfile
import unittest

from core_catalog import CATALOG, Catalog


class CatalogTests(unittest.TestCase):
    def setUp(self):
        self.catalog = Catalog.load()

    def test_only_listed_targets_have_downloads(self):
        listings = dict(self.catalog.listing())
        self.assertEqual(listings['sameboy']['downloads']['android-arm64'],
                         'https://buildbot.libretro.com/nightly/android/latest/arm64-v8a/'
                         'sameboy_libretro_android.so.zip')
        self.assertEqual(listings['azahar']['downloads']['android-arm64'],
                         'https://buildbot.libretro.com/nightly/android/latest/arm64-v8a/'
                         'azahar_libretro.so.zip')
        self.assertEqual(listings['DoubleCherryGB']['downloads']['windows-x86_64'],
                         'https://buildbot.libretro.com/nightly/windows/x86_64/latest/'
                         'DoubleCherryGB_libretro.dll.zip')
        self.assertEqual(listings['beetle_saturn']['downloads'], {})
        self.assertNotIn('beetle_saturn', dict(self.catalog.listing('android-arm64')))
        with self.assertRaisesRegex(ValueError, 'no download'):
            self.catalog.url('beetle_saturn', 'android-arm64')

    def test_defaults_exclude_optional_releases_and_sdk_has_no_download(self):
        defaults = dict(self.catalog.listing(defaults=True))
        self.assertEqual(defaults['retroflux_pulse']['downloads'], {})
        self.assertEqual(defaults['fbneo']['license'], 'Non-commercial')
        self.assertNotIn('sameboy', defaults)
        self.assertNotIn('retroflux_ng', defaults)
        self.assertNotIn('flycast', defaults)
        self.assertIn('retroflux_dc', defaults)
        android = dict(self.catalog.listing('android-arm64', defaults=True))
        self.assertEqual(set(android), set(self.catalog.defaults()))
        self.assertEqual(list(android['retroflux_md']['downloads']), ['android-arm64'])
        self.assertIn('flycast', dict(self.catalog.listing('android-arm64')))

    def test_rejects_duplicate_keys_before_selecting_defaults(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'catalog.json'
            path.write_text('{"cores": {}, "cores": {}}')
            with self.assertRaisesRegex(ValueError, 'duplicate catalog key'):
                Catalog.load(path)

    def test_only_github_releases_can_override_library_ids(self):
        data = json.loads(CATALOG.read_text(encoding='utf-8'))
        data['cores']['stella']['asset_ids'] = {'2026-12-28': '../unexpected'}
        with self.assertRaisesRegex(ValueError, 'asset_ids'):
            Catalog(data)

    def test_rejects_malformed_maps(self):
        for key in ('targets', 'cores', 'asset_ids', 'archives'):
            data = json.loads(CATALOG.read_text(encoding='utf-8'))
            if key in data:
                data[key] = []
            else:
                core = 'retroflux_p8' if key == 'asset_ids' else 'azahar'
                data['cores'][core][key] = []
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, key):
                Catalog(data)

    def test_rejects_unsafe_or_unavailable_defaults(self):
        for change in [dict(default='false'), dict(targets=['android-arm64']),
                       dict(targets=['unknown']), dict(license=''), dict(repository=None),
                       dict(archives={'android-arm64': '../other.zip'}), dict(provider='github')]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                data = json.loads(CATALOG.read_text(encoding='utf-8'))
                data['cores']['stella'].update(change)
                Catalog(data)


if __name__ == '__main__':
    unittest.main()
