import hashlib
import os
import struct
import subprocess
import sys
import unittest
import zipfile
from pathlib import Path
from tempfile import TemporaryDirectory


STEM = "retroflux_nes_libretro"
INFO = b'''display_name = "Nintendo - Nintendo Entertainment System (Retroflux NES)"
corename = "Retroflux NES"
display_version = "0.1.0"
categories = "Emulator"
systemname = "Nintendo Entertainment System"
license = "GPL-2.0-only"
supported_extensions = "nes"
needs_fullpath = "false"
supports_no_game = "false"
savestate = "true"
savestate_features = "basic"
firmware_count = 0
'''
MACH = bytes.fromhex("cffaedfe 0c000001 00000000 06000000") + bytes(16)


def elf(machine, *alignments):
    """A shared library header, with one LOAD segment for each alignment."""
    header = bytearray(64)
    header[:7] = b"\x7fELF\x02\x01\x01"
    header[16:20] = bytes([3, 0, machine, 0])
    struct.pack_into("<Q", header, 32, 64)  # e_phoff
    struct.pack_into("<HH", header, 54, 56, len(alignments))  # e_phentsize, e_phnum
    return bytes(header) + b"".join(
        struct.pack("<II6Q", 1, 5, 0, 0, 0, 0, 0, alignment) for alignment in alignments)


def checksums(files):
    return b"".join(
        f"{hashlib.sha256(data).hexdigest()}  {name}\n".encode()
        for name, data in sorted(files.items())
    )


class PackageCore(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.notices = self.root / "notices"
        self.notices.mkdir()
        self.inputs = {
            STEM + ".dylib": MACH,
            STEM + ".info": INFO,
            "LICENSE": b"core license",
            "NOTICE": b"attribution",
            "LICENSE-SDK": b"sdk license",
            "notices/example-v0.1.0-LICENSE-MIT": b"dependency license",
        }
        for name, data in self.inputs.items():
            (self.root / name).write_bytes(data)

    def invoke(self, error=None, *, existing=False, launcher=None, **options):
        flags = dict(core=STEM + ".dylib", info=STEM + ".info", version="0.1.0",
                     target="macos-arm64", license="LICENSE", notice="NOTICE",
                     notices_dir="notices", output_dir="out")
        flags.update(options)
        command = launcher or [sys.executable, "-B", str(Path(__file__).resolve().with_name("package_core.py"))]
        for key, value in flags.items():
            command.extend(["--" + key.replace("_", "-"), value])
        result = subprocess.run(command + ["--notice", "LICENSE-SDK"], cwd=self.root,
                                capture_output=True, text=True)
        out = self.root / flags["output_dir"]
        if error:
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn(error, result.stderr)
            self.assertEqual(out.exists(), existing)
        else:
            self.assertEqual(result.returncode, 0, result.stderr)
            return out / result.stdout.strip()

    def test_savestate_features_required_exactly_when_states_enabled(self):
        path = self.root / (STEM + ".info")
        missing = INFO.replace(b'savestate_features = "basic"\n', b'')
        path.write_bytes(missing)
        self.invoke("missing .info savestate_features: regenerate with retroflux-lab core-info")
        disabled = missing.replace(b'savestate = "true"', b'savestate = "false"')
        path.write_bytes(disabled)
        self.invoke(output_dir="disabled")
        for level in ("basic", "serialized", "deterministic"):
            data = missing + f'savestate_features = "{level}"\n'.encode()
            path.write_bytes(data)
            with zipfile.ZipFile(self.invoke(output_dir=level)) as package:
                self.assertEqual(package.read(path.name), data)
        for data in (missing + b'savestate_features = "unknown"\n',
                     disabled + b'savestate_features = "basic"\n'):
            path.write_bytes(data)
            self.invoke("savestate_features")

    def test_reproducible_exact_inventory_and_checksums(self):
        (self.root / "private.nes").write_bytes(b"not for distribution")
        source = "retroflux-nes-0.1.0-source-test.tar.gz"
        (self.root / source).write_bytes(b"source archive")
        self.inputs["REVISION"] = b"a" * 40 + b"\n"
        (self.root / "REVISION").write_bytes(self.inputs["REVISION"])
        archive = self.invoke(source=source, revision="REVISION")
        self.assertEqual(archive.name, "retroflux-nes-0.1.0-macos-arm64.zip")
        with zipfile.ZipFile(archive) as package:
            expected = dict(self.inputs, SHA256SUMS=checksums(self.inputs))
            self.assertEqual(package.namelist(), sorted(expected))
            for name, data in expected.items():
                self.assertEqual(package.read(name), data)
        self.assertEqual((archive.parent / "SHA256SUMS").read_bytes(), checksums({
            archive.name: archive.read_bytes(), source: b"source archive",
        }))
        os.utime(self.root / "LICENSE", (1000000000, 1000000000))
        second = self.invoke(output_dir="again", source=source, revision="REVISION")
        self.assertEqual(archive.read_bytes(), second.read_bytes())

    @unittest.skipUnless(os.name == "posix", "requires a file size limit")
    def test_failed_write_leaves_no_zip(self):
        # Limit only the child so a disk-full equivalent cannot affect other tests.
        command = [sys.executable, "-B", "-c", """
import resource, runpy, signal, sys
signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
resource.setrlimit(resource.RLIMIT_FSIZE, (64, 64))
sys.argv = sys.argv[1:]
runpy.run_path(sys.argv[0], run_name='__main__')
""", str(Path(__file__).resolve().with_name("package_core.py"))]
        self.invoke("File too large", launcher=command)

    def test_cargo_names_and_platform_headers(self):
        dll = (b"MZ" + bytes(58) + b"\x40\0\0\0PE\0\0\x64\x86" + bytes(17)
               + b"\x20\x0b\x02")
        for target, prefix, extension, suffix, data in [
            ("linux-x86_64", "lib", ".so", ".so", elf(62)),
            ("android-arm64", "lib", ".so", "_android.so", elf(183, 0x4000, 0x4000)),
            ("windows-x86_64", "", ".dll", ".dll", dll),
            ("macos-arm64", "lib", ".dylib", ".dylib", MACH),
        ]:
            with self.subTest(target=target):
                name = prefix + STEM + extension
                (self.root / name).write_bytes(data)
                archive = self.invoke(core=name, target=target, output_dir=target)
                with zipfile.ZipFile(archive) as package:
                    self.assertEqual(package.read(STEM + suffix), data)
                    self.assertEqual(package.read(STEM + ".info"), INFO)
                self.assertEqual((archive.parent / "SHA256SUMS").read_bytes(),
                                 checksums({archive.name: archive.read_bytes()}))

    def test_android_core_must_load_with_16_kb_pages(self):
        name = "lib" + STEM + ".so"
        options = dict(core=name, target="android-arm64")
        cut = elf(183, 0x4000, 0x4000)[:-1]
        for data in (elf(183, 0x1000), elf(183, 0x4000, 0x1000), elf(183), cut):
            with self.subTest(size=len(data)):
                (self.root / name).write_bytes(data)
                self.invoke("16 KB pages", **options)
        (self.root / name).write_bytes(elf(183, 0x10000))
        self.invoke(**options)

    def test_apk_can_require_every_library_to_support_16_kb_pages(self):
        checker = Path(__file__).with_name("check_android_libraries.py")
        host = self.root / "libretroflux_android.so"
        core = self.root / "libexample_libretro.so"
        host.write_bytes(elf(183, 0x4000))

        def check(*flags):
            return subprocess.run([sys.executable, "-B", checker, *flags, host, core],
                                  capture_output=True, text=True)

        core.write_bytes(elf(183, 0x4000, 0x1000))
        warning = check()
        self.assertEqual(warning.returncode, 0, warning.stderr)
        self.assertIn("warning: " + core.name, warning.stderr)
        failure = check("--require-16k")
        self.assertNotEqual(failure.returncode, 0)
        self.assertIn(core.name, failure.stderr)
        self.assertIn("16 KB pages", failure.stderr)
        for invalid in (elf(62, 0x4000), elf(183), elf(183, 0x4000)[:-1], elf(183, 0x5000)):
            core.write_bytes(invalid)
            self.assertNotEqual(check().returncode, 0)
        core.write_bytes(elf(183, 0x10000, 0x4000))
        self.assertEqual(check("--require-16k").returncode, 0)

    @unittest.skipUnless(sys.platform in ("linux", "darwin"), "Android build hosts")
    def test_android_build_rejects_legacy_override_before_downloading(self):
        tools = Path(__file__).resolve().parent
        (self.root / "tools").mkdir()
        for tool in ("check_android_libraries.py", "package_core.py"):
            (self.root / "tools" / tool).symlink_to(tools / tool)
        core = self.root / "example_libretro_android.so"
        core.write_bytes(elf(183, 0x1000))
        build = tools.parent / "apps/retroflux-android/build.sh"
        result = subprocess.run(["sh", build, "--require-16k", core], cwd=self.root,
                                env=dict(os.environ, ANDROID_HOME=str(self.root)),
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("libexample_libretro.so: expected an Android library linked for 16 KB pages",
                      result.stderr)

    @unittest.skipUnless(sys.platform in ("linux", "darwin"), "Android build hosts")
    def test_android_release_rejects_legacy_bundled_library_before_building(self):
        tools = Path(__file__).resolve().parent
        local = self.root / "tools"
        local.mkdir()
        for tool in ("check_android_libraries.py", "package_core.py"):
            (local / tool).symlink_to(tools / tool)
        (self.root / "example_libretro_android.so").write_bytes(elf(183, 0x1000))
        (local / "fetch-bundled-cores.sh").write_text(
            'mkdir "$2" && cp example_libretro_android.so "$2/"\n')
        build = tools.parent / "apps/retroflux-android/build.sh"
        result = subprocess.run(["sh", build, "--unsigned-release", "0.3.0", "3000", "out.apk"],
                                cwd=self.root, env=dict(os.environ, ANDROID_HOME=str(self.root)),
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("libexample_libretro.so: expected an Android library linked for 16 KB pages",
                      result.stderr)

    def test_reject_mismatched_identifiers_and_wrong_architecture(self):
        self.invoke("--version", version="0.1.0/../2")
        self.invoke("invalid choice", target="other")
        self.invoke("display_version", version="0.1.1")
        self.invoke("expected retroflux_nes_libretro", core="retroflux_gb_libretro.dylib")
        self.invoke("source archive", source="retroflux-gb-0.1.0-source.zip")
        self.invoke("Git commit", revision="NOTICE")
        (self.root / ("lib" + STEM + ".so")).write_bytes(elf(62))
        self.invoke("shared library header", target="android-arm64", core="lib" + STEM + ".so")

    def test_reject_unreviewable_metadata(self):
        for data, error in [
            (INFO.replace(b"Retroflux NES", b"Retroflux GB"), "corename"),
            (INFO.replace(b"license =", b"other ="), "license"),
            (INFO + b'display_version = "0.1.0"\n', "duplicate"),
            (INFO + b'#include "other"\n', "malformed"),
            (INFO.replace(b'"nes"', b'"../game.nes"'), "invalid .info"),
        ]:
            with self.subTest(error=error):
                (self.root / (STEM + ".info")).write_bytes(data)
                self.invoke(error)

    def test_notices_fail_closed(self):
        self.invoke("duplicate", notice="LICENSE-SDK")
        # A root NOTICES file would collide with the notices/ directory on Windows.
        (self.root / "other").mkdir()
        (self.root / "other/NOTICES").write_text("notice")
        self.invoke("duplicate", notice="other/NOTICES")
        for name, data, error in [
            (".env", b"private", "invalid"), ("game.gb", b"private", "invalid"),
            ("NOTICE.bin", b"private", "invalid"), ("NOTICE", b"x\0y", "text"),
            ("LICENSE", b"", "nonempty"), ("COPYING", None, "regular file"),
        ]:
            with self.subTest(name=name):
                path = self.notices / name
                if data is None:
                    path.mkdir()
                    self.invoke(error)
                    path.rmdir()
                else:
                    path.write_bytes(data)
                    self.invoke(error)
                    path.unlink()
        next(self.notices.iterdir()).unlink()
        self.invoke("empty --notices-dir")

    def test_no_symlink_inputs(self):
        try:
            (self.notices / "NOTICE").symlink_to(self.root / "NOTICE")
            (self.root / "linked").symlink_to(self.notices, target_is_directory=True)
        except OSError as error:
            self.skipTest(f"cannot create symlinks: {error}")
        self.invoke("regular file")
        self.invoke("real --notices-dir", notices_dir="linked")

    def test_no_overwriting_previous_outputs(self):
        archive = self.invoke()
        original = archive.read_bytes()
        (self.root / "NOTICE").write_text("replacement")
        self.invoke("already exists", existing=True)
        self.assertEqual(archive.read_bytes(), original)


if __name__ == "__main__":
    unittest.main()
