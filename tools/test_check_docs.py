import os
import subprocess
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from check_docs import check


class LocalLinks(unittest.TestCase):
    def test_relative_paths_directories_and_duplicate_headings(self):
        docs = {
            "README.md": "[guide](docs/) [more](docs/a%20b.md#save-ram-1)",
            "docs/a b.md": "## Save `RAM`\n## Save RAM\n[up](../README.md) [here](#save-ram)",
        }
        self.assertEqual(list(check(docs, docs)), [])

    def test_missing_paths_and_sections_include_the_link_location(self):
        docs = {
            "docs/a.md": "[old](../gone.rs)\n[ref]: b.md#renamed\n[also missing](#old)",
            "docs/b.md": "# New",
        }
        self.assertEqual(list(check(docs, docs)), [
            "docs/a.md:1: missing target: ../gone.rs",
            "docs/a.md:2: missing heading: b.md#renamed",
            "docs/a.md:3: missing heading: #old",
        ])

    def test_bad_file_and_malformed_url_do_not_hide_other_errors(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            script = root / "tools/check_docs.py"
            script.parent.mkdir()
            script.write_bytes(Path(__file__).with_name(script.name).read_bytes())
            env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
            subprocess.run(["git", "init", "-q"], cwd=root, env=env, check=True)
            (root / "bad.md").write_bytes(b"\xff")
            (root / "good.md").write_text("[bad](http://[broken)\n[go](missing)")
            subprocess.run(["git", "add", "bad.md", "good.md"], cwd=root, env=env, check=True)
            result = subprocess.run(
                [sys.executable, script], cwd=root, env=env, capture_output=True, text=True
            )
        self.assertEqual(result.returncode, 1)
        self.assertIn("bad.md:", result.stderr)
        self.assertIn("good.md:1: malformed URL", result.stderr)
        self.assertIn("good.md:2: missing target", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_examples_are_not_links_or_headings(self):
        docs = {"a.md": (
            "[web](https://example.org) `[code](missing)`\n"
            "```sh\n# Usage\n[example](missing)\n```\n[go](#usage)"
        )}
        self.assertEqual(list(check(docs, docs)), ["a.md:6: missing heading: #usage"])


if __name__ == "__main__":
    unittest.main()
