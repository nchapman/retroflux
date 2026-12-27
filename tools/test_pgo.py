# SPDX-License-Identifier: MIT
"""Checks for play profiles, including a real build of a tiny core."""

import contextlib
import gzip
import hashlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import pgo
import rust_symbols


# From rustc 1.99. `BI_` points at `std`, after the first crate ID.
SYMBOL = ("_RINvNtCsjIpoRzUjyHQ_4core3ptr9drop_glueINtNtNtNtCs1SSuMAdGM58_3std4sync6poison5mutex"
          "10MutexGuardNtNtNtBI_4mpmc5waker5WakerEECs1TegSUsK3Qi_20native_retroflux_psx")


def profile(*functions):
    return pgo.HEADER + "".join(
        f"{name}\n# Func Hash:\n{hash}\n# Num Counters:\n1\n# Counter Values:\n{count}\n\n"
        for name, hash, count in functions)


class Symbols(unittest.TestCase):
    def test_a_crate_id_can_change_length_without_breaking_back_references(self):
        short = rust_symbols.rename(SYMBOL, lambda name, old: 0)
        self.assertEqual(short, "_RINvNtC4core3ptr9drop_glueINtNtNtNtC3std4sync6poison5mutex"
                                "10MutexGuardNtNtNtBv_4mpmc5waker5WakerEEC20native_retroflux_psx")
        original = dict(rust_symbols.crates(SYMBOL))
        self.assertEqual(rust_symbols.rename(short, lambda name, old: original[name]), SYMBOL)

    def test_symbols_that_cannot_be_followed_are_rejected(self):
        for symbol in ("_R", "_RNvC3abc", "_RNvC9abc1f", "_RNvBz_1f", SYMBOL + "junk"):
            with self.subTest(symbol), self.assertRaises(ValueError):
                rust_symbols.rename(symbol, lambda name, old: old)

    def test_base_62_numbers_round_trip(self):
        for number in (0, 1, 62, 63, 3843, 2**64 - 1):
            self.assertEqual(rust_symbols.decode(rust_symbols.encode(number)), number)


class Profiles(unittest.TestCase):
    def test_local_functions_take_the_module_of_the_new_build(self):
        # The hexadecimal module ID and the symbol's base 62 ID are the same number.
        crate = next(iter(rust_symbols.crates("_RNvCs9nT4tT0mP9e_4core1f")))[1]
        text = pgo.neutral(profile((f"core.{crate:x}-cgu.0;_RNvCs9nT4tT0mP9e_4core1f", 5, 7)), set())
        self.assertIn("core.0000000000000000-cgu.0;_RNvC4core1f\n", text)
        translated, kept = pgo.translate(text, {("core", pgo.DEPENDENCY): 0xab})
        self.assertIn("core.00000000000000ab-cgu.0;_RNvCs2J_4core1f\n", translated)
        self.assertEqual(kept, 1)

    def test_a_crate_with_two_versions_is_left_out(self):
        text = pgo.neutral(profile(("_RNvCs1_3dup1f", 1, 1), ("_RNvCs2_3dup1f", 1, 1), ("_RNvCs1_4core1f", 1, 1)), set())
        self.assertEqual(list(pgo.functions(text)), ["_RNvC4core1f"])

    def test_the_standard_librarys_copy_of_a_crate_stays_separate(self):
        own, shared = "_RNvCs1_9hashbrown1f", "_RNvCs2_9hashbrown1f"
        standard = rust_symbols.crates(shared)
        text = pgo.neutral(profile((own, 1, 1), (shared, 1, 1)), standard)
        translated, kept = pgo.translate(text, {("hashbrown", pgo.DEPENDENCY): 3, ("hashbrown", pgo.STANDARD): 4})
        self.assertEqual(sorted(pgo.functions(translated)), ["_RNvCs1_9hashbrown1f", "_RNvCs2_9hashbrown1f"])
        self.assertEqual(kept, 1)

    def test_missing_crates_lower_the_share_by_their_work(self):
        text = profile(("_RNvC4core1f", 1, 30), ("_RNvC4gone1f", 1, 10))
        self.assertEqual(pgo.translate(text, {("core", pgo.DEPENDENCY): 1})[1], 0.75)

    def test_invalid_function_records_are_profile_errors(self):
        for branch, counters, values in ((1, 2, "3"), (1, 0, ""), (1, -1, ""), (1, "x", "1"),
                                         (1, 1, "-1"), (1, 1, 2**64), (-1, 1, "1"), (2**64, 1, "1")):
            with self.subTest(branch=branch, counters=counters, values=values):
                text = profile(("f", branch, values)).replace("# Num Counters:\n1", f"# Num Counters:\n{counters}")
                with self.assertRaisesRegex(ValueError, "profile"):
                    pgo.share(text, b"")
        with self.assertRaisesRegex(ValueError, "profile"):
            pgo.translate(pgo.HEADER + "f\n# Func Hash:\n1", {})

    def test_paths_never_reach_the_stored_profile(self):
        with self.assertRaisesRegex(ValueError, "path"):
            pgo.neutral(profile(("/example/core.rs;f", 1, 1)), set())
        called = profile(("f", 1, 1)).replace("\n\n", "\n/example/core.rs;g:1\n\n")
        with self.assertRaisesRegex(ValueError, "path"):
            pgo.neutral(called, set())

    def test_target_flags_from_the_environment_are_kept(self):
        src = Path(__file__).resolve().parent
        env = {"CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_RUSTFLAGS": "-Ctarget-cpu=cortex-a7 -Cx"}
        self.assertEqual(pgo.configured(src, env, "armv7-unknown-linux-gnueabihf"), ["-Ctarget-cpu=cortex-a7", "-Cx"])
        self.assertEqual(pgo.configured(src, dict(env, CARGO_HOME="/none"), "aarch64-linux-android"), [])
        self.assertEqual(pgo.configured(src, dict(env, CARGO_ENCODED_RUSTFLAGS="-Ca b\x1f-Cc"),
                                        "armv7-unknown-linux-gnueabihf"), ["-Ca b", "-Cc"])


class Core(unittest.TestCase):
    """Record, build and check a core that has no dependencies."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.src = Path(tmp.name).resolve()
        self.work = self.src / "target/pgo"
        self.work.mkdir(parents=True)
        self.env = {key: value for key, value in os.environ.items() if not key.startswith("CARGO_")
                    and key != "RUSTFLAGS"}
        self.write("Cargo.toml", '[workspace]\nmembers = ["libretro"]\n[package]\nname = "tiny"\n'
                   'edition = "2024"\n[profile.release]\nlto = "fat"\ncodegen-units = 1\n')
        self.source('if n % 3 == 0 { n / 3 } else { n + 1 }')
        self.write("libretro/Cargo.toml", '[package]\nname = "tiny-libretro"\nedition = "2024"\n[lib]\n'
                   'crate-type = ["cdylib"]\n[dependencies]\ntiny = { path = ".." }\n')
        self.write("libretro/src/lib.rs", '#[unsafe(no_mangle)]\npub extern "C" fn retro_run() -> u32 {\n'
                   '    (0..1000).map(tiny::step).fold(0, u32::wrapping_add)\n}\n')
        # Stands in for Lab: run the candidate that the local file names.
        self.write("tools/lab.sh", 'python3 -c "import ctypes, sys, tomllib\n'
                   "paths = tomllib.load(open(sys.argv[1], 'rb'))['paths']\n"
                   "assert paths['firmware'] == {'a b.bin': 'x'}\n"
                   'ctypes.CDLL(paths[\'candidate\']).retro_run()" "$2"\n')
        self.write("local.toml", '[paths]\ncandidate = "unused"\n[paths.firmware]\n"a b.bin" = "x"\n')
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.src, check=True, capture_output=True)

    def write(self, name, text):
        path = self.src / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def source(self, body):
        self.write("src/lib.rs", f"#[inline(never)]\npub fn step(n: u32) -> u32 {{\n    {body}\n}}\n")

    def run_quietly(self, function, *args, **kwargs):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            function(self.src, self.env, self.work, *args, **kwargs)
        return out.getvalue()

    def test_a_recorded_profile_is_used_until_the_source_changes(self):
        self.assertEqual(pgo.rustflags(self.src, pgo.rust()[1], self.env, self.work), [])
        self.run_quietly(pgo.record, "local.toml", [])
        stored = gzip.decompress((self.src / pgo.PROFILE).read_bytes()).decode()
        self.assertIn("4tiny4step\n", stored)
        self.assertIn("100.0%", self.run_quietly(pgo.check))
        flags = pgo.rustflags(self.src, pgo.rust()[1], self.env, self.work)
        used = Path(flags[0].removeprefix("-Cprofile-use="))
        self.assertIn("4tiny4step\n", pgo.as_text([used]))
        built = Path(self.run_quietly(pgo.build).strip())
        self.assertEqual(built.parent, self.src / "target/release")
        self.assertNotIn(b"__llvm_profile", built.read_bytes())

        self.source("match n % 7 { 0 => n / 3, 1 | 2 if n > 9 => n * 2, _ => n + 1 }")
        with self.assertRaisesRegex(ValueError, "out of date"):
            self.run_quietly(pgo.check)
        self.assertIn("0.0%", self.run_quietly(pgo.check, required=False))

    def test_check_counts_unnamed_and_changed_work_against_the_original_total(self):
        triple = "x86_64-pc-windows-msvc"
        core = self.work / "tiny.dll"
        (core.parent / "deps").mkdir()
        key = hashlib.md5(b"same", usedforsecurity=False).digest()[:8]
        (core.parent / "deps/tiny.o").write_bytes(key + (1).to_bytes(8, "little"))
        shared = self.src / pgo.PROFILE
        with patch.object(pgo, "instrumented", return_value=core), patch.object(pgo, "crate_ids", return_value={}):
            text = profile(("same", 1, 72), ("changed", 1, 18), ("_RNvC4gone1f", 1, 10))
            shared.write_bytes(gzip.compress(text.encode()))
            self.assertIn("72.0%", self.run_quietly(pgo.check, triple, required=False))
            with self.assertRaisesRegex(ValueError, "out of date.*pgo:record"):
                self.run_quietly(pgo.check, triple)

            text = profile(("same", 1, 80), ("_RNvC4gone1f", 1, 20))
            shared.write_bytes(gzip.compress(text.encode()))
            self.assertIn("80.0%", self.run_quietly(pgo.check, triple, required=False))
            with self.assertRaisesRegex(ValueError, "80%.*named.*pgo:record"):
                self.run_quietly(pgo.check, triple)
            shared.rename(self.src / pgo.own_profile(triple))
            with self.assertRaisesRegex(ValueError, "80%.*named.*instrument"):
                self.run_quietly(pgo.check, triple, required=False)

    def test_virtual_workspace_is_not_a_core(self):
        self.write("Cargo.toml", "[workspace]\n")
        with self.assertRaisesRegex(ValueError, "core"):
            pgo.product(self.src)

    def test_shared_only_target_rejects_an_existing_override(self):
        (self.src / pgo.own_profile(pgo.SHARED_ONLY)).touch()
        with self.assertRaisesRegex(ValueError, "always uses the shared profile"):
            pgo.profile_path(self.src, pgo.SHARED_ONLY)

    def test_stored_rejects_truncated_archives(self):
        path = self.src / pgo.PROFILE
        path.write_bytes(gzip.compress(pgo.HEADER.encode())[:-1])
        with self.assertRaisesRegex(ValueError, "profile"):
            pgo.stored(self.src, "target", self.env, self.work)

    def test_stored_limits_expanded_size(self):
        path = self.src / pgo.PROFILE
        path.write_bytes(gzip.compress(b"x" * 1024**2) * 33)
        with self.assertRaisesRegex(ValueError, "profile.*large"):
            pgo.stored(self.src, "target", self.env, self.work)

    @patch.object(pgo, "SHARED_ONLY", "another-target")
    def test_a_target_can_have_its_own_profile(self):
        host = pgo.rust()[1]
        shared, own = self.src / pgo.PROFILE, self.src / pgo.own_profile(host)
        self.assertEqual(pgo.profile_path(self.src, host), shared)
        core = Path(self.run_quietly(lambda *a: print(pgo.instrumented(a[0], host, *a[1:]))).strip())
        raw = self.src / "play.profraw"
        subprocess.run([sys.executable, "-c", f"import ctypes; ctypes.CDLL({str(core)!r}).retro_run()"],
                       check=True, env=dict(self.env, LLVM_PROFILE_FILE=str(raw)))
        with patch.object(pgo, "MAX_PROFILE_BYTES", 16):
            with self.assertRaisesRegex(ValueError, "too large"):
                pgo.store(own, [raw], host)
        self.assertFalse(own.exists())
        with contextlib.redirect_stdout(io.StringIO()):
            pgo.store(own, [raw], host)
        self.assertEqual(pgo.profile_path(self.src, host), own)
        self.assertEqual(pgo.profile_path(self.src, "other-unknown-none"), shared)
        self.assertIn("100.0%", self.run_quietly(pgo.check))
        with self.assertRaisesRegex(ValueError, "remove it to record"):
            self.run_quietly(pgo.record, "local.toml", [])
        self.source("match n % 7 { 0 => n / 3, 1 | 2 if n > 9 => n * 2, _ => n + 1 }")
        with self.assertRaisesRegex(ValueError, "pgo.py instrument"):
            self.run_quietly(pgo.check, required=False)

    def test_flags_in_a_cargo_config_are_never_dropped(self):
        self.write(".cargo/config.toml", '[build]\nrustflags = ["--cfg", "needed"]\n')
        self.source('#[cfg(not(needed))] compile_error!("flag dropped"); n + 1')
        self.run_quietly(pgo.build)
        with self.assertRaisesRegex(ValueError, "set RUSTFLAGS"):
            self.run_quietly(pgo.record, "local.toml", [])

    def test_cargo_flag_precedence_and_combined_target_config(self):
        env = {"CARGO_BUILD_RUSTFLAGS": "--cfg fallback", "CARGO_HOME": str(self.src / "home")}
        self.assertEqual(pgo.configured(self.src, env, "tiny"), ["--cfg", "fallback"])
        env["CARGO_TARGET_TINY_RUSTFLAGS"] = "--cfg target"
        self.assertEqual(pgo.configured(self.src, env, "tiny"), ["--cfg", "target"])
        self.write(".cargo/config.toml", '[target.\'cfg(unix)\']\nrustflags = ["--cfg", "also"]\n')
        with self.assertRaisesRegex(ValueError, "set RUSTFLAGS"):
            pgo.configured(self.src, env, "tiny")
        env["RUSTFLAGS"] = "--cfg explicit"
        self.assertEqual(pgo.configured(self.src, env, "tiny"), ["--cfg", "explicit"])

    def test_build_dependency_does_not_hide_the_runtime_crate_id(self):
        for name, extra in (("Cargo.toml", '[features]\nbuild-only = []\n'),
                            ("libretro/Cargo.toml", '[build-dependencies]\ntiny = { path = "..", features = ["build-only"] }\n')):
            self.write(name, (self.src / name).read_text() + extra)
        self.write("libretro/build.rs", "fn main() { tiny::step(1); }\n")
        ids = pgo.crate_ids(self.src, pgo.rust()[1], self.env, self.work)
        self.assertIn(("tiny", pgo.DEPENDENCY), ids)

    def test_a_stripped_core_still_gets_its_ids(self):
        env = dict(self.env, RUSTFLAGS="-Cstrip=symbols")
        ids = pgo.crate_ids(self.src, pgo.rust()[1], env, self.work)
        self.assertIn(("tiny_libretro", pgo.DEPENDENCY), ids)

    def test_recording_nothing_is_an_error(self):
        self.write("tools/lab.sh", "exit 0\n")
        with self.assertRaisesRegex(ValueError, "recorded nothing"):
            self.run_quietly(pgo.record, "local.toml", [])
        self.assertFalse((self.src / pgo.PROFILE).exists())

    def test_record_command_preserves_suite_arguments(self):
        launcher = (self.src / "tools/lab.sh").read_text()
        self.write("tools/lab.sh", 'printf "%s\\n" "$@" > args.txt\n' + launcher)
        for separator in ([], ["--"]):
            cases = ["--suite", "ntsc", "--jobs", "2"]
            subprocess.run([sys.executable, "-B", pgo.__file__, "record", "--local", "local.toml",
                            *separator, *cases], cwd=self.src, env=self.env, check=True)
            args = (self.src / "args.txt").read_text().splitlines()
            self.assertEqual(args[2:], ["suite", "run", *cases])

    def test_plain_workspace_can_opt_in_without_changing_its_release_profile(self):
        manifest = (self.src / "Cargo.toml").read_text().split("[profile.release]")[0]
        self.write("Cargo.toml", manifest)
        self.run_quietly(pgo.record, "local.toml", [])
        self.assertIn("100.0%", self.run_quietly(pgo.check))
        self.assertTrue(Path(self.run_quietly(pgo.build).strip()).is_file())
        self.assertEqual((self.src / "Cargo.toml").read_text(), manifest)


if __name__ == "__main__":
    unittest.main()
