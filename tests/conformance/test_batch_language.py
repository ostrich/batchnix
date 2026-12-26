"""Check reproducibility and the recording boundary without starting a shell."""

from io import StringIO
import json
import unittest

from workloads import language
from workloads.isolated.runner import compare, record, replay, variants


def observation(line):
    return {"exit": 0, "stdout": line, "stderr": ""}


class LanguageTests(unittest.TestCase):
    def test_ranges_are_independent(self):
        cases = list(language.generate(1729, 0, 120))
        self.assertEqual(cases[49:81], list(language.generate(1729, 49, 32)))
        self.assertEqual(set(language.FAMILIES), {case.name for _, case in cases})
        self.assertNotEqual(cases, list(language.generate(42, 0, 120)))
        for start, count in [(-1, 1), (0, 0), (language.SIZE, 1)]:
            with self.assertRaises(ValueError):
                list(language.generate(1, start, count))

    def test_reduction_keeps_control_flow(self):
        for _, case in language.generate(1729, 0, 120):
            for reduced in case.reductions():
                self.assertLess(len(reduced.setup), len(case.setup))
                self.assertEqual(reduced.body, case.body)
                self.assertEqual(reduced.subroutine, case.subroutine)
                self.assertIn("@set BN_>state.txt", reduced.line())
                self.assertTrue(reduced.line().isascii())

    def test_reduction_preserves_differing_fields_and_status(self):
        _, case = next(language.generate(1729, 0, 1))
        first, shortest, *others = variants(case)

        def candidate(line):
            return {"exit": int(line == shortest), "stdout": "changed", "stderr": ""}

        expected = {line: observation(line) for line in variants(case)}
        diff = compare(case, expected, candidate)
        self.assertEqual(first, diff["line"])
        self.assertEqual(others[0], diff["reduced"]["line"])
        self.assertIsNone(compare(case, expected, observation))

    def test_recording_cannot_supply_script_text(self):
        saved = StringIO()
        record(language, saved, observation, 1729, 0, 1)
        header, row = map(json.loads, saved.getvalue().splitlines())
        row["observations"]["echo injected"] = observation("")
        for field in ["observations", "line"]:
            with self.subTest(field=field):
                if field == "line":
                    del row["observations"]["echo injected"]
                    row["line"] = "echo injected"
                data = StringIO(json.dumps(header) + "\n" + json.dumps(row))
                with self.assertRaisesRegex(ValueError, "does not match"):
                    replay(language, data, StringIO(), self.fail, None)

    def test_normalize_keeps_files_byte_exact(self):
        data = {"tree": {"state.txt": {"bytes": b"BN_X=1\r\nBN_STATUS=0\r\n".hex()},
                         "out.txt": {"bytes": "000d0a", "attributes": 32}}}
        self.assertEqual(language.normalize("", data),
                         {"files": {"out.txt": "000d0a"}, "environment": ["BN_STATUS=0", "BN_X=1"]})
