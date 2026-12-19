"""Offline checks for the v0.1.0 candidate builder."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import build_binaries as builder


class CandidateTests(unittest.TestCase):
    def test_mismatched_archive_is_rejected_before_extraction(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / "retroflux-0.1.0-source.tar.gz"
            archive.write_bytes(b"not an approved source archive")
            with self.assertRaisesRegex(ValueError, "source checksum mismatch: retroflux-"):
                builder.unpack(root, root)
            self.assertEqual(list(root.iterdir()), [archive])

    def test_stalled_tool_has_a_deadline(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(subprocess.TimeoutExpired):
                builder.run(sys.executable, "-c", "import threading; threading.Event().wait(5)",
                            cwd=tmp, timeout=0.1)

    def test_existing_candidate_is_never_replaced(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "previous"
            out.mkdir()
            marker = out / "SHA256SUMS"
            marker.write_bytes(b"previous checksums")
            result = subprocess.run([sys.executable, "-B", builder.__file__, "--output", out,
                                     "--sources", tmp], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("choose a new --output", result.stderr)
            self.assertEqual(marker.read_bytes(), b"previous checksums")

    def test_android_requires_defined_text_symbols_not_names_alone(self):
        symbols = "".join(f"0000000000001000 T retro_{name}\n" for name in builder.EXPORTS)
        builder.check_exports(symbols)
        for kind in ("U", "D", "t"):
            with self.subTest(kind=kind), self.assertRaisesRegex(ValueError, "retro_run"):
                builder.check_exports(symbols.replace(" T retro_run", f" {kind} retro_run"))

    def test_manifest_covers_the_staged_files_and_distinguishes_static_checks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            name = "retroflux_gb_libretro_android.so"
            (root / name).write_bytes(b"candidate")
            revisions = {"retroflux-gb": "1" * 40}
            builder.manifest(root, "android-arm64", revisions)
            record = json.loads((root / "BUILD.json").read_bytes())
            self.assertEqual(record["commits"], revisions)
            self.assertIn("static only", record["checks"])
            expected = [f"{hashlib.sha256((root / f).read_bytes()).hexdigest()}  {f}"
                        for f in ("BUILD.json", name)]
            self.assertEqual((root / "SHA256SUMS").read_text().splitlines(), expected)


if __name__ == "__main__":
    unittest.main()
