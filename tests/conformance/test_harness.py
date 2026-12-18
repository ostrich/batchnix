"""Regressions for the reference recorder and runner themselves."""

import io
import os
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from capture import observe, run_process
from fixtures import WORKLOADS, fingerprint
from inventory import load_case_inventory, validate_case
from observations import contains_help_switch, normalize_observation
from reference import add_reference, empty_snapshot, load_snapshot, write_snapshot
from run import check_coverage, record


class CaseContracts(unittest.TestCase):
    def test_owner_listing_handles_spaces_and_refuses_unknown_rows(self):
        case = {"comparison": "dir-listing-owner", "files": {"dir name/new file.txt": "", "file.txt": ""}}
        date = "01/01/2024  12:00 PM"
        raw = {"stdout": f"{date}    <DIR>          guest                dir name\n"
                         f"{date}                 2 DOMAIN\\Long Account With Spaces new file.txt\n"}
        saved = normalize_observation(case, raw)
        self.assertEqual(saved["stdout"], "$DIRECTORY_TIME    <DIR> $OWNER dir name\n"
                                          f"{date}                 2 $OWNER new file.txt\n")
        self.assertEqual(normalize_observation(case, saved), saved)
        with self.assertRaisesRegex(ValueError, "undeclared filename") as error:
            normalize_observation(case, {"stdout": f"{date}                 2 private unexpected.txt"})
        self.assertNotIn("private", str(error.exception))

    def test_tree_ignores_volume_label_and_serial(self):
        case = {"comparison": "tree-header"}
        body = "$ROOT/TREE\n\\---inner\n"
        for title in ("Folder PATH listing", "Folder PATH listing for volume Windows"):
            with self.subTest(title=title):
                observation = {"stdout": f"{title}\nVolume serial number is 1234-5678\n{body}"}
                self.assertEqual(normalize_observation(case, observation)["stdout"], "$root/tree\n\\---inner\n")

    def test_robocopy_parallel_keeps_diagnostics_and_duplicate_records(self):
        case = {"comparison": "robocopy-parallel"}
        error = ("2026/12/08 12:50:48 ERROR 267 (0x0000010B) Copying Directory src/block\n"
                 "The directory name is invalid.\r\n")
        extra = "\t  *EXTRA File \t\t       7\tdst/extra.txt\n"
        retry = "ERROR: RETRY LIMIT EXCEEDED.\n"

        def observed(output):
            return normalize_observation(case, {"stdout": output})["stdout"]

        self.assertEqual(observed(extra + error + retry), observed(error + retry + extra))
        self.assertNotEqual(observed(extra + extra + error + retry), observed(error + retry + extra))
        self.assertNotEqual(observed(extra + error), observed(error + retry + extra))
        self.assertNotEqual(observed(extra + error.replace("invalid", "unknown") + retry),
                            observed(error + retry + extra))

    def test_switch_boundaries(self):
        self.assertTrue(contains_help_switch("CHOICE /C choices", "/C"))
        for token in ("/C123", "/CS", "/C_foo", "x/C"):
            self.assertFalse(contains_help_switch(token, "/C"), token)
        self.assertTrue(contains_help_switch('/C:"string"', "/C:"))

    def test_invalid_cases_are_rejected_before_launch(self):
        case = {"id": "test.example", "covers": ["ECHO"], "invocation": "batch", "script": ["echo hello"]}
        for field, value in (("typo", []), ("direct", ["dir"]), ("workload", "missing")):
            with self.subTest(field=field), self.assertRaises(ValueError):
                validate_case({**case, field: value}, {"ECHO"}, set())

    def test_binary_stdin_and_raw_output(self):
        case = {"id": "test.binary", "invocation": "utility", "direct": ["findstr"],
                "stdin_base64": "AP8=", "raw_bytes": True, "raw_stderr": True}
        output = subprocess.CompletedProcess([], 2, b"\x00\xff\r\n", b"error\r\n")
        with patch("capture.run_process", return_value=output) as run:
            observation, _ = observe(case, Path("batchnix"), programs=None)
        self.assertEqual(run.call_args.args[-1], b"\x00\xff")
        self.assertEqual(observation["exit"], 2)
        self.assertEqual(observation["windows_bytes"], {
            "stdout": "AP8NCg==", "stderr": "ZXJyb3INCg==",
        })

    def test_workload_destination_is_fingerprinted(self):
        _, cases = load_case_inventory()
        case = next(case for case in cases if case.get("workload") == "start")
        before = fingerprint(case)
        workload = WORKLOADS["start"]
        moved = replace(workload, program=replace(workload.program, destinations=("moved.exe",)))
        with patch.dict(WORKLOADS, {"start": moved}):
            self.assertNotEqual(before, fingerprint(case))

    def test_partial_capture_keeps_both_reference_builds(self):
        cases = [{"id": "test.old"}, {"id": "test.new"}]
        snapshot = empty_snapshot()
        reference = add_reference(snapshot, {"build": "original"})
        for case in cases:
            snapshot["cases"][case["id"]] = {
                "reference": reference, "fingerprint": fingerprint(case), "observation": {"exit": 0},
            }
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "windows.json"
            write_snapshot(path, snapshot, cases)
            args = SimpleNamespace(only="test.new", refresh=[], expectations=path)
            with patch("run.windows_metadata", return_value={"build": "updated"}):
                with patch("run.observe", return_value=({"exit": 7}, ["test.exe"])), redirect_stdout(io.StringIO()):
                    record(args, cases, cases[1:], None)
            saved = load_snapshot(path)
            self.assertEqual(saved["cases"]["test.old"], snapshot["cases"]["test.old"])
            entry = saved["cases"]["test.new"]
            self.assertEqual(saved["references"][entry["reference"]]["build"], "updated")
            self.assertEqual(entry["observation"], {"exit": 7})

            original = path.read_bytes()
            with patch("run.windows_metadata", return_value={"build": "updated"}):
                with patch("run.observe", return_value=({"timeout": True}, ["test.exe"])), redirect_stdout(io.StringIO()):
                    with self.assertRaises(ValueError):
                        record(args, cases, cases[1:], None)
            self.assertEqual(path.read_bytes(), original)

    def test_saved_references_contain_only_compared_output(self):
        cases = {case["id"]: case for case in load_case_inventory()[1]}
        for path in Path(__file__).parent.glob("*windows.json"):
            for identifier, entry in load_snapshot(path)["cases"].items():
                observation = entry["observation"]
                # Report the case name without printing potentially private output in CI.
                if normalize_observation(cases[identifier], observation) != observation:
                    self.fail(f"{path.name} contains unnormalized output for {identifier}")

    def test_record_stores_only_compared_output(self):
        cases = [
            ({"id": "test.owner", "comparison": "dir-listing-owner", "files": {"a.txt": ""}},
             " Volume in drive C is Fixture\n Volume Serial Number is 1234-5678\n"
             "01/01/2024  12:00 PM                 2 DOMAIN\\Test Account a.txt\n"
             "               1 Dir(s)  123,456 bytes free\n",
             "01/01/2024  12:00 PM                 2 $OWNER a.txt\n               1 Dir(s)\n"),
            ({"id": "test.report", "comparison": "robocopy-report"},
             "   Started : Monday, January 1, 2024 12:00:00 PM\n   Files : 1\n",
             "   Started : $TIME\n   Files : 1\n"),
            ({"id": "test.help", "comparison": "help-options", "help_command": "DIR",
              "help_options": ["/B", "/S"]},
             "DIR [/B]\nFixture description\n", {"command": "DIR", "usage": True, "options": ["/B"]}),
            ({"id": "test.copy-help", "comparison": "copy-help-options"},
             "COPY [/Y] source destination\nFixture description\n", ["/Y"]),
        ]
        for case, text, expected_stdout in cases:
            with self.subTest(comparison=case["comparison"]), tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "windows.json"
                args = SimpleNamespace(only="", refresh=[], expectations=path)
                raw = {"exit": 0, "stdout": text, "stderr": "", "artifacts": {}}
                with (patch("run.windows_metadata", return_value={"build": "test"}),
                      patch("run.observe", return_value=(raw, ["cmd.exe"])), redirect_stdout(io.StringIO())):
                    record(args, [case], [case], None)
                saved = load_snapshot(path)["cases"][case["id"]]["observation"]
                self.assertEqual(saved, {**raw, "stdout": expected_stdout})
                self.assertEqual(normalize_observation(case, saved), normalize_observation(case, raw))
                self.assertNotIn("Fixture description", path.read_text())

    def test_coverage_requires_terminal_passes_when_requested(self):
        catalog = [{"names": ["CHOICE"], "switches": ["/CS"]}]
        with redirect_stdout(io.StringIO()):
            self.assertFalse(check_coverage(catalog, [], set(), set()))
            self.assertTrue(check_coverage(catalog, [], set(), {"choice"}))

    def test_hung_process_has_a_deadline(self):
        with tempfile.TemporaryDirectory() as directory, self.assertRaises(subprocess.TimeoutExpired):
            run_process([sys.executable, "-c", "import time; time.sleep(30)"],
                        Path(directory), os.environ, 0.2)
