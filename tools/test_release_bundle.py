"""Exercise the complete offline bundle path with synthetic vendored releases."""

import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import release_bundle as bundle
from test_release_build import PSX


class BundleTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.out, self.work = self.root / "out", self.root / "work"
        self.out.mkdir()
        self.work.mkdir()
        self.pins = {}
        for i, product in enumerate(bundle.PRODUCTS):
            version = f"0.2.{i}"
            revision = str(i) * 40
            stem = f"{product}-{version}"
            path = self.root / f"{stem}-source-vendored.tar.gz"
            files = {name: name for name in ["LICENSE", "Cargo.lock", ".cargo/config.toml", "REBUILD.txt",
                                              "notices/retroflux/LICENSE", "notices/DEPENDENCIES.txt",
                                              "vendor/dependency/LICENSE-MIT"]}
            files["REVISION"] = revision
            files["Cargo.toml"] = f'[workspace.package]\nversion="{version}"\n'
            if product == "retroflux":
                files["crates/retroflux-libretro-sys/libretro.h"] = "header"
            else:
                files["Cargo.toml"] += f'[package]\nname="{product}"\n'
                files["vendor/retroflux-libretro-sys/libretro.h"] = "header"
                if product == "retroflux-psx":
                    files.update({"COPYING": "GPL", "NOTICE-Beetle": "Beetle", "libretro/core-info.toml": PSX})
                else:
                    files["libretro/core-info.toml"] = f'''id = "{product.replace('-', '_')}"
expected_name = "{product}"
display_name = "Test"
systemname = "Test"
license = "GPL-2.0-only"
supports_no_game = {str(product == 'retroflux-gba').lower()}
savestate = true
'''
            with tarfile.open(path, "w:gz") as tar:
                for name, value in files.items():
                    item = tarfile.TarInfo(f"{stem}/{name}")
                    item.size = len(value.encode())
                    tar.addfile(item, io.BytesIO(value.encode()))
            self.pins[product] = dict(version=version, revision=revision, sha256=bundle.digest(path))

    def command(self, args, **kwargs):
        stdout = ""
        if args[0] == "rustc":
            stdout = "host: x86_64-unknown-linux-gnu\nrelease: 1.99.0\n"
        elif args[0] == "cargo":
            self.assertIn("--frozen", args)
            self.assertNotIn("--features", args)
            self.assertEqual(kwargs["env"]["CARGO_NET_OFFLINE"], "true")
            if args[1] == "build":
                out = Path(kwargs["env"]["CARGO_TARGET_DIR"]) / "x86_64-unknown-linux-gnu/release"
                out.mkdir(parents=True)
                if "--lib" not in args:
                    for exe in ("retroflux", "retroflux-lab"):
                        (out / exe).write_bytes(b"app")
                elf = bytearray(64)
                elf[:7] = b"\x7fELF\x02\x01\x01"
                elf[16:20] = bytes([3, 0, 62, 0])
                (out / ("lib" + args[-1].replace("-", "_") + ".so")).write_bytes(elf)
        elif args[0] == sys.executable:
            if args[1] != "tools/mkrom.py":
                product = args[-2]
                version = self.pins[product]["version"]
                psx = product == "retroflux-psx"
                name = "Pulse" if product == "retroflux" else product
                stdout = json.dumps([name, version, "chd|cue|bin" if psx else "demo", psx]).encode()
        else:
            self.assertIn(args[1], ("run", "conformance"))
            stdout = "Frames: 60\n"
        return subprocess.CompletedProcess(args, 0, stdout, "")

    def test_local_bundle_has_six_libraries_and_corresponding_sources(self):
        with patch.object(subprocess, "run", side_effect=self.command), patch.object(sys, "platform", "linux"):
            path = bundle.bundle(self.pins, self.root, self.out, self.work, license_review_approved=True)
        self.assertEqual(path.name, "retroflux-0.2.0-bundle-linux-x86_64.zip")
        self.assertEqual(path.with_suffix(".zip.sha256").read_bytes(), bundle.sums({path.name: bundle.digest(path)}))
        with zipfile.ZipFile(path) as archive:
            self.assertEqual(json.loads(archive.read("BUILD.json"))["products"], self.pins)
            self.assertIn(b"./retroflux ui ROOT", archive.read("INSTALL.md"))
            self.assertEqual(archive.read("retroflux"), b"app")
            self.assertEqual(archive.read("retroflux-lab"), b"app")
            self.assertEqual({n for n in archive.namelist() if n.endswith(".so")},
                             {f"Cores/retroflux_{n}_libretro.so" for n in ("pulse", "gb", "gba", "nes", "snes", "psx")})
            self.assertIn(b"scph5501.bin", archive.read("Cores/retroflux_psx_libretro.info"))
            self.assertEqual(archive.read("notices/retroflux-psx/NOTICE-Beetle"), b"Beetle")
            for product, pin in self.pins.items():
                source = archive.read(f"Sources/{product}-{pin['version']}-source-vendored.tar.gz")
                self.assertEqual(hashlib.sha256(source).hexdigest(), pin["sha256"])
                self.assertIn(f"notices/{product}/notices/vendor/dependency/LICENSE-MIT", archive.namelist())
            self.assertEqual(archive.read("SHA256SUMS"), bundle.sums({
                n: hashlib.sha256(archive.read(n)).hexdigest() for n in archive.namelist() if n != "SHA256SUMS"}))

    def test_approval_and_exact_pins_required_before_build(self):
        args = self.root, self.out, self.work
        with self.assertRaisesRegex(ValueError, "license review"):
            bundle.bundle(self.pins, *args)
        for pins in [dict(self.pins, genesis={}), {k: v for k, v in self.pins.items() if k != "retroflux-psx"}]:
            with self.assertRaisesRegex(ValueError, "exactly"):
                bundle.bundle(pins, *args, license_review_approved=True)
        for field, value, message in [("revision", "f" * 40, "revision"), ("sha256", "f" * 64, "checksum")]:
            pins = self.pins | {"retroflux-psx": self.pins["retroflux-psx"] | {field: value}}
            with patch.object(subprocess, "run", side_effect=AssertionError), self.assertRaisesRegex(ValueError, message):
                bundle.bundle(pins, *args, license_review_approved=True)
        self.assertEqual(list(self.out.iterdir()), [])
