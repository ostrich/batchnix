"""Check saved benchmark statistics without depending on precise timings."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
from benchmark import summarize, write_report


class ReportTests(unittest.TestCase):
    def test_statistics_and_privacy(self):
        samples = {"Batchnix": list(range(20, 0, -1)), "Baseline": [4.0]}
        results = summarize(samples)
        self.assertEqual(results["Batchnix"]["median_ms"], 10.5)
        self.assertEqual(results["Batchnix"]["p95_ms"], 19)
        self.assertEqual(results["Baseline"]["p95_ms"], 4)
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "private-name"
            binary.write_bytes(b"abc")
            report = Path(tmp) / "report.json"
            shells = [(name, [binary, "private-argument"]) for name in samples]
            write_report(report, shells, {"startup": results})
            text = report.read_text()
            self.assertNotIn("private", text)
            data = json.loads(text)
            self.assertEqual(data["executable_bytes"]["Batchnix"], 3)
            self.assertEqual(data["workloads"]["startup"]["Batchnix"]["samples_ms"], samples["Batchnix"])
            with self.assertRaises(FileExistsError):
                write_report(report, shells, {})
