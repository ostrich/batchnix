"""Check that CI skips platforms only for known documentation edits."""

from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
from ci_paths import classify, select


class PathTests(unittest.TestCase):
    def test_prose_and_manual(self):
        prose = b"M\0README.md\0M\0docs/usage.md\0"
        self.assertEqual(classify(prose), "prose")
        for path in (b"docs/batchnix.1", b"tools/check_manpage.py"):
            change = b"M\0" + path + b"\0"
            self.assertEqual(classify(change), "manpage")
            self.assertEqual(classify(prose + change), "manpage")

    def test_mixed_or_uncertain_changes_run_everything(self):
        for change in (b"", b"M\0README.md", b"D\0README.md\0M\0docs/usage.md\0",
                       b"D\0src/main.rs\0A\0README.md\0", b"T\0docs/usage.md\0"):
            self.assertEqual(classify(change), "all")
        for path in (b"src/main.rs", b"tests/conformance/windows.json", b"other.md",
                     b"docs/usage.md\n", b".github/workflows/ci.yml", b"tools/ci_paths.py"):
            self.assertEqual(classify(b"M\0README.md\0M\0" + path + b"\0"), "all")

    def test_missing_base_or_failed_diff(self):
        with patch("ci_paths.subprocess.run") as run:
            for base in ("", "0" * 40, "--help"):
                self.assertEqual(select(base), "all")
            run.assert_not_called()
            run.return_value.returncode = 1
            self.assertEqual(select("a" * 40), "all")
