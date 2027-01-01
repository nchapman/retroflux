"""Offline consistency checks for the in-app credits and locked native code."""

import json
import unittest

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
        for pin in bundle.read_lock(bundle.LOCK.read_text()):
            if bundle.is_release(pin.core):
                expected.add(pin.core)
                project = projects[pin.core]
                self.assertEqual(project['tag'], pin.version, pin.core)
                self.assertRegex(project['revision'], r'^[0-9a-f]{40}$')
                self.assertIn('LICENSE', project['files'])
            else:
                path = core_notices.OUTPUT.with_name(pin.core + '.txt')
                text = path.read_text(encoding='utf-8')
                self.assertIn(pin.version, text, pin.core)
                self.assertIn(catalog.cores[pin.core]['repository'], text, pin.core)
                self.assertIn('copyright', text.lower(), pin.core)
        self.assertEqual(set(projects), expected)
        for entry in [*projects.values(), *index['vendors'].values()]:
            self.assertTrue(entry['files'])
            for i in entry['files'].values():
                self.assertTrue(index['texts'][i].strip())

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
