"""Exercise the Actions summary with the real conformance diff format."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
from ci_summary import render


class SummaryTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def summary(self, *failed):
        return render(self.root, {name: {"outcome": "failure"} for name in failed})

    def report(self, job, step):
        directory = self.root / job
        directory.mkdir()
        data = {"status": "test-failed", "steps": [
            {"name": "passed", "exit": 0}, {"name": step, "exit": 1}]}
        (directory / "summary.json").write_text(json.dumps(data))
        return directory / f"{step}.log"

    def test_both_runners_and_external_steps(self):
        log = self.report("candidate", "replay-copy")
        log.write_text('FAIL copy-case\nInvocation: private\n--- Windows reference\n'
                       '+++ observed\n@@ -1 +1 @@\n-  "exit": 0\n+  "exit": 1\n')
        self.report("reference", "reference-dir")
        page = self.summary("candidate", "reference", "quoting", "manpage", "filesystem")
        for value in ("Batchnix", "Stock Windows", "copy-case", "reference-dir",
                      "- &quot;exit&quot;: 0", "+ &quot;exit&quot;: 1", "quoting", "manpage", "filesystem"):
            self.assertIn(value, page)
        self.assertNotIn("private", page)
        self.assertNotIn("passed", page)

    def test_incomplete_reports(self):
        self.assertIn("No usable", self.summary("candidate"))
        self.report("candidate", "build")
        self.assertIn("build", self.summary("candidate"))
        report = self.root / "candidate/summary.json"
        report.write_text("{")
        self.assertIn("No usable", self.summary("candidate"))
        report.write_text('{"status":"setup-error"}')
        self.assertIn("Setup error", self.summary("candidate"))

    def test_bounds_and_escapes(self):
        log = self.report("candidate", "replay")
        log.write_text(("FAIL <tag>|`\n- " + "a" * 500 + "\n") * 20)
        page = self.summary("candidate")
        self.assertEqual(page.count("&lt;tag&gt;&#124;&#96;"), 5)
        self.assertNotIn("a" * 201, page)
        self.assertIn("More cases", page)
