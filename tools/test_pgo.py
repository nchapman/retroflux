# SPDX-License-Identifier: MIT
"""Checks for play profiles, including a real build of a tiny core."""

import contextlib
import gzip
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

    def test_paths_never_reach_the_stored_profile(self):
        with self.assertRaisesRegex(ValueError, "path"):
            pgo.neutral(profile(("/Users/someone/core.rs;f", 1, 1)), set())
        called = profile(("f", 1, 1)).replace("\n\n", "\n/Users/someone/core.rs;g:1\n\n")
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

    def test_a_target_can_have_its_own_profile(self):
        host = pgo.rust()[1]
        shared, own = self.src / pgo.PROFILE, self.src / pgo.own_profile(host)
        self.assertEqual(pgo.profile_path(self.src, host), shared)
        core = Path(self.run_quietly(lambda *a: print(pgo.instrumented(a[0], host, *a[1:]))).strip())
        raw = self.src / "play.profraw"
        subprocess.run([sys.executable, "-c", f"import ctypes; ctypes.CDLL({str(core)!r}).retro_run()"],
                       check=True, env=dict(self.env, LLVM_PROFILE_FILE=str(raw)))
        with contextlib.redirect_stdout(io.StringIO()):
            pgo.store(own, [raw], host)
        self.assertEqual(pgo.profile_path(self.src, host), own)
        self.assertEqual(pgo.profile_path(self.src, "other-unknown-none"), shared)
        self.assertIn("100.0%", self.run_quietly(pgo.check))
        with self.assertRaisesRegex(ValueError, "remove it to record"):
            self.run_quietly(pgo.record, "local.toml", [])
        self.source("match n % 7 { 0 => n / 3, 1 | 2 if n > 9 => n * 2, _ => n + 1 }")
        with self.assertRaisesRegex(ValueError, "instrument"):
            self.run_quietly(pgo.check, required=False)

    def test_flags_in_a_cargo_config_are_never_dropped(self):
        self.write(".cargo/config.toml", '[build]\nrustflags = ["--cfg", "needed"]\n')
        self.source('#[cfg(not(needed))] compile_error!("flag dropped"); n + 1')
        self.run_quietly(pgo.build)
        with self.assertRaisesRegex(ValueError, "set RUSTFLAGS"):
            self.run_quietly(pgo.record, "local.toml", [])

    def test_a_stripped_core_still_gets_its_ids(self):
        env = dict(self.env, RUSTFLAGS="-Cstrip=symbols")
        ids = pgo.crate_ids(self.src, pgo.rust()[1], env, self.work)
        self.assertIn(("tiny_libretro", pgo.DEPENDENCY), ids)

    def test_recording_nothing_is_an_error(self):
        self.write("tools/lab.sh", "exit 0\n")
        with self.assertRaisesRegex(ValueError, "recorded nothing"):
            self.run_quietly(pgo.record, "local.toml", [])
        self.assertFalse((self.src / pgo.PROFILE).exists())

    def test_the_release_profile_must_use_one_module_per_crate(self):
        self.write("Cargo.toml", '[package]\nname = "tiny"\n')
        with self.assertRaisesRegex(ValueError, "codegen-units"):
            pgo.product(self.src)


if __name__ == "__main__":
    unittest.main()
