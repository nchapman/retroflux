"""Run with python3 -m unittest discover -s tools/gb-investigate."""

from pathlib import Path
import sys
import tempfile
import time
import unittest

import capture


class CaptureTests(unittest.TestCase):
    def test_unsupported_archives_are_not_traced_as_cartridges(self):
        for name in ["game.gb.zst", "game.7Z"]:
            with self.subTest(name=name), self.assertRaisesRegex(SystemExit, "uncompressed"):
                capture.cartridge(Path(name), Path("unused"))
        self.assertEqual(capture.cartridge(Path("game.gb"), Path("unused")), Path("game.gb"))

    def test_deadline_stops_tracer_and_its_child(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            marker = root / "finished"
            child = "import time,sys,pathlib; time.sleep(1); pathlib.Path(sys.argv[1]).touch()"
            tracer = "import subprocess,sys; subprocess.run(sys.argv[1:], check=True)"
            capture.DEADLINE = time.monotonic() + 0.4
            with self.assertRaisesRegex(SystemExit, "timed out"):
                capture.run([sys.executable, "-c", tracer, sys.executable, "-c", child, marker], "test")
            time.sleep(1.1)
            self.assertFalse(marker.exists())
