"""Offline consistency checks for the in-app credits and locked native code."""

from dataclasses import replace
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import bundled_cores as bundle
import core_notices


class Credits(unittest.TestCase):
    def test_offline_notices_match_the_default_pins(self):
        index = json.loads(core_notices.OUTPUT.read_text(encoding='utf-8'))
        catalog = bundle.catalog()
        for name, entry in catalog.cores.items():
            if entry['default']:
                for field in ('title', 'authors', 'repository'):
                    self.assertTrue(entry[field].strip(), (name, field))
        projects = index['projects']
        expected = set()
        versions = {}
        for pin in bundle.read_lock(bundle.LOCK.read_text()):
            versions.setdefault(pin.core, {})[pin.target] = pin.version
            if bundle.is_release(pin.core):
                expected.add(pin.core)
                project = projects[pin.core]
                self.assertEqual(project['tag'], pin.version, pin.core)
                self.assertRegex(project['revision'], r'^[0-9a-f]{40}$')
                self.assertIn('LICENSE', project['files'])
            else:
                path = core_notices.OUTPUT.with_name(pin.core + '.txt')
                text = path.read_text(encoding='utf-8')
                self.assertNotIn('Bundled ARM64 nightlies:', text, pin.core)
                self.assertIn(catalog.cores[pin.core]['repository'], text, pin.core)
                self.assertIn('copyright', text.lower(), pin.core)
        self.assertEqual(index['versions'], versions)
        self.assertEqual(set(projects), expected)
        for entry in [*projects.values(), *index['vendors'].values()]:
            self.assertTrue(entry['files'])
            for i in entry['files'].values():
                self.assertTrue(index['texts'][i].strip())

    def test_release_notices_match_the_original_zip_and_installed_core(self):
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, 'w') as z:
            z.writestr('REVISION', 'a' * 40)
            z.writestr('LICENSE', 'terms')
            z.writestr('retroflux_genesis_libretro.dylib', b'library')
        data = archive.getvalue()
        pin = bundle.Pin('macos-arm64', 'retroflux_md', 'v0.3.0', 'b' * 64,
                         bundle.digest(b'library'), 10, 7, bundle.digest(data))
        with tempfile.TemporaryDirectory() as tmp, patch.object(bundle, 'CACHE', Path(tmp)), \
                patch.object(bundle, 'download', return_value=data) as get:
            self.assertEqual(core_notices.read_release(pin)[2]['LICENSE'], 'terms')
            get.assert_called_once_with('https://github.com/nchapman/retroflux-md/releases/download/'
                                        'v0.3.0/retroflux-genesis-0.3.0-macos-arm64.zip')
            with self.assertRaisesRegex(ValueError, 'SHA-256 mismatch'):
                core_notices.read_release(replace(pin, lib_sha='0' * 64))
            with self.assertRaisesRegex(ValueError, 'SHA-256 mismatch'):
                core_notices.read_release(replace(pin, zip_sha='0' * 64))

    def test_dependency_keeps_different_terms_at_the_same_path(self):
        inventory = 'shared\t1.0\tMIT\tnotices/NOTICE'
        projects = {
            name: {'files': {'notices/DEPENDENCIES.txt': 0, 'notices/NOTICE': i}}
            for i, name in enumerate(['first', 'second'], 1)
        }
        packages = core_notices.dependencies(projects, {'first': {}, 'second': {}}, [inventory, 'one', 'two'])
        self.assertEqual(set(packages['shared']['files'].values()), {1, 2})

    def test_dependency_sharing_another_packages_terms_gets_its_own_notice(self):
        projects = {'project': {'files': {'notices/DEPENDENCIES.txt': 0}}}
        packages = core_notices.dependencies(projects, {
            'project': {'serde': {'LICENSE-APACHE': 1}}
        }, ['shared\t1.0\tApache-2.0\tvendor/serde/LICENSE-APACHE', 'terms'])
        self.assertEqual(packages['shared']['files'], {'LICENSE-APACHE': 1})
