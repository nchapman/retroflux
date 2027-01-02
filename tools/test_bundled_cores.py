"""Exercise the Retroflux DB contract with tiny, inert libraries. No network."""

from contextlib import ExitStack, redirect_stdout
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import bundled_cores as bundle
from core_catalog import Catalog


SUFFIX = {'android-arm64': '_libretro_android.so', 'macos-arm64': '_libretro.dylib'}
BASE = 'https://db.retroflux.io'
DATE = '2027-01-01'


class LockTests(unittest.TestCase):
    def test_checked_in_lock_covers_both_targets(self):
        pins = bundle.read_lock(bundle.LOCK.read_text())
        for target in SUFFIX:
            names = {p.name for p in pins if p.target == target}
            self.assertEqual(len(names), len(bundle.catalog().defaults(target)))

    def test_rejects_incomplete_duplicate_unknown_or_invalid_pins(self):
        text = bundle.LOCK.read_text()
        row = text.splitlines()[1]
        for replacement in ('', row + '\n' + row, 'unknown ' + row.split(' ', 1)[1], row[:-1]):
            with self.subTest(replacement=replacement), self.assertRaises(ValueError):
                bundle.read_lock(text.replace(row + '\n', replacement + '\n' if replacement else ''))


class SnapshotTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(redirect_stdout(io.StringIO()))
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        catalog = bundle.catalog()
        entries = {k: catalog.cores[k].copy() for k in ('stella', 'retroflux_md', 'sameboy')}
        fixture = Catalog({'targets': catalog.targets, 'cores': entries})
        stack.enter_context(patch.multiple(bundle, LOCK=root / 'lock', CACHE=root / 'cache',
                                           catalog=lambda: fixture))
        self.out = root / 'out'
        self.index = dict(schema=1, date=DATE, targets={})
        self.urls = {f'{BASE}/v1/cores/latest': self.index}
        self.manifests = {}
        for target, suffix in SUFFIX.items():
            cores = {}
            for core in entries:
                name = core + suffix
                data = name.encode()
                frame = subprocess.check_output(['zstd', '-qc'], input=data)
                digest = bundle.digest(frame)
                path = f'/cores/{digest}.zst'
                self.urls[BASE + path] = frame
                entry = dict(filename=name, build_date=DATE, sha256=digest, url=path,
                             library_sha256=bundle.digest(data), download_size=len(frame),
                             installed_size=len(data), name=core, authors=[], source=None, license=None)
                if core == 'retroflux_md':
                    entry['github'] = dict(repository='nchapman/retroflux-md', tag='v0.3.0',
                                           asset=f'retroflux-genesis-0.3.0-{target}.zip',
                                           member='retroflux_genesis' + suffix, sha256='1' * 64)
                cores[core] = entry
            summary = dict(snapshot=bundle.digest(target.encode()), core_count=len(cores),
                           download_size=sum(x['download_size'] for x in cores.values()),
                           installed_size=sum(x['installed_size'] for x in cores.values()))
            self.index['targets'][target] = summary
            manifest = dict(schema=2, target=target, cores=cores, **summary)
            self.manifests[target] = manifest
        self.publish()
        self.get = stack.enter_context(patch.object(bundle, 'download', side_effect=self.download))

    def publish(self):
        # Same ordered tuples as retroflux-db capture_target and refresh.
        def identity(value):
            return bundle.digest(json.dumps(value, separators=(',', ':')).encode())

        for target, manifest in self.manifests.items():
            files = []
            for key, entry in sorted(manifest['cores'].items()):
                binary = [entry['filename'], entry['library_sha256'], entry['sha256'], entry.get('github')]
                credits = {k: entry[k] for k in ('name', 'authors', 'source', 'license')}
                files.append([key, binary, credits])
            summary = self.index['targets'][target]
            manifest['snapshot'] = summary['snapshot'] = identity([2, target, files])
        self.snapshot = self.index['snapshot'] = identity([1, self.index['targets']])
        self.urls[f'{BASE}/v1/cores/{self.snapshot}'] = self.index
        for target, manifest in self.manifests.items():
            self.urls[f'{BASE}/v1/cores/{self.snapshot}/{target}'] = manifest

    def download(self, url, *args):
        data = self.urls[url]
        return data if isinstance(data, bytes) else json.dumps(data).encode()

    def test_update_pins_only_explicit_app_targets(self):
        bundle.catalog().cores['stella']['app_targets'] = ['android-arm64']
        bundle.update(self.snapshot)
        pins = bundle.read_lock(bundle.LOCK.read_text())
        self.assertEqual([p.target for p in pins if p.core == 'stella'], ['android-arm64'])
        excluded = self.manifests['macos-arm64']['cores']['stella']['url']
        self.assertNotIn(BASE + excluded, [call.args[0] for call in self.get.call_args_list])

    def test_one_global_pin_then_build_offline_with_canonical_names(self):
        preview = bundle.resolve('latest')
        self.assertFalse(bundle.LOCK.exists())
        bundle.update(self.snapshot)
        self.assertEqual(bundle.LOCK.read_text(), preview)
        self.assertEqual(sum(c.args[0].endswith('/latest') for c in self.get.call_args_list), 1)
        text = bundle.LOCK.read_text()
        self.assertIn(self.snapshot, text)
        self.assertNotIn('sameboy', text)
        self.assertEqual(len(bundle.read_lock(text)), 4)
        self.get.reset_mock()
        for target, suffix in SUFFIX.items():
            dest = self.out.with_name(target)
            bundle.fetch(target, dest)
            self.assertEqual({f.name: f.read_bytes() for f in dest.iterdir()},
                             {n + suffix: (n + suffix).encode() for n in ('stella', 'retroflux_md')})
            with self.assertRaises(FileExistsError):
                bundle.fetch(target, dest)
        self.get.assert_not_called()

    def test_cold_build_requests_only_locked_target_blobs(self):
        self.urls[f'{BASE}/v1/cores/{DATE}'] = self.index
        self.assertIn(self.snapshot, bundle.resolve(DATE))
        bundle.update(self.snapshot)
        for path in bundle.CACHE.glob('*.zst'):
            path.unlink()
        self.get.reset_mock()
        bundle.fetch('android-arm64', self.out)
        cores = self.manifests['android-arm64']['cores']
        self.assertEqual({c.args[0] for c in self.get.call_args_list},
                         {BASE + cores[k]['url'] for k in ('stella', 'retroflux_md')})

    def test_changing_defaults_requires_new_pins_before_fetch(self):
        bundle.update(self.snapshot)
        self.get.reset_mock()
        bundle.catalog().cores['sameboy']['default'] = True
        with self.assertRaisesRegex(ValueError, 'missing pins.*sameboy'):
            bundle.fetch('android-arm64', self.out)
        self.get.assert_not_called()
        self.assertFalse(self.out.exists())

    def test_rejects_crossed_snapshots_and_untrusted_metadata_before_downloading(self):
        manifest = self.manifests['macos-arm64']
        cores = manifest['cores']
        bundle.LOCK.write_text('previous')
        for item, changes in [
            (manifest, dict(schema=99)), (manifest, dict(target='android-arm64')),
            (manifest, dict(snapshot='b' * 64)), (manifest, dict(cores={'stella': cores['stella']})),
            (cores['stella'], dict(filename='../bad')), (cores['stella'], dict(sha256='../bad')),
            (cores['stella'], dict(url='https://example.com/file.zst')),
            (cores['stella'], dict(download_size=True)), (cores['stella'], dict(installed_size=1 << 40)),
            (cores['retroflux_md']['github'], dict(member='wrong')),
            (cores['retroflux_md']['github'], dict(repository='unexpected/retroflux-md')),
        ]:
            with self.subTest(changes=changes), patch.dict(item, changes), self.assertRaises(ValueError):
                bundle.update(self.snapshot)
        self.assertFalse(any('/cores/' in c.args[0] and c.args[0].endswith('.zst')
                             for c in self.get.call_args_list))
        self.assertEqual(bundle.LOCK.read_text(), 'previous')

    def test_explicit_selector_must_match_response(self):
        for selector in ['2026-12-29', '9' * 64]:
            self.urls[f'{BASE}/v1/cores/{selector}'] = self.index
            with self.assertRaises(ValueError):
                bundle.resolve(selector)
        self.get.reset_mock()
        with self.assertRaises(ValueError):
            bundle.resolve('../latest')
        for selector in ['latest', DATE]:
            with self.assertRaises(ValueError):
                bundle.update(selector)
        self.get.assert_not_called()

    def test_changed_cache_or_download_never_stages_partial_output(self):
        bundle.update(self.snapshot)
        pin = bundle.read_lock(bundle.LOCK.read_text())[0]
        data = pin.cache.read_bytes()
        pin.cache.write_bytes(b'corrupt')
        with self.assertRaises(ValueError):
            bundle.fetch(pin.target, self.out)
        self.assertFalse(self.out.exists())
        pin.cache.unlink()
        self.urls[pin.url] = bytes(len(data))
        with self.assertRaisesRegex(ValueError, 'SHA-256 mismatch'):
            bundle.fetch(pin.target, self.out)
        self.assertFalse(self.out.exists())
        self.assertFalse(pin.cache.exists())

    def test_bad_frame_never_enters_the_cache_even_with_matching_download_hash(self):
        entry = self.manifests['android-arm64']['cores']['stella']
        frame = bytes(entry['download_size'])
        sha = bundle.digest(frame)
        entry.update(sha256=sha, url=f'/cores/{sha}.zst')
        self.urls[BASE + entry['url']] = frame
        self.publish()
        with self.assertRaises(ValueError):
            bundle.update(self.snapshot)
        self.assertFalse(bundle.LOCK.exists())
        self.assertFalse((bundle.CACHE / f'{sha}.zst').exists())

    def test_snapshot_rejects_substituted_hashes_before_downloading(self):
        entry = self.manifests['macos-arm64']['cores']['stella']
        entry['library_sha256'] = '0' * 64
        with self.assertRaisesRegex(ValueError, 'manifest'):
            bundle.update(self.snapshot)
        approved = self.snapshot
        self.publish()
        self.index['snapshot'] = approved
        with self.assertRaisesRegex(ValueError, 'collection'):
            bundle.update(approved)
        self.assertFalse(bundle.LOCK.exists())
        self.assertFalse(bundle.CACHE.exists())

    def test_id_lookup_and_offline_lock_validation(self):
        self.urls[f'{BASE}/v1/cores/{self.snapshot}'] = dict(self.index)
        del self.urls[f'{BASE}/v1/cores/{self.snapshot}']['date']
        bundle.update(self.snapshot)
        text = bundle.LOCK.read_text()
        pin = bundle.read_lock(text)[0]
        for old, bad in [(self.snapshot, 'latest'), (pin.sha, '../escape'), (pin.lib_sha, 'f' * 63),
                         (pin.row(), pin.row() + ' extra'), (pin.row(), pin.row() + '\n' + pin.row())]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                bundle.read_lock(text.replace(old, bad))

    def test_bad_library_or_size_never_replaces_previous_lock(self):
        bundle.LOCK.write_text('previous')
        entry = self.manifests['android-arm64']['cores']['stella']
        for changes in [dict(library_sha256='0' * 64), dict(installed_size=1),
                        dict(installed_size=100), dict(download_size=1)]:
            with self.subTest(changes=changes), patch.dict(entry, changes), self.assertRaises(ValueError):
                self.publish()
                bundle.update(self.snapshot)
            self.assertEqual(bundle.LOCK.read_text(), 'previous')


if __name__ == '__main__':
    unittest.main()
