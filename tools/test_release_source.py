"""Offline tests for the public corresponding-source recipe."""

from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import release_source as recipe


class SourceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name).resolve()
        self.src = self.out / "source"
        self.src.mkdir()

    def write(self, name, text):
        path = self.src / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def tag(self):
        recipe.git(self.src, "init", "-q")
        recipe.git(self.src, "add", ".")
        identity = ("-c", "user.name=Test", "-c", "user.email=test@example.org")
        recipe.git(self.src, *identity, "commit", "-qm", "fixture", "--no-gpg-sign")
        recipe.git(self.src, *identity, "tag", "-a", "v1.2.3", "-m", "release", "--no-sign")
        return recipe.git(self.src, "rev-parse", "HEAD")

    def test_virtual_frontend_workspace_is_archived_without_local_overrides(self):
        self.write("Cargo.toml", '[workspace]\nmembers=["apps/*"]\nresolver="3"\n'
                   '[workspace.package]\nversion="1.2.3"\n')
        for name in ("retroflux", "retroflux-lab", "retroflux-pulse-libretro"):
            self.write(f"apps/{name}/Cargo.toml", f'[package]\nname="{name}"\nversion.workspace=true\nedition="2024"\n')
            self.write(f"apps/{name}/src/lib.rs", "")
        recipe.cargo(self.src, self.out / "cargo", "generate-lockfile", "--offline")
        self.write(recipe.HEADER, "exact header\n")
        self.write("LICENSE", "exact license\n")
        self.write(".gitignore", ".cargo/\n.env\n")
        revision = self.tag()
        self.write(".cargo/config.toml", "invalid local overrides")
        self.write(".env", "not part of release")
        archive = recipe.build(self.src, self.out, "retroflux", "1.2.3")
        self.assertEqual(archive.name, "retroflux-1.2.3-source-vendored.tar.gz")
        with tarfile.open(archive) as tar:
            self.assertTrue(all(m.isfile() and m.name.startswith("retroflux-1.2.3/") for m in tar))
            tar.extractall(self.out, filter="data")
        root = self.out / "retroflux-1.2.3"
        self.assertEqual((root / "REVISION").read_bytes(), revision)
        self.assertFalse((root / ".env").exists())
        self.assertNotIn("overrides", (root / ".cargo/config.toml").read_text())
        self.assertEqual((root / "notices/retroflux/LICENSE").read_bytes(), b"exact license\n")
        self.assertEqual((root / recipe.HEADER).read_bytes(), b"exact header\n")
        self.assertIn("--frozen --release -p retroflux -p retroflux-lab -p retroflux-pulse-libretro",
                      (root / "REBUILD.txt").read_text())
        recipe.cargo(root, self.out / "offline", "metadata", "--format-version=1", "--frozen")
        with self.assertRaisesRegex(ValueError, "already exists"):
            recipe.build(self.src, self.out, "retroflux", "1.2.3")

    def test_tracked_private_and_dirty_inputs_fail_before_vendoring(self):
        self.write("profile.local.toml", "private")
        self.tag()
        with self.assertRaisesRegex(ValueError, "private"):
            recipe.build(self.src, self.out, "retroflux-psx", "1.2.3")
        self.write("untracked", "dirty")
        with self.assertRaisesRegex(ValueError, "clean worktree"):
            recipe.build(self.src, self.out, "retroflux-psx", "1.2.3")
        self.assertFalse(list(self.out.glob("*.tar.gz")))

    def test_dc_and_ng_reject_tracked_guest_media_before_vendoring(self):
        for product, name in (("retroflux-dc", "card.vmu"), ("retroflux-ng", "backup.nvram")):
            self.src = self.out / product
            self.write(name, "private")
            self.tag()
            with self.subTest(product=product), self.assertRaisesRegex(ValueError, "private"):
                recipe.build(self.src, self.out, product, "1.2.3")

    def test_tracked_compressed_games_fail(self):
        self.write("Game.nes.zst", "private")
        self.tag()
        with self.assertRaisesRegex(ValueError, "private"):
            recipe.build(self.src, self.out, "retroflux-psx", "1.2.3")

    def test_product_version_and_exact_sdk_pin_are_checked(self):
        self.write("Cargo.toml", '[workspace.package]\nversion="1.2.3"\n[package]\nname="retroflux-psx"')
        rev = "a" * 40
        lock = ''.join(f'[[package]]\nname="{p}"\nversion="1.2.3"\n'
                       for p in ("retroflux-psx", "retroflux-psx-libretro", "retroflux-sdk"))
        lock += f'source="git+https://github.com/nchapman/retroflux.git?rev={rev}#{rev}"\n'
        self.write("Cargo.lock", lock)
        recipe.locked(self.src, "retroflux-psx", "1.2.3")
        with self.assertRaisesRegex(ValueError, "product"):
            recipe.locked(self.src, "retroflux-nes", "1.2.3")
        with self.assertRaisesRegex(ValueError, "version"):
            recipe.locked(self.src, "retroflux-psx", "1.2.4")
        for bad in (lock.replace(f"#{rev}", "#" + "b" * 40), lock.replace("https://github.com", "file:///tmp")):
            self.write("Cargo.lock", bad)
            with self.assertRaisesRegex(ValueError, "unpinned"):
                recipe.locked(self.src, "retroflux-psx", "1.2.3")

    def test_stats_alloc_notice_is_limited_to_the_reviewed_mit_release(self):
        self.write("vendor/stats_alloc/Cargo.toml", "")
        self.write("vendor/stats_alloc/.cargo-checksum.json", '{"files":{}}')
        (self.src / "notices").mkdir()
        pkg = {"source": recipe.REGISTRY, "name": "stats_alloc", "license": "MIT",
               "version": "0.1.10", "manifest_path": str(self.src / "vendor/stats_alloc/Cargo.toml")}
        recipe.notices(self.src, [pkg])
        index = (self.src / "notices/DEPENDENCIES.txt").read_text()
        self.assertIn("stats_alloc\t0.1.10\tMIT\tnotices/LICENSE-stats_alloc", index)
        notice = (self.src / "notices/LICENSE-stats_alloc").read_text()
        self.assertIn("Marcus Griep", notice)
        self.assertIn("Permission is hereby granted", notice)
        for change in ({"version": "0.1.11"}, {"license": "ISC"}):
            with self.assertRaisesRegex(ValueError, "missing license text"):
                recipe.notices(self.src, [dict(pkg, **change)])

    def test_unknown_missing_or_changed_dependency_notice_fails(self):
        self.write("vendor/test/Cargo.toml", "")
        self.write("vendor/test/.cargo-checksum.json", '{"files":{}}')
        pkg = {"source": recipe.REGISTRY, "name": "test", "license": "MIT",
               "manifest_path": str(self.src / "vendor/test/Cargo.toml")}
        with self.assertRaisesRegex(ValueError, "missing license text"):
            recipe.notices(self.src, [pkg])
        with patch.object(subprocess, "check_output", return_value=b"changed"):
            with self.assertRaisesRegex(ValueError, "unreviewed license"):
                recipe.upstream_license("org/repo", "a" * 40, "LICENSE", "0" * 64)

    def test_missing_or_changed_vendored_file_fails_despite_valid_manifest(self):
        self.write("vendor/test/.cargo-checksum.json", '{"files":{"src/lib.rs":"' + "0" * 64 + '"}}')
        with self.assertRaises(FileNotFoundError):
            recipe.verify_crate(self.src / "vendor/test")
        self.write("vendor/test/src/lib.rs", "changed")
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            recipe.verify_crate(self.src / "vendor/test")

    def test_bzip2_public_wasmtime_command_is_not_a_local_path_on_hosted_runners(self):
        runner = Path("/home") / "runner"
        workflow = "vendor/bzip2/.github/workflows/main.yml"
        command = f"{runner}/.wasmtime/bin/wasmtime --version\n"
        self.write(workflow, command)
        archive = self.out / "source.tar.gz"
        with patch.object(Path, "home", return_value=runner):
            recipe.pack(self.src, archive, self.out / "checkout")
            with tarfile.open(archive) as tar:
                self.assertEqual(tar.extractfile("source/" + workflow).read(), command.encode())
            self.write(workflow, command + f"{runner}/work/private\n")
            with self.assertRaisesRegex(ValueError, "private path"):
                recipe.pack(self.src, self.out / "bad.tar.gz", self.out / "checkout")
            self.write(workflow, command)
            self.write("vendor/other/script", command)
            with self.assertRaisesRegex(ValueError, "private path"):
                recipe.pack(self.src, self.out / "other.tar.gz", self.out / "checkout")

    def test_sdk_pgo_tests_pass_source_privacy_check(self):
        self.write("tools/test_pgo.py", Path(__file__).with_name("test_pgo.py").read_text(encoding="utf-8"))
        recipe.pack(self.src, self.out / "sdk.tar.gz", self.out / "checkout")

    def test_opt_in_requires_a_profile_only_for_cores(self):
        with self.assertRaisesRegex(ValueError, "no play profile"):
            recipe.add_instructions(self.src, "retroflux-psx", use_pgo=True)
        recipe.add_instructions(self.src, "retroflux", use_pgo=True)
        self.assertNotIn("pgo", (self.src / "REBUILD.txt").read_text())

    def test_a_profiled_core_is_archived_with_its_build_tool(self):
        recipe.add_instructions(self.src, "retroflux-psx")
        self.assertIn("cargo build", (self.src / "REBUILD.txt").read_text())
        self.assertFalse((self.src / "pgo").exists())
        self.write("libretro/pgo-armv7-unknown-linux-gnueabihf.txt.gz", "profile")
        recipe.add_instructions(self.src, "retroflux-psx")
        self.assertIn("cargo build", (self.src / "REBUILD.txt").read_text())
        self.assertFalse((self.src / "pgo").exists())
        recipe.add_instructions(self.src, "retroflux-psx", use_pgo=True)
        self.assertIn("python3 pgo/pgo.py build", (self.src / "REBUILD.txt").read_text())
        help_text = subprocess.check_output([sys.executable, "-B", "pgo/pgo.py", "--help"], cwd=self.src, text=True)
        self.assertIn("record", help_text)

    def test_rebuild_scope(self):
        self.assertNotIn("--features", recipe.rebuild("retroflux"))
        for product in recipe.PRODUCTS[1:]:
            text = recipe.rebuild(product)
            self.assertIn(f"--lib -p {product}-libretro --target aarch64-linux-android", text)
            self.assertIn("aarch64-linux-android24-clang", text)
            self.assertIn("max-page-size=16384", text)
            profiled = recipe.rebuild(product, profiled=True)
            self.assertIn("python3 pgo/pgo.py build --target aarch64-linux-android", profiled)
            self.assertNotIn("cargo build", profiled)
        for version in ("v1.2.3", "1.2.3-rc.1", "1.2.3+dev", "1.2.03"):
            with self.assertRaisesRegex(ValueError, "stable version"):
                recipe.build(self.src, self.out, "retroflux", version)


if __name__ == "__main__":
    unittest.main()
