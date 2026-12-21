"""Offline playtest packaging checks. No project builds, downloads or Git commits."""

import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import mac_playtest
import playtest_package as package


class PlaytestTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()

    def test_finder_bundle_requires_pinned_native_inputs(self):
        desktop = self.root / 'macos-arm64'
        (desktop / 'notices').mkdir(parents=True)
        archive = self.root / package.ARCHIVE
        archive.write_bytes(b'private sources')
        helper = desktop / 'retroflux'
        helper.write_bytes(b'player')
        (desktop / 'notices/LICENSE').write_bytes(b'terms')
        record = dict(version=package.VERSION, target=desktop.name, source_sha256=package.digest(archive),
                      native_profile='full', technical_previews=['psx'], commits={'psx': 'a' * 40})

        def seal():
            (desktop / 'BUILD.json').write_text(json.dumps(record))
            files = {p.relative_to(self.root).as_posix(): package.digest(p)
                     for p in self.root.rglob('*') if p.is_file() and p.name != 'SHA256SUMS'}
            (self.root / 'SHA256SUMS').write_bytes(package.sums(files))

        seal()
        self.assertEqual(mac_playtest.verify(self.root), ['psx'])
        helper.write_bytes(b'different player')
        with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
            mac_playtest.verify(self.root)
        record.pop('native_profile')
        seal()
        with self.assertRaisesRegex(ValueError, 'native macOS'):
            mac_playtest.verify(self.root)

    def test_native_pins_and_private_feature_selection(self):
        native = self.root / 'crates/retroflux-native/Cargo.toml'
        app = self.root / 'apps/retroflux/Cargo.toml'
        for path in (native, app, self.root / 'apps/retroflux-android/Cargo.toml',
                     self.root / 'apps/retroflux-handheld/Cargo.toml'):
            path.parent.mkdir(parents=True)
            path.write_text('[features]\nnintendo = []\n[dependencies]\n')
        with native.open('a') as f:
            for core in ('gb', 'nes', 'snes', 'gba'):
                f.write(f'retroflux-{core} = {{ git = "https://github.com/nchapman/retroflux-{core}.git", rev = "{"a"*40}", optional = true }}\n')
        package.redirect(native, 'retroflux')
        package.native_previews(self.root, [*package.BASE, 'psx'])
        deps = package.tomllib.loads(native.read_text())['dependencies']
        for core in ('gb', 'nes', 'snes', 'gba', 'psx'):
            self.assertEqual(deps[f'retroflux-{core}'], {'path': f'../../../{core}', 'optional': True})
        self.assertNotIn('retroflux-genesis', deps)
        features = package.tomllib.loads(app.read_text())['features']
        self.assertEqual(features['playstation'], ['retroflux-native/playstation'])
        self.assertNotIn('sega', features)

    def test_required_and_opt_in_projects(self):
        pins = dict.fromkeys(package.BASE, "a" * 40)
        self.assertEqual(package.projects(pins), list(package.BASE))
        pins["psx"] = "b" * 40
        self.assertEqual(package.projects(pins), [*package.BASE, "psx"])
        for bad in [dict(pins, other="c" * 40), dict(pins, psx="HEAD"), {"gb": pins["gb"]}]:
            with self.assertRaises(ValueError):
                package.projects(bad)

    def test_git_archive_ignores_untracked_files_and_requires_clean_head(self):
        # A tree object suffices to test the archive boundary without making a commit.
        repo = self.root / "repo"
        repo.mkdir()
        package.git(repo, "init", "-q")
        (repo / "source").write_bytes(b"pinned")
        package.git(repo, "add", "source")
        tree = package.git(repo, "write-tree").decode().strip()
        (repo / "source").write_bytes(b"edited")
        (repo / ".env").write_bytes(b"private")
        snapshot = self.root / "snapshot.tar"
        package.git(repo, "archive", f"--output={snapshot}", tree)
        dest = self.root / "dest"
        package.unpack(snapshot, dest, checkout=True)
        self.assertEqual(list(dest.iterdir()), [dest / "source"])
        self.assertEqual((dest / "source").read_bytes(), b"pinned")
        for head, status in [("0" * 40, b""), (tree, b" M source"), (tree, b"?? untracked")]:
            with patch.object(subprocess, "check_output", side_effect=[b"\n", head.encode(), status]), self.assertRaises(ValueError):
                package.check_pin(repo, tree)

    def test_block_private_inputs_links_and_escape(self):
        for name in [".env", "retroflux.local.toml", "private.gba", "saves/file", "../escape", "link"]:
            archive = self.root / "tree.tar"
            with tarfile.open(archive, "w") as tar:
                item = tarfile.TarInfo(name)
                if name == "link":
                    item.type = tarfile.SYMTYPE
                    item.linkname = "outside"
                tar.addfile(item, io.BytesIO())
            with self.subTest(name=name), self.assertRaises((tarfile.FilterError, ValueError)):
                package.unpack(archive, self.root / "dest", checkout=True)
        self.assertFalse((self.root / "escape").exists())

    def test_normalized_archive_and_private_path_guard(self):
        archives = []
        for i, order in enumerate(("ab", "ba")):
            root = self.root / order
            root.mkdir()
            for name in order:
                path = root / name
                path.write_bytes(name.encode())
                os.utime(path, (10 + i, 10 + i))
            archive = self.root / f"{order}.tar.gz"
            package.pack(root, archive, package.private_paths(self.root))
            archives.append(archive.read_bytes())
        self.assertEqual(*archives)
        for encoding in ("utf-8", "utf-16le"):
            path.write_bytes(str(self.root).encode(encoding))
            with self.assertRaisesRegex(ValueError, "private path"):
                package.inspect(path, package.private_paths(self.root))

    def test_cli_fails_before_extraction_or_overwrite(self):
        archive = self.root / "bad.tar.gz"
        archive.write_bytes(b"not a source archive")
        for dest, message in [(self.root, "choose a new"), (self.root / "new", "checksum mismatch")]:
            result = subprocess.run([sys.executable, "-B", package.__file__, "--source", archive,
                                     "--sha256", "0" * 64, "--output", dest], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(message, result.stderr)
        self.assertEqual(list(self.root.iterdir()), [archive])

    def test_mac_staging_from_archive_with_both_previews(self):
        source = self.root / "source"
        names = package.BASE + package.PREVIEWS
        versions = dict.fromkeys(names, "0.1.0")
        versions["retroflux"] = package.VERSION
        for name in names:
            src = source / name
            src.mkdir(parents=True)
            (src / "Cargo.toml").write_text(f'[workspace.package]\nversion="{versions[name]}"\n')
            (src / "LICENSE").write_bytes(b"license")
        (source / "vendor/sample").mkdir(parents=True)
        (source / "vendor/sample/NOTICE").write_bytes(b"sample")
        (source / "SOURCE.json").write_text(json.dumps({
            "rust": package.RUST, "version": package.VERSION, "commits": dict.fromkeys(names, "1" * 40),
            "technical_previews": package.PREVIEWS, "workspace_versions": versions,
        }))
        archive = self.root / "src.tar.gz"
        package.pack(source, archive, set())
        out = self.root / "stage"
        host = "aarch64-apple-darwin"
        signed, probed = [], []

        def run(args, **kwargs):
            if args[0] == "cargo":
                env = kwargs["env"]
                self.assertEqual(env["CARGO_NET_OFFLINE"], "true")
                self.assertEqual(list(Path(env["CARGO_HOME"]).iterdir()), [])
                release = Path(env["CARGO_TARGET_DIR"]) / host / "release"
                release.mkdir(parents=True, exist_ok=True)
                if "--lib" not in args:
                    for exe in ["retroflux", "retroflux-lab"]:
                        (release / exe).write_bytes(b"app")
                if args[1] == "build":
                    stem = args[-1].replace("-", "_")
                    header = bytes.fromhex("cffaedfe 0c000001 00000000 06000000") + bytes(16)
                    (release / f"lib{stem}.dylib").write_bytes(header)
            elif args[1] == "core-info":
                core = args[3]
                name = kwargs["cwd"].name
                firmware = ('firmware_count = 1\nfirmware0_path = "scph5501.bin"\nfirmware0_opt = "false"'
                            if name == "psx" else "firmware_count = 0")
                core.with_suffix(".info").write_text(f'''display_name = "demo"
corename = "retroflux-{name}"
display_version = "0.1.0"
categories = "Emulator"
systemname = "demo"
license = "GPL-2.0-or-later"
supported_extensions = "demo"
needs_fullpath = "false"
supports_no_game = "false"
savestate = "true"
{firmware}
''')
            elif args[1] == "conformance":
                probed.append(args[3].stem)
            elif tuple(args[:2]) == ("codesign", "--verify"):
                signed.append(args[-1].name)
            return subprocess.CompletedProcess(args, 0, "Frames: 60\n", "")

        argv = [package.__file__, "--source", str(archive), "--sha256", package.digest(archive), "--output", str(out)]
        with patch.object(sys, "argv", argv), patch.object(subprocess, "run", side_effect=run), \
                patch.object(subprocess, "check_output", return_value=f"host: {host}\nrelease: {package.RUST}"):
            package.main()
        stage = out / package.PRODUCT
        desktop = stage / "macos-arm64"
        self.assertEqual(len(signed), 9)
        self.assertEqual(probed, [f"retroflux_{n}_libretro" for n in ("pulse", *package.BASE[1:])])
        self.assertTrue((desktop / "technical-previews/retroflux_psx_libretro.info").is_file())
        self.assertEqual((desktop / "notices/vendor/sample/NOTICE").read_bytes(), b"sample")
        record = json.loads((desktop / "BUILD.json").read_bytes())
        self.assertEqual(record["source_sha256"], package.digest(archive))
        self.assertEqual((stage / "SHA256SUMS").read_bytes(), package.sums({
            p.relative_to(stage).as_posix(): package.digest(p) for p in stage.rglob("*")
            if p.is_file() and p.name != "SHA256SUMS"}))

    def test_sibling_overrides_and_frozen_build_after_relocation(self):
        root = self.root / "synthetic trees"
        sdk = root / "retroflux/crates/retroflux-sdk"
        native = root / "retroflux/crates/retroflux-native"
        gb = root / "gb"
        for path in (sdk, native, gb):
            (path / "src").mkdir(parents=True)
            (path / "src/lib.rs").touch()
            name = "retroflux-gb" if path == gb else path.name
            (path / "Cargo.toml").write_text(f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n')
        (root / "retroflux/Cargo.toml").write_text('[workspace]\nmembers=["crates/*"]\nresolver="2"\n')
        for path, crate, repo in [(native, "retroflux-gb", "retroflux-gb"), (gb, "retroflux-sdk", "retroflux")]:
            with (path / "Cargo.toml").open("a") as manifest:
                manifest.write(f'[dependencies]\n{crate} = {{ git = "https://github.com/nchapman/{repo}.git", '
                               f'rev = "{"a" * 40}", default-features = false }}\n')
        for name in ("retroflux", "gb"):
            (root / name / "Cargo.lock").write_text('version = 4\n[[package]]\nname="retroflux-sdk"\nversion="0.1.0"\n')
        with patch.dict(os.environ, CARGO_HOME=str(self.root / "cache"), CARGO_NET_OFFLINE="true"):
            package.vendor(root, ["retroflux", "gb"])
        self.assertIn("default-features = false", (gb / "Cargo.toml").read_text())
        archive = self.root / "src.tar.gz"
        package.pack(root, archive, package.private_paths(self.root))
        package.unpack(archive, self.root / "unpacked")
        for name in ("retroflux", "gb"):
            subprocess.run(["cargo", "build", "--frozen", "--quiet"], check=True, timeout=60,
                           cwd=self.root / "unpacked" / package.PRODUCT / name,
                           env=dict(os.environ, CARGO_HOME=str(self.root / "empty"),
                                    CARGO_TARGET_DIR=str(self.root / "target")))


if __name__ == "__main__":
    unittest.main()
