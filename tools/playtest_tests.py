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

import playtest_package as package


class PlaytestTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()

    def test_required_projects_exclude_genesis(self):
        pins = dict.fromkeys(package.PROJECTS, "a" * 40)
        self.assertEqual(package.projects(pins), list(package.PROJECTS))
        for bad in [dict(pins, genesis="c" * 40), dict(pins, psx="HEAD"), {k: v for k, v in pins.items() if k != "psx"}]:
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
        for name in [".env", "retroflux.local.toml", "private.gba", "private.gba.zst", "private.7z", "saves/file", "../escape", "link"]:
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

    def test_save_module_source_is_not_player_save_data(self):
        folder = "crates/retroflux-frontend/src/playback/worker/saves"
        archive = self.root / "tree.tar"
        for name in ("tests.rs", "private", "save.srm"):
            with tarfile.open(archive, "w") as tar:
                item = tarfile.TarInfo(folder)
                item.type = tarfile.DIRTYPE
                tar.addfile(item)
                tar.addfile(tarfile.TarInfo(f"{folder}/{name}"), io.BytesIO())
            if name == "tests.rs":
                package.unpack(archive, self.root / "dest", checkout=True)
                self.assertTrue((self.root / "dest" / folder / name).is_file())
            else:
                with self.assertRaisesRegex(ValueError, "private"):
                    package.unpack(archive, self.root / "dest", checkout=True)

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

    def test_mac_staging_with_separate_libretro_cores(self):
        self.mac_staging(split=False)

    def test_mac_staging_with_locked_sdk(self):
        self.mac_staging(split=True)

    def mac_staging(self, split):
        source = self.root / "source"
        names = package.PROJECTS
        versions = dict.fromkeys(names, "0.1.0")
        versions["retroflux"] = package.VERSION
        for name in names:
            src = source / name
            src.mkdir(parents=True)
            (src / "Cargo.toml").write_text(f'[workspace.package]\nversion="{versions[name]}"\n')
            (src / "LICENSE").write_bytes(b"license")
        (source / "vendor/sample").mkdir(parents=True)
        (source / "vendor/sample/NOTICE").write_bytes(b"sample")
        (source / "vendor/sample/LICENCE.md").write_bytes(b"MPL")
        record = {"rust": package.RUST, "version": package.VERSION, "commits": dict.fromkeys(names, "1" * 40),
                  "layout": "libretro", "workspace_versions": versions}
        if split:
            sdk = source / "retroflux/sdk"
            sdk.mkdir()
            (sdk / "Cargo.toml").write_text('[workspace.package]\nversion="0.3.0"')
            (sdk / "LICENSE").write_bytes(b"SDK license")
            record["sdk_revision"] = "a" * 40
            (sdk / "REVISION").write_text(record["sdk_revision"])
        (source / "SOURCE.json").write_text(json.dumps(record))
        archive = self.root / "src.tar.gz"
        package.pack(source, archive, set())
        out = self.root / "stage"
        host = "aarch64-apple-darwin"
        signed, probed = [], []

        def run(args, **kwargs):
            if args[0] == "cargo":
                self.assertNotIn("--features", args)
                env = kwargs["env"]
                self.assertEqual(env["CARGO_NET_OFFLINE"], "true")
                self.assertEqual(list(Path(env["CARGO_HOME"]).iterdir()), [])
                release = Path(env["CARGO_TARGET_DIR"]) / host / "release"
                release.mkdir(parents=True, exist_ok=True)
                if args[1] == "build" and "--lib" not in args:
                    self.assertIn("--frozen", args)
                    if split:
                        self.assertEqual(kwargs["cwd"].name, "sdk" if "retroflux-lab" in args else "retroflux")
                    for exe in ["retroflux", "retroflux-lab"]:
                        if exe in args:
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
license = "{'GPL-2.0-or-later' if name == 'psx' else 'GPL-2.0-only'}"
supported_extensions = "demo"
needs_fullpath = "false"
supports_no_game = "false"
savestate = "true"
savestate_features = "basic"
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
        self.assertEqual(len(signed), 8)
        self.assertEqual(probed, [f"retroflux_{n}_libretro" for n in ("pulse", *package.PROJECTS[1:-1])])
        self.assertEqual(list(desktop.glob("*.dylib")), [])
        self.assertEqual({p.name for p in (desktop / "Cores").iterdir()},
                         {f"retroflux_{n}_libretro.dylib" for n in ("pulse", *names[1:])} |
                         {f"retroflux_{n}_libretro.info" for n in names[1:]})
        self.assertEqual((desktop / "notices/vendor/sample/NOTICE").read_bytes(), b"sample")
        self.assertEqual((desktop / "notices/vendor/sample/LICENCE.md").read_bytes(), b"MPL")
        record = json.loads((desktop / "BUILD.json").read_bytes())
        if split:
            self.assertEqual(record["sdk_revision"], "a" * 40)
            self.assertEqual((desktop / "notices/retroflux/sdk/LICENSE").read_bytes(), b"SDK license")
        self.assertEqual(record["source_sha256"], package.digest(archive))
        self.assertEqual((stage / "SHA256SUMS").read_bytes(), package.sums({
            p.relative_to(stage).as_posix(): package.digest(p) for p in stage.rglob("*")
            if p.is_file() and p.name != "SHA256SUMS"}))

    def test_private_vendor_exports_the_player_pin_and_syncs_both_workspaces_offline(self):
        root = self.root
        player = root / "retroflux"
        core = root / "gb"
        player.mkdir()
        core.mkdir()
        rev = "a" * 40
        source = f"git+https://github.com/nchapman/retroflux-sdk.git?rev={rev}#{rev}"
        (player / "Cargo.toml").write_text(f'[workspace.package]\nversion="{package.VERSION}"')
        lock = (f'[[package]]\nname="retroflux"\nversion="{package.VERSION}"\n'
                f'[[package]]\nname="retroflux-sdk"\nversion="1.0.0"\nsource="{source}"\n')
        (player / "Cargo.lock").write_text(lock)
        (core / "Cargo.lock").write_text('[[package]]\nname="gb"\nversion="0.1.0"\n')
        (core / "Cargo.toml").write_text('retroflux-sdk = { git = "https://github.com/nchapman/retroflux.git", '
                                         f'rev = "{"b" * 40}" }}\n')
        checkout = root / "cache"
        sdk_lock = ''.join(f'[[package]]\nname="{name}"\nversion="1.0.0"\n'
                           for name in ("retroflux-lab", "retroflux-pulse-libretro"))

        def command(args, **kwargs):
            if args[0] == "git":
                self.assertEqual(kwargs["cwd"], checkout)
                self.assertEqual(args[-1], rev)
                with tarfile.open(args[-2].removeprefix("--output="), "w") as tar:
                    for name, text in (("Cargo.toml", '[workspace.package]\nversion="1.0.0"'), ("Cargo.lock", sdk_lock),
                                       (package.release_source.HEADER, "header"), ("LICENSE", "license")):
                        item = tarfile.TarInfo(name)
                        item.size = len(text)
                        tar.addfile(item, io.BytesIO(text.encode()))
                return b""
            self.assertIn("--frozen", args)
            if args[1] == "metadata":
                manifest = checkout / "crates/retroflux-sdk/Cargo.toml"
                return json.dumps({"packages": [{"name": "retroflux-sdk", "manifest_path": str(manifest), "source": source}]})
            self.assertEqual(args[1], "vendor")
            self.assertIn("retroflux/sdk/Cargo.toml", args)
            self.assertIn("gb/Cargo.toml", args)
            header = root / "vendor/retroflux-libretro-sys/libretro.h"
            header.parent.mkdir(parents=True)
            header.write_bytes(b"header")
            return b"config"

        with patch.object(subprocess, "check_output", side_effect=command), patch.object(subprocess, "run") as metadata:
            self.assertEqual(package.vendor(root, ["retroflux", "gb"]), rev)
            self.assertIn("--offline", metadata.call_args.args[0])
        self.assertEqual((player / "Cargo.lock").read_text(), lock)
        self.assertEqual((player / "sdk/REVISION").read_text().strip(), rev)
        self.assertIn("../retroflux/sdk/crates/retroflux-sdk", (core / "Cargo.toml").read_text())

    def test_split_sdk_redirect_preserves_dependency_flags_for_both_origins(self):
        manifest = self.root / "Cargo.toml"
        for repo in ("retroflux", "retroflux-sdk"):
            manifest.write_text(f'retroflux-sdk = {{ git = "https://github.com/nchapman/{repo}.git", '
                                f'rev = "{"a" * 40}", default-features = false, features = ["inspection"] }}\n')
            package.redirect(manifest, "gb", "retroflux/sdk")
            self.assertEqual(manifest.read_text(), 'retroflux-sdk = { path = "../retroflux/sdk/crates/retroflux-sdk", '
                             'default-features = false, features = ["inspection"] }\n')
        manifest.write_text('retroflux-sdk = { git = "https://example.com/other" }')
        with self.assertRaisesRegex(ValueError, "unsupported Git"):
            package.redirect(manifest, "gb", "retroflux/sdk")

    def test_sibling_overrides_and_frozen_build_after_relocation(self):
        root = self.root / "synthetic trees"
        sdk = root / "retroflux/crates/retroflux-sdk"
        gb = root / "gb"
        for path in (sdk, gb):
            (path / "src").mkdir(parents=True)
            (path / "src/lib.rs").touch()
            name = "retroflux-gb" if path == gb else path.name
            (path / "Cargo.toml").write_text(f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n')
        (root / "retroflux/Cargo.toml").write_text('[workspace]\nmembers=["crates/*"]\nresolver="2"\n')
        with (gb / "Cargo.toml").open("a") as manifest:
            manifest.write('[dependencies]\nretroflux-sdk = { git = "https://github.com/nchapman/retroflux.git", '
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
