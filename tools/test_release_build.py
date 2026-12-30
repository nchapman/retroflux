"""Offline checks for vendored release builds and their distribution ZIPs."""

from contextlib import ExitStack, redirect_stdout
import hashlib
from io import StringIO
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch
import zipfile

import release_build as release
import release_notices
import release_source


VERSION = "0.2.0"
PSX = '''id = "retroflux_psx"
expected_name = "retroflux-psx"
display_name = "Sony PlayStation (PSX) (retroflux-psx)"
systemname = "Sony PlayStation (PSX)"
license = "GPL-2.0-or-later"
supports_no_game = false
savestate = true
[[firmware]]
name = "scph5501.bin"
description = "PlayStation US BIOS (SCPH-5501, 512 KiB)"
required = true
'''


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        self.src, self.out, self.work = root / "src", root / "out", root / "work"
        self.out.mkdir()
        self.work.mkdir()
        for name in (".cargo/config.toml", "REBUILD.txt", "Cargo.lock", "COPYING", "NOTICE-Beetle",
                     "LICENSE-profile-tools", "vendor/retroflux-libretro-sys/libretro.h",
                     "notices/retroflux/LICENSE", "notices/DEPENDENCIES.txt", "vendor/crate/LICENSE-MIT",
                     "vendor/crate/LICENSES/Apache-2.0.txt", "vendor/font/FiraMono-LICENSE",
                     "vendor/crate/src/copying.rs", "target/private/NOTICE", "game.bin"):
            self.write(name, name)
        self.write("REVISION", "a" * 40 + "\n")
        self.write("Cargo.toml", '[workspace.package]\nversion="0.2.0"\n[package]\nname="retroflux-psx"')
        self.write("libretro/core-info.toml", PSX)

    def write(self, name, text):
        path = self.src / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def build_psx(self, symbols, profile=(), only=None):
        if profile:
            release_source.add_instructions(self.src, release.PSX, use_pgo=True)

        # Simulate only external commands, including the native ABI worker. Exercise
        # real header checks, staging, cross-target export checks and archive handling.
        def command(args, **kwargs):
            if args[0] == "rustc":
                stdout = "host: x86_64-unknown-linux-gnu\nrelease: 1.99.0\n"
            elif args[0] == "cargo":
                self.assertIn("--frozen", args)
                self.assertIn("retroflux-psx-libretro", args)
                env = kwargs["env"]
                used = [flag for flag in env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
                        if flag.startswith("-Cprofile-use")]
                triple = args[args.index("--target") + 1]
                expected = list(profile) if only in (None, triple) else []
                self.assertEqual(used, expected)
                overrides = release.pgo.profile_env({}) if expected else os.environ
                for key in ("CARGO_PROFILE_RELEASE_LTO", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS"):
                    self.assertEqual(env.get(key), overrides.get(key))
                self.assertEqual(env["CARGO_NET_OFFLINE"], "true")
                output = Path(env["CARGO_TARGET_DIR"]) / triple / "release"
                output.mkdir(parents=True)
                android = triple == "aarch64-linux-android"
                if android:
                    self.assertTrue(env["CC_aarch64_linux_android"].endswith("android24-clang"))
                elf = bytearray(64)
                elf[:7] = b"\x7fELF\x02\x01\x01"
                elf[16:20] = bytes([3, 0, 183 if android else 62, 0])
                pages = "-Clink-arg=-Wl,-z,max-page-size=16384"
                self.assertEqual(pages in env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f"), android)
                if android:
                    elf[32], elf[54], elf[56] = 64, 56, 1  # One program header after this one.
                    elf += struct.pack("<II6Q", 1, 5, 0, 0, 0, 0, 0, 0x4000)
                if triple == "armv7-unknown-linux-gnueabihf":
                    self.assertIn("-Ctarget-cpu=cortex-a7", env["CARGO_ENCODED_RUSTFLAGS"])
                    self.assertIn("--sysroot=", env["CFLAGS_armv7_unknown_linux_gnueabihf"])
                    elf[4], elf[18], elf[37], elf[39] = 1, 40, 4, 5
                else:
                    self.assertNotIn("cortex-a7", env["CARGO_ENCODED_RUSTFLAGS"])
                (output / "libretroflux_psx_libretro.so").write_bytes(elf)
                stdout = None
            elif args[0] == sys.executable:
                self.assertEqual(args[-3].parent.name, "linux-x86_64")
                self.assertEqual(args[-3].name, "retroflux_psx_libretro.so")
                self.assertEqual(args[-1], "")
                stdout = b'["retroflux-psx", "0.2.0", "chd|cue|bin", true]'
            else:
                self.assertEqual(Path(args[0]).name, "llvm-nm")
                self.assertIn("--defined-only", args)
                stdout = symbols if args[-1].parent.name == "android-arm64" else "".join(
                    f"0000 T retro_{name}\n" for name in release.desktop.EXPORTS)
            return subprocess.CompletedProcess(args, 0, stdout=stdout)

        with patch("subprocess.run", side_effect=command):
            sdk = self.work / "sdk"
            (sdk / "arm-linux-gnueabihf/libc/usr/include").mkdir(parents=True)
            options = {"use_pgo": True} if profile else {}
            release.build(self.src, self.out, release.PSX, VERSION, self.work / "ndk", self.work, sdk, **options)

    def test_linux_armv7_requires_elf32_arm_hard_float(self):
        elf = bytearray(52)
        elf[:7] = bytes.fromhex("7f454c46 010101")
        elf[16:20] = bytes.fromhex("0300 2800")
        elf[36:40] = bytes.fromhex("00040005")
        release.desktop.check_library(elf, "linux-armv7")
        for offset, value in [(4, 2), (5, 2), (16, 2), (18, 3), (37, 2), (37, 6), (39, 4)]:
            bad = elf.copy()
            bad[offset] = value
            with self.assertRaises(ValueError):
                release.desktop.check_library(bad, "linux-armv7")

    def test_dc_and_ng_use_no_content_and_check_the_export(self):
        for port, extension, fullpath in (("dc", "chd", True), ("ng", "zip", False)):
            product = "retroflux-" + port
            meta = dict(id="retroflux_" + port, expected_name=product, display_name=product,
                        systemname=port, supports_no_game=True, savestate=True)
            abi = [product, "0.1.0", extension, fullpath]
            with self.subTest(product=product), patch("subprocess.run") as run:
                run.return_value = subprocess.CompletedProcess([], 0, stdout=b"[]")
                release.probe("library", product, self.src, self.work, {})
                run.assert_called_once()
                self.assertEqual(run.call_args.args[0][-2:], [product, ""])
            args = product, "0.1.0", "linux-armv7"
            info = tomllib.loads(release.render_info(meta, *args, abi).decode())
            self.assertEqual(info["supported_extensions"], extension)
            self.assertEqual(info["supports_no_game"], "true")
            self.assertEqual(info["needs_fullpath"], str(fullpath).lower())
            if port == "ng":
                self.assertIn("non-commercial", info["license"])
                self.assertEqual(info["firmware0_path"], "neogeo.zip")
                self.assertEqual(info["firmware0_opt"], "true")
                install = release.install(*args, "library")
                for term in (b"neogeo.zip", b"LICENSE-FBNeo", b"complete corresponding source"):
                    self.assertIn(term, install)
            else:
                self.assertEqual(info["license"], "GPL-2.0-only")
                self.assertEqual(info["firmware_count"], 0)
            for change, bad_abi in (({}, [*abi[:2], "bin", fullpath]), ({}, [*abi[:3], not fullpath]),
                                    ({"license": "MIT"}, abi), ({"supports_no_game": False}, abi),
                                    ({"firmware": [dict(name="bios.bin", required=True)]}, abi)):
                with self.assertRaises(ValueError):
                    release.render_info(meta | change, *args, bad_abi)

    def test_dc_rejects_missing_or_invalid_workspace_license(self):
        for manifest in ("", "[workspace]\npackage=false", '[workspace.package]\nlicense="MIT"'):
            self.write("Cargo.toml", manifest)
            with self.subTest(manifest=manifest), self.assertRaisesRegex(ValueError, "GPL-2.0-only"):
                release.release_notices.required(self.src, release.DC)

    def test_dc_needs_gpl_and_flycast_notices(self):
        for name in ("LICENSE", "NOTICE-Retroflux", *release_notices.PROVENANCE["retroflux-dc"]):
            self.write(name, name)
        with self.assertRaisesRegex(ValueError, "GPL-2.0-only"):
            release.notices(self.src, "retroflux-dc")
        self.write("Cargo.toml", '[workspace.package]\nlicense="GPL-2.0-only"')
        files = release.notices(self.src, "retroflux-dc")
        for name in ("LICENSE", "NOTICE-Retroflux", "notices/PLAN.md", "notices/docs/arm7.md"):
            self.assertIn(name, files)
        (self.src / "NOTICE-Retroflux").unlink()
        with self.assertRaises(FileNotFoundError):
            release.notices(self.src, "retroflux-dc")

    def test_ng_preserves_verbatim_terms_and_component_notices(self):
        for name in ("LICENSE-Genesis-Plus-GX.txt", "NOTICE-Genesis-source.md", "NOTICE-Retroflux",
                     "docs/reference.md", "docs/cpu-traces.md", "src/m68k/NOTICE"):
            self.write(name, name)
        self.write("src/z80.rs", "/* Copyright Juergen Buchmueller */")
        for path in ("ym", "ym/adpcm", "ym/psg", "ym/fm", "ym/fm/operator"):
            self.write(f"src/mvs/{path}.rs", f"//! Copyright (C) credits for {path}\n\nmod code;")
        original = b"Copyright \xa9 Team FB Neo\r\n"
        (self.src / "LICENSE-FBNeo").write_bytes(original)
        with self.assertRaisesRegex(ValueError, "LICENSE-FBNeo"):
            release_notices.collect(self.src, "retroflux-ng")
        with patch.object(release_notices, "FBNEO_SHA256", hashlib.sha256(original).hexdigest()):
            release_notices.collect(self.src, "retroflux-ng")
        files = release.notices(self.src, "retroflux-ng")
        self.assertEqual(files["LICENSE-FBNeo"].read_bytes(), original)
        self.assertIn("notices/src/m68k/NOTICE", files)
        self.assertIn("Juergen Buchmueller", files["notices/NOTICE-Z80"].read_text())
        self.assertIn("credits for ym/adpcm", files["notices/NOTICE-YM2610"].read_text())
        self.assertIn("docs/reference.md", files["notices/docs/reference.md"].read_text())
        (self.src / "src/m68k/NOTICE").unlink()
        with self.assertRaises(FileNotFoundError):
            release.notices(self.src, "retroflux-ng")

    def test_pico_requires_png_and_both_port_notices(self):
        meta = dict(id="retroflux_pico", expected_name="retroflux-pico",
                    display_name="PICO-8 (retroflux-pico)", systemname="PICO-8",
                    license="Unspecified (see notices)", supports_no_game=False, savestate=True)
        args = meta, "retroflux-pico", "0.1.0", "linux-x86_64"
        abi = ["retroflux-pico", "0.1.0", "png", False]
        info = release.render_info(*args, abi)
        self.assertIn(b'supported_extensions = "png"', info)
        abi[2] = "p8"
        with self.assertRaisesRegex(ValueError, "extensions"):
            release.render_info(*args, abi)
        self.write("Cargo.toml", '[workspace.package]\nversion="0.1.0"')
        self.write("libretro/core-info.toml", 'license = "Unspecified (see notices)"')
        self.write("NOTICE-FAKE-08", "port")
        with self.assertRaises((ValueError, FileNotFoundError)):
            release.notices(self.src, "retroflux-pico")
        self.write("NOTICE-Retroflux", "sdk")
        files = release.notices(self.src, "retroflux-pico")
        for name in ("NOTICE-FAKE-08", "NOTICE-Retroflux"):
            self.assertIn(name, files)

    def test_p8_mit_release_includes_license_and_upstream_notices(self):
        meta = dict(id="retroflux_p8", expected_name="retroflux-p8",
                    display_name="PICO-8 (retroflux-p8)", systemname="PICO-8",
                    license="MIT", supports_no_game=False, savestate=True)
        abi = [release.P8, "0.1.2", "png", False]
        info = release.render_info(meta, release.P8, "0.1.2", "linux-x86_64", abi)
        self.assertIn(b'license = "MIT"', info)
        with self.assertRaisesRegex(ValueError, "license"):
            release.render_info(dict(meta, license="Unspecified (see notices)"),
                                release.P8, "0.1.2", "linux-x86_64", abi)
        self.write("Cargo.toml", '[workspace.package]\nversion="0.1.2"\nlicense="MIT"')
        self.write("libretro/core-info.toml", 'license = "MIT"')
        self.write("NOTICE-FAKE-08", "port")
        self.write("NOTICE-Retroflux", "sdk")
        with self.assertRaises((ValueError, FileNotFoundError)):
            release.notices(self.src, release.P8)
        self.write("LICENSE", "MIT")
        files = release.notices(self.src, release.P8)
        for name in ("LICENSE", "NOTICE-FAKE-08", "NOTICE-Retroflux"):
            self.assertIn(name, files)

    def test_p8_rejects_incomplete_or_inconsistent_license_metadata(self):
        self.write("NOTICE-FAKE-08", "port")
        self.write("NOTICE-Retroflux", "sdk")
        self.write("LICENSE", "MIT")
        for manifest, info in (
                ('[workspace.package]\nlicense="MIT"', 'license="MIT"'),
                ('[workspace]\npackage=false', 'license="MIT"'),
                ('[workspace.package]\nversion="0.1.2"\nlicense="MIT"', ''),
                ('[workspace.package]\nversion="0.1.2"\nlicense="ISC"', 'license="MIT"'),
                ('[workspace.package]\nversion="0.1.1"\nlicense="MIT"', 'license="Unspecified (see notices)"')):
            with self.subTest(manifest=manifest, info=info):
                self.write("Cargo.toml", manifest)
                self.write("libretro/core-info.toml", info)
                with self.assertRaisesRegex(ValueError, "P8"):
                    release.notices(self.src, release.P8)

    def test_release_savestate_features_require_a_known_level_and_states(self):
        meta = tomllib.loads(PSX)
        args = (release.PSX, VERSION, "linux-x86_64", [release.PSX, VERSION, "chd|cue|bin", True])
        for level in ("basic", "serialized", "deterministic"):
            info = release.render_info(dict(meta, savestate_features=level), *args)
            self.assertEqual(tomllib.loads(info.decode())["savestate_features"], level)
        for level in ("unknown", True, ["basic"]):
            with self.assertRaisesRegex(ValueError, "savestate_features"):
                release.render_info(dict(meta, savestate_features=level), *args)
        with self.assertRaisesRegex(ValueError, "capabilities"):
            release.render_info(dict(meta, savestate=False, savestate_features="basic"), *args)

    def test_psx_playlists_follow_target_support_not_cross_build_host(self):
        meta = tomllib.loads(PSX)
        abi = [release.PSX, VERSION, "chd|cue|bin|m3u", True]
        for target in ("macos-arm64", "linux-x86_64", "linux-armv7", "android-arm64"):
            with self.subTest(target=target):
                info = release.render_info(meta, release.PSX, VERSION, target, abi)
                expected = "chd|bin" if target == "android-arm64" else abi[2]
                self.assertEqual(tomllib.loads(info.decode())["supported_extensions"], expected)
        with self.assertRaisesRegex(ValueError, "extensions"):
            release.render_info(meta, release.PSX, VERSION, "windows-x86_64", abi)
        abi[2] = "chd|cue|bin|m3u|zip"
        with self.assertRaisesRegex(ValueError, "extensions"):
            release.render_info(meta, release.PSX, VERSION, "android-arm64", abi)

    def test_psx_builds_include_required_bios_metadata_but_no_bios(self):
        self.build_psx("".join(f"0000 T retro_{name}\n" for name in release.desktop.EXPORTS))
        for target, suffix, extensions in (("linux-x86_64", ".so", "chd|cue|bin"),
                                            ("linux-armv7", ".so", "chd|cue|bin"),
                                            ("android-arm64", "_android.so", "chd|bin")):
            with zipfile.ZipFile(self.out / f"retroflux-psx-0.2.0-{target}.zip") as archive:
                info = tomllib.loads(archive.read("retroflux_psx_libretro.info").decode())
                self.assertEqual(info["supported_extensions"], extensions)
                self.assertEqual(info["firmware_count"], 1)
                self.assertEqual(info["savestate_features"], "basic")
                self.assertEqual(info["firmware0_path"], "scph5501.bin")
                self.assertEqual(info["firmware0_opt"], "false")
                self.assertEqual(info["needs_fullpath"], "true")
                self.assertEqual(info["license"], "GPL-2.0-or-later")
                self.assertEqual(archive.read("REVISION").strip(), b"a" * 40)
                self.assertIn(b"scph5501.bin", archive.read("INSTALL.md"))
                self.assertIn(b"retroflux-psx-0.2.0-source-vendored.tar.gz", archive.read("INSTALL.md"))
                self.assertEqual(set(archive.namelist()), {
                    "retroflux_psx_libretro" + suffix, "retroflux_psx_libretro.info", "REVISION", "INSTALL.md",
                    "COPYING", "NOTICE-Beetle", "LICENSE-profile-tools", "notices/retroflux/LICENSE",
                    "notices/DEPENDENCIES.txt", "notices/vendor/crate/LICENSE-MIT",
                    "notices/vendor/crate/LICENSES/Apache-2.0.txt", "notices/vendor/font/FiraMono-LICENSE",
                    "notices/vendor/retroflux-libretro-sys/libretro.h"})

    def test_frontend_rejects_core_cross_targets_before_building(self):
        self.write("Cargo.toml", '[workspace.package]\nversion="0.2.0"')
        rust = "host: x86_64-unknown-linux-gnu\nrelease: 1.99.0\n"
        with patch("subprocess.check_output", return_value=rust):
            for ndk, sdk in ((self.work / "ndk", None), (None, self.work / "sdk")):
                with self.subTest(ndk=ndk, sdk=sdk), self.assertRaisesRegex(ValueError, "Linux core build"):
                    release.build(self.src, self.out, release.FRONTEND, VERSION, ndk, self.work, sdk)
        self.assertEqual(list(self.out.iterdir()), [])

    def test_windows_frontend_probes_pulse_and_packages_only_dynamic_build(self):
        self.write("Cargo.toml", '[workspace.package]\nversion="0.2.0"')
        self.write("LICENSE", "MIT")
        self.write("crates/retroflux-libretro-sys/libretro.h", "header")
        steps = []

        def command(args, **kwargs):
            if args[0] == "rustc":
                stdout = "host: x86_64-pc-windows-msvc\nrelease: 1.99.0\n"
            elif args[0] == "cargo":
                self.assertIn("--frozen", args)
                self.assertNotIn("--features", args)
                self.assertEqual(list(args[-6:]), ["-p", "retroflux", "-p", "retroflux-lab",
                                                  "-p", "retroflux-pulse-libretro"])
                out = Path(kwargs["env"]["CARGO_TARGET_DIR"]) / "x86_64-pc-windows-msvc/release"
                out.mkdir(parents=True)
                for app in ("retroflux.exe", "retroflux-lab.exe", "retroflux.pdb"):
                    (out / app).write_bytes(b"app")
                pe = bytearray(90)
                pe[:2], pe[60] = b"MZ", 64
                pe[64:70], pe[87], pe[88:] = b"PE\0\0\x64\x86", 0x20, b"\x0b\x02"
                (out / "retroflux_pulse_libretro.dll").write_bytes(pe)
                stdout = None
            elif args[0] == sys.executable:
                stdout = b'["Pulse", "0.2.0", "pulse", false]'
            else:
                self.assertEqual(args[3].name, "retroflux_pulse_libretro.dll")
                if args[1] == "run":
                    self.assertEqual(args[4:], ["--headless", "--frames", "60"])
                steps.append((args[0].name, args[1]))
                stdout = "Frames: 60\n"
            return subprocess.CompletedProcess(args, 0, stdout=stdout, stderr="")

        with patch("subprocess.run", side_effect=command), patch.object(sys, "platform", "win32"):
            release.build(self.src, self.out, release.FRONTEND, VERSION, None, self.work)
        self.assertEqual(steps, [("retroflux-lab.exe", "conformance"), ("retroflux.exe", "run")])
        with zipfile.ZipFile(self.out / "retroflux-0.2.0-windows-x86_64.zip") as archive:
            self.assertIn("retroflux.exe", archive.namelist())
            self.assertIn("retroflux-lab.exe", archive.namelist())
            self.assertEqual([name for name in archive.namelist() if name.endswith(".dll")],
                             ["Cores/retroflux_pulse_libretro.dll"])
            install = archive.read("INSTALL.md")
            self.assertIn(rb".\retroflux.exe ui ROOT", install)
            self.assertIn(rb".\retroflux.exe run --core .\Cores/retroflux_pulse_libretro.dll --headless --frames 60", install)
            self.assertNotIn(b"Omit --headless", install)
            self.assertNotIn("retroflux.pdb", archive.namelist())

    def test_default_build_ignores_existing_profiles(self):
        self.write("libretro/pgo.txt.gz", "not a profile")
        symbols = "".join(f"0000 T retro_{name}\n" for name in release.desktop.EXPORTS)
        with patch.object(release, "pgo") as pgo, patch.object(release_source, "pgo") as source_pgo:
            self.build_psx(symbols)
            self.assertEqual(pgo.mock_calls, [])
            self.assertEqual(source_pgo.mock_calls, [])

    def test_reserved_target_override_is_rejected_only_with_opt_in(self):
        self.write("libretro/pgo-x86_64-unknown-linux-gnu.txt.gz", "profile")
        with self.assertRaisesRegex(ValueError, "shared profile"):
            self.build_psx("", ["-Cprofile-use=play"])
        self.assertEqual(list(self.out.iterdir()), [])

    def test_opt_in_requires_a_profile_and_matching_instructions(self):
        args = self.src, self.out, release.PSX, VERSION, None, self.work
        with self.assertRaisesRegex(ValueError, "no play profile"):
            release.build(*args, use_pgo=True)
        self.write("libretro/pgo.txt.gz", "profile")
        release_source.add_instructions(self.src, release.PSX)
        with self.assertRaisesRegex(ValueError, "REBUILD"):
            release.build(*args, use_pgo=True)
        release_source.add_instructions(self.src, release.PSX, use_pgo=True)
        with self.assertRaisesRegex(ValueError, "REBUILD"):
            release.build(*args)

    def test_only_matching_target_uses_profile_and_cargo_overrides(self):
        self.write(f"libretro/pgo-{release.ARMV7}.txt.gz", "profile")
        symbols = "".join(f"0000 T retro_{name}\n" for name in release.desktop.EXPORTS)
        output = StringIO()
        with patch.object(release.pgo, "rustflags", return_value=["-Cprofile-use=play"]) as flags, \
                patch.object(release.pgo, "check") as check, redirect_stdout(output):
            self.build_psx(symbols, ["-Cprofile-use=play"], only=release.ARMV7)
        flags.assert_called_once()
        check.assert_called_once()
        for triple in ("x86_64-unknown-linux-gnu", release.desktop.ANDROID):
            self.assertIn(f"{triple}: no matching play profile", output.getvalue())

    def test_every_target_is_built_with_the_play_profile(self):
        self.write("libretro/pgo.txt.gz", "profile")
        triples = []

        def flags(_, triple, env, work):
            triples.append(triple)
            return ["-Cprofile-use=play"]

        symbols = "".join(f"0000 T retro_{name}\n" for name in release.desktop.EXPORTS)
        with patch.object(release.pgo, "rustflags", flags), patch.object(release.pgo, "check") as check:
            self.build_psx(symbols, ["-Cprofile-use=play"])
        self.assertEqual(sorted(triples), ["aarch64-linux-android", "armv7-unknown-linux-gnueabihf",
                                           "x86_64-unknown-linux-gnu"])
        self.assertEqual({call.args[3]: call.kwargs["required"] for call in check.call_args_list},
                         {triple: triple == "x86_64-unknown-linux-gnu" for triple in triples})

    def test_stale_play_profile_stops_the_release(self):
        self.write("libretro/pgo.txt.gz", "profile")
        with patch.object(release.pgo, "rustflags", return_value=["-Cprofile-use=play"]), \
                patch.object(release.pgo, "check", side_effect=ValueError("out of date")):
            with self.assertRaisesRegex(ValueError, "out of date"):
                self.build_psx("", ["-Cprofile-use=play"])
        self.assertEqual(list(self.out.iterdir()), [])

    def test_bad_android_exports_roll_back_native_zip(self):
        with self.assertRaisesRegex(ValueError, "retro_run"):
            self.build_psx("         U retro_run\n")
        self.assertEqual(list(self.out.iterdir()), [])

    def test_invalid_source_rejected_before_build(self):
        for product, version in ((release.FRONTEND, VERSION), (release.PSX, "0.2.1")):
            with self.assertRaisesRegex(ValueError, "product or version"):
                release.validate_source(self.src, self.out, product, version)
        self.write("REVISION", "short")
        with self.assertRaisesRegex(ValueError, "REVISION"):
            release.validate_source(self.src, self.out, release.PSX, VERSION)

    def test_refuse_mismatched_core_or_optional_psx_bios(self):
        for old, new in (("required = true", "required = false"), ("scph5501", "scph5500"),
                         ("GPL-2.0-or-later", "GPL-2.0-only"), ("retroflux_psx", "retroflux_gb")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                release.render_info(tomllib.loads(PSX.replace(old, new)), release.PSX, VERSION,
                                    "windows-x86_64", [release.PSX, VERSION, "chd|bin", True])

    def test_genesis_cd_export_lists_all_optional_firmware_and_keeps_old_tags_rebuildable(self):
        names = ("bios_CD_U.bin", "bios_CD_J.bin", "bios_CD_E.bin", "ggenie.bin",
                 "areplay_32k.bin", "areplay_64k.bin", "sk.bin", "sk2chip.bin")
        meta = dict(id="retroflux_genesis", expected_name=release.GENESIS, display_name="Genesis",
                    systemname="Genesis", license=release.LICENSES[release.GENESIS],
                    supports_no_game=True, savestate=True)
        args = release.GENESIS, "0.3.0", "android-arm64"
        abi = [release.GENESIS, "0.3.0", "md|chd|cue|m3u", True]
        files = [dict(name=n, description=f"ROM {i}", required=False) for i, n in enumerate(names)]
        info = tomllib.loads(release.render_info(meta | dict(firmware=files), *args, abi).decode())
        self.assertEqual(info["needs_fullpath"], "true")
        self.assertEqual(info["firmware_count"], len(files))
        for i, name in enumerate(names):
            self.assertEqual(info[f"firmware{i}_path"], name)
            self.assertEqual(info[f"firmware{i}_desc"], f"ROM {i}")
            self.assertEqual(info[f"firmware{i}_opt"], "true")
        for bad in ([], files[:-1], files[:-1] + [files[0]], files[:-1] + [files[-1] | dict(required=True)]):
            with self.assertRaises(ValueError):
                release.render_info(meta | dict(firmware=bad), *args, abi)
        prior = release.render_info(meta, release.GENESIS, "0.2.1", "macos-arm64",
                                    [release.GENESIS, "0.2.1", "md|gg|sms", False])
        self.assertEqual(tomllib.loads(prior.decode())["firmware_count"], 0)

    def test_genesis_requires_license_and_discloses_redistribution_terms(self):
        self.write("LICENSE-Genesis-Plus-GX.txt", "license")
        with self.assertRaises(FileNotFoundError):
            release.notices(self.src, release.GENESIS)
        self.write("NOTICE-Genesis-Plus-GX.md", "notice")
        files = release.notices(self.src, release.GENESIS)
        self.assertIn("LICENSE-Genesis-Plus-GX.txt", files)
        doc = release.install(release.GENESIS, VERSION, "windows-x86_64", "retroflux_genesis_libretro.dll")
        self.assertIn(b"No sale or commercial use", doc)
        self.assertIn(b"complete corresponding source", doc)

    def test_executable_modes_and_no_overwrite(self):
        path = self.out / "frontend.zip"
        with ExitStack() as rollback:
            release.write_zip(path, {"retroflux": b"app", "retroflux-lab": b"lab", "LICENSE": b"MIT"}, rollback)
            rollback.pop_all()
        with self.assertRaises(FileExistsError), ExitStack() as rollback:
            release.write_zip(path, {}, rollback)
        with zipfile.ZipFile(path) as archive:
            for name in ("retroflux", "retroflux-lab"):
                self.assertEqual(archive.getinfo(name).external_attr >> 16 & 0o777, 0o755)
            self.assertEqual(archive.getinfo("LICENSE").external_attr >> 16 & 0o777, 0o644)


if __name__ == "__main__":
    unittest.main()
