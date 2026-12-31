"""SDK builds must put fixtures beside the corresponding player artifacts."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class SdkCargoTests(unittest.TestCase):
    def test_resolved_player_target_and_explicit_override(self):
        with tempfile.TemporaryDirectory() as tmp:
            configured = Path(tmp).resolve() / "configured"
            override = Path(tmp).resolve() / "explicit"
            env = dict(os.environ, CARGO_BUILD_TARGET_DIR=str(configured))
            env.pop("CARGO_TARGET_DIR", None)
            for extra, expected in [([], configured), (["--target-dir", override], override)]:
                with self.subTest(expected=expected):
                    data = subprocess.check_output([
                        sys.executable, "-B", Path(__file__).with_name("sdk_cargo.py"),
                        "build", "--locked", "-p", "retroflux-test-core", "--message-format=json", *extra,
                    ], env=env)
                    outputs = [Path(name) for event in map(json.loads, data.splitlines())
                               if event["reason"] == "compiler-artifact"
                               for name in event["filenames"]]
                    self.assertTrue(outputs)
                    for output in outputs:
                        self.assertTrue(output.is_relative_to(expected), output)


if __name__ == "__main__":
    unittest.main()
