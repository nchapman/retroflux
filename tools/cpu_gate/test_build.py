# SPDX-License-Identifier: MIT
"""Exercise Git archives and offline Cargo patching with tiny local repositories."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from tools.cpu_gate.build import build_pair


def write(path, contents):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(contents, encoding="utf-8")


def commit(root):
    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    subprocess.run(["git", "add", "--force", "."], cwd=root, check=True)
    subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                    "commit", "--no-gpg-sign", "-qm", "fixture"], cwd=root, check=True)
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()


def package(name):
    return f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2024"\n'


class BuildTests(unittest.TestCase):
    def setUp(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.enterContext(patch.dict(os.environ, CARGO_HOME=str(tmp / "cargo")))
        self.base, self.candidate = tmp / "base kit", tmp / "new kit"
        self.guest, self.scratch = tmp / "guest", tmp / "scratch"
        self.scratch.mkdir()
        self.cpu = self.base / "crates/retroflux-cpu"
        macros = self.base / "crates/retroflux-cpu-macros"
        write(self.base / "Cargo.toml", '''[workspace]
members = ["crates/*"]
resolver = "3"
[workspace.dependencies]
retroflux-cpu-macros = { path = "crates/retroflux-cpu-macros" }
''')
        write(self.cpu / "Cargo.toml", package("retroflux-cpu") + '''[features]
record = []
[dependencies]
retroflux-cpu-macros.workspace = true
''')
        write(self.cpu / "src/lib.rs", "pub use retroflux_cpu_macros::VALUE;")
        write(macros / "Cargo.toml", package("retroflux-cpu-macros"))
        write(macros / "src/lib.rs", "pub const VALUE: u8 = 0;")
        compiler = self.base / "crates/retroflux-recompiler"
        write(compiler / "Cargo.toml", package("retroflux-recompiler") + '''[dependencies]
retroflux-cpu = { path = "../retroflux-cpu" }
''')
        write(compiler / "src/lib.rs", "pub use retroflux_cpu::VALUE;")
        pin = commit(self.base)
        write(compiler / "src/lib.rs", 'compile_error!("must use the pinned recompiler");')
        write(macros / "src/lib.rs", "pub const VALUE: u8 = 1;")
        shutil.copytree(self.base / "crates", self.candidate / "crates")
        shutil.copy(self.base / "Cargo.toml", self.candidate)
        write(self.candidate / "crates/retroflux-cpu-macros/src/lib.rs", "pub const VALUE: u8 = 2;")

        write(self.guest / "Cargo.toml", package("guest") + f'''[workspace]
[workspace.dependencies]
retroflux-cpu = {{ git = "{self.base.as_uri()}", rev = "{pin}" }}
[dependencies]
retroflux-cpu.workspace = true
[dev-dependencies]
retroflux-cpu = {{ workspace = true, features = ["record"] }}
''')
        write(self.guest / "src/lib.rs", "pub use retroflux_cpu::VALUE;")
        bench = self.guest / "examples/bench.rs"
        write(bench, 'fn main() { print!("{}", guest::VALUE); }')
        # Seed only the local file:// repository in a private Cargo cache.
        subprocess.run(["cargo", "generate-lockfile", "--quiet"], cwd=self.guest, check=True)
        self.revision = commit(self.guest)
        write(bench, "not Rust")

    def test_workspace_dependency_preserves_flags_and_accepts_toml_formatting(self):
        manifest = self.guest / 'Cargo.toml'
        text = manifest.read_text().replace('retroflux-cpu = { git =',
                                            'retroflux-cpu={default-features=false, git=')
        write(manifest, text)
        write(self.guest / 'examples/bench.rs', 'fn main() { print!("{}", guest::VALUE); }')
        self.revision = commit(self.guest)
        path = self.cpu / 'Cargo.toml'
        write(path, path.read_text().replace('record = []', 'record = []\ndefault = ["record"]'))
        a, b = self.build()
        self.assertEqual([subprocess.check_output([p]) for p in (a, b)], [b'1', b'2'])

    def build(self):
        return build_pair(self.guest, self.revision, self.base, self.candidate, self.scratch)

    def test_same_guest_commit_distinct_toolkits_and_targets(self):
        lock = self.guest / "Cargo.lock"
        original = lock.read_bytes()
        a, b = self.build()
        self.assertNotEqual(a.parent, b.parent)
        self.assertTrue(all(p.is_relative_to(self.scratch) for p in (a, b)))
        self.assertEqual([subprocess.check_output([p]) for p in (a, b)], [b"1", b"2"])
        self.assertEqual(lock.read_bytes(), original)
        self.assertEqual((self.guest / "examples/bench.rs").read_text(), "not Rust")
        for checkout in (self.base, self.candidate, self.guest):
            self.assertFalse((checkout / "target").exists())
        for toolkit in (self.base, self.candidate):
            self.assertFalse((toolkit / "Cargo.lock").exists())

    def test_recompiler_keeps_its_git_pin_but_uses_the_same_local_cpu_as_the_guest(self):
        path = self.guest / 'Cargo.toml'
        cpu = next(line for line in path.read_text().splitlines() if 'git =' in line)
        compiler = cpu.replace('retroflux-cpu', 'retroflux-recompiler')
        write(path, path.read_text().replace(cpu, f'{cpu}\n{compiler}').replace(
            '[dependencies]', '[dependencies]\nretroflux-recompiler.workspace = true'))
        write(self.guest / 'examples/bench.rs',
              'fn main() { print!("{}:{}", guest::VALUE, retroflux_recompiler::VALUE); }')
        subprocess.run(['cargo', 'generate-lockfile', '--quiet', '--offline'], cwd=self.guest, check=True)
        self.revision = commit(self.guest)
        a, b = self.build()
        self.assertEqual([subprocess.check_output([p]) for p in (a, b)], [b'1:1', b'2:2'])

    def test_prerelease_toolkit_replaces_locked_stable_git_version(self):
        for name in ('retroflux-cpu', 'retroflux-cpu-macros'):
            manifest = self.candidate / 'crates' / name / 'Cargo.toml'
            write(manifest, manifest.read_text().replace('0.1.0', '0.2.0-rc.1'))
        a, b = self.build()
        self.assertEqual([subprocess.check_output([p]) for p in (a, b)], [b'1', b'2'])

    def test_identical_sources_compile_with_identical_dependency_paths(self):
        write(self.cpu / 'src/lib.rs', 'pub const VALUE: &str = env!("CARGO_MANIFEST_DIR");')
        shutil.copyfile(self.cpu / 'src/lib.rs', self.candidate / 'crates/retroflux-cpu/src/lib.rs')
        shutil.copyfile(self.base / 'crates/retroflux-cpu-macros/src/lib.rs',
                        self.candidate / 'crates/retroflux-cpu-macros/src/lib.rs')
        a, b = self.build()
        self.assertEqual(subprocess.check_output([a]), subprocess.check_output([b]))

    def test_rejects_record_in_production_but_not_dev_dependencies(self):
        path = self.cpu / "Cargo.toml"
        write(path, path.read_text().replace("record = []", 'record = []\ndefault = ["record"]'))
        with self.assertRaisesRegex(ValueError, "record"):
            self.build()

    @unittest.skipIf(os.name == "nt", "symlink creation requires Windows privileges")
    def test_rejects_archived_lock_symlink(self):
        lock = self.guest / "Cargo.lock"
        outside = self.guest.parent / "outside.lock"
        lock.rename(outside)
        original = outside.read_bytes()
        lock.symlink_to(outside)
        self.revision = commit(self.guest)
        with self.assertRaisesRegex(ValueError, "archive entry"):
            self.build()
        self.assertEqual(outside.read_bytes(), original)

    def test_rejects_macro_from_different_toolkit(self):
        manifest = self.base / "Cargo.toml"
        write(manifest, manifest.read_text().replace('path = "crates/', f'path = "{self.candidate}/crates/'))
        with self.assertRaisesRegex(ValueError, "retroflux-cpu-macros"):
            self.build()

    def test_rejects_new_transitive_dependency(self):
        extra = self.cpu / "extra"
        write(extra / "Cargo.toml", package("extra"))
        write(extra / "src/lib.rs", "")
        with (self.cpu / "Cargo.toml").open("a") as manifest:
            manifest.write('extra = { path = "extra" }\n')
        with self.assertRaisesRegex(ValueError, "non-toolkit"):
            self.build()
