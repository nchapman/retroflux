import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import coverage


class CoverageSummary(unittest.TestCase):
    def test_only_instrumented_production_lines_count(self):
        with TemporaryDirectory() as directory:
            root = Path(directory).resolve() / "workspace"
            source = root / "crates/demo/src/lib.rs"
            source.parent.mkdir(parents=True)
            source.write_text(
                "fn hit() {}\nfn missed() {}\n#[cfg(test)]\nmod tests {\n    fn test() {}\n}\n"
            )
            records = [
                f"SF:{root.parent / 'dependency.rs'}\nDA:1,1",
                "SF:tests/test-core/src/lib.rs\nDA:1,1",
                "SF:crates/demo/src/bindings.rs\nDA:1,1",
                "SF:crates/demo/src/lib.rs\nDA:1,3\nDA:2,0\nDA:5,1",
            ]
            with patch.object(coverage, "ROOT", root):
                counts = coverage.summarize("\nend_of_record\n".join(records))
            self.assertEqual(counts, {"demo": (1, 2), "Total": (1, 2)})

    def test_floor_uses_unrounded_workspace_total_not_individual_packages(self):
        coverage.require_minimum({"a": (0, 1), "b": (9, 9), "Total": (9, 10)})
        with self.assertRaisesRegex(SystemExit, "8999/10000.*90%"):
            coverage.require_minimum({"Total": (8999, 10000)})

    def test_lcov_only_still_counts_production_lines_without_rendering_html(self):
        with TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            source = root / "crates/demo/src/lib.rs"
            source.parent.mkdir(parents=True)
            source.write_text("fn hit() {}\n")
            reports = []

            def run(command, **_):
                args = command[2:]
                if args[:2] == ["report", "--lcov"]:
                    Path(args[-1]).write_text(f"SF:{source}\nDA:1,1\nend_of_record\n")
                if args[0] == "report":
                    reports.append(args[1])

            with patch.object(coverage, "ROOT", root), patch("subprocess.run", run):
                self.assertEqual(coverage.report("routine", lcov_only=True)["Total"], (1, 1))
                self.assertEqual(reports, ["--lcov"])
                coverage.report("routine")
                self.assertEqual(reports, ["--lcov", "--lcov", "--html"])

    def test_empty_report_cannot_claim_a_percentage(self):
        with self.assertRaisesRegex(ValueError, "no instrumented"):
            coverage.summarize("")


if __name__ == "__main__":
    unittest.main()
