"""Safety and replay invariants. These tests never dispatch generated commands."""

from contextlib import redirect_stdout
from io import StringIO
import json
import os
import sys
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from workloads.compact import cases
from workloads.isolated.runner import record, replay
from workloads.compact.cases import COMMANDS, SIZE, generate
from workloads.isolated.sandbox import Sandbox
from workloads.isolated.windows import check_session, require_no_shares
from workloads.isolated.worker import attributes, observe, snapshot


def observation(line):
    return {"exit": 0, "stdout": line, "stderr": "", "tree": {}}


class CompactTests(unittest.TestCase):
    def test_generation(self):
        cases = list(generate(1729, 0, 500))
        self.assertEqual(cases[99:101], list(generate(1729, 99, 2)))
        self.assertEqual(set(COMMANDS), {case.name for _, case in cases})
        self.assertNotEqual(cases[:5], list(generate(72, 0, 5)))
        with self.assertRaises(ValueError):
            list(generate(72, SIZE, 1))

    def test_entire_grammar_has_only_fixed_operands(self):
        for _, case in generate(1, 0, SIZE):
            line = case.line()
            operands = COMMANDS[case.name][0]
            prefix = case.name + " " + operands + " "
            if line.startswith(prefix):
                options = line[len(prefix):]
            else:
                self.assertNotEqual(case.name, "robocopy")
                self.assertTrue(line.endswith(" " + operands))
                options = line[len(case.name):-len(operands) - 1].strip()
            self.assertRegex(options, r"^/[A-Za-z0-9:/ -]+$")
            self.assertTrue(all(part.startswith("/") and part.strip("/") for part in options.split()))

    def test_refuse_shares_or_unknown_guest_format(self):
        require_no_shares("Header\nShared Folder mappings (0):\n")
        empty = "Shared Folder mappings (0):\n\nNo Shared Folders available.\n"
        require_no_shares(empty, 1)
        for output, status in [(empty, 2), ("Shared Folder mappings (0):", 1),
                               (empty.replace("(0)", "(1)"), 1)]:
            with self.assertRaises(RuntimeError):
                require_no_shares(output, status)
        for text in ["", "not installed", "Shared Folder mappings (1):\n01 - home"]:
            with self.assertRaises(RuntimeError):
                require_no_shares(text)

    @patch("workloads.isolated.windows.subprocess.check_output")
    def test_recording_permissions_are_independent(self, query):
        system = Path("System32")
        with self.assertRaisesRegex(RuntimeError, "allow-elevated"):
            check_session(system, elevated=True, allow_elevated=False, allow_network=True)
        query.assert_not_called()

        query.return_value = "online"
        with self.assertRaisesRegex(RuntimeError, "allow-network"):
            check_session(system, elevated=True, allow_elevated=True, allow_network=False)
        self.assertIn("Get-NetAdapter", query.call_args.args[0][-1])

        for state in ("mapped", "", "unknown"):
            query.return_value = state
            with self.assertRaisesRegex(RuntimeError, "mapped drives"):
                check_session(system, elevated=True, allow_elevated=True, allow_network=True)
        query.return_value = "clear"
        check_session(system, elevated=True, allow_elevated=True, allow_network=True)
        command = query.call_args.args[0][-1]
        self.assertNotIn("Get-NetAdapter", command)
        self.assertIn("DriveType=4", command)
        self.assertIn("Get-SmbMapping", command)

    # Replace only the sandbox module's view of sys. On macOS, sysconfig
    # uses the real platform to locate Python's build settings.
    @patch("workloads.isolated.sandbox.sys", SimpleNamespace(platform="linux", executable=sys.executable))
    @patch("workloads.isolated.sandbox.runtime", return_value=[])
    @patch("workloads.isolated.sandbox.subprocess.run")
    def test_probe_failure_never_falls_back(self, launch, _runtime):
        launch.return_value.returncode = 1
        launch.return_value.stderr = b"permission denied"
        with self.assertRaises(RuntimeError):
            Sandbox(Path(sys.executable))
        launch.assert_called_once()
        args = launch.call_args.args[0]
        self.assertIn("--unshare-all", args)
        self.assertIn("--clearenv", args)
        self.assertNotIn("--bind", args)
        self.assertEqual(set(json.loads(launch.call_args.kwargs["input"])), {"probe"})

    @unittest.skipUnless(sys.platform == "linux", "Linux DOS attributes")
    def test_readonly_follows_owner_write_permission(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "file"
            path.touch()
            for mode, readonly in [(0o464, True), (0o644, False), (0o444, True)]:
                with self.subTest(mode=oct(mode)):
                    path.chmod(mode)
                    self.assertEqual(bool(attributes(path, path.stat()) & 1), readonly)

    @unittest.skipUnless(os.name == "posix", "Symlink fixture")
    def test_snapshot_rejects_links(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "link").symlink_to("..")
            with self.assertRaises(RuntimeError):
                snapshot(Path(root))

    @unittest.skipUnless(os.name == "posix", "Linux sandbox guard")
    @patch("workloads.isolated.worker.subprocess.Popen")
    def test_driver_refuses_a_plain_temp_directory(self, launch):
        with tempfile.TemporaryDirectory() as root:
            with self.assertRaisesRegex(RuntimeError, "Missing sandbox"):
                observe(Path(root), "dir", [], {})
        launch.assert_not_called()

    def test_replay_and_reduction(self):
        data = StringIO()
        record(cases, data, observation, 1729, 0, 10)
        output = StringIO()
        with redirect_stdout(StringIO()):
            self.assertEqual(replay(cases, StringIO(data.getvalue()), output, observation, None), 0)
            self.assertEqual(replay(cases, StringIO(data.getvalue()), output,
                                    lambda line: {**observation(line), "tree": {"extra": {}}}, 0), 1)
        report = json.loads(output.getvalue())
        self.assertEqual(report["index"], 0)
        self.assertLess(len(report["reduced"]["line"]), len(report["line"]))

    def test_recording_cannot_supply_commands(self):
        data = StringIO()
        record(cases, data, observation, 1, 0, 1)
        header, row = data.getvalue().splitlines()
        obj = json.loads(row)
        obj["observations"]["del *"] = {}
        for source in (header + "\n", header + "\n" + json.dumps(obj)):
            with self.assertRaises(ValueError):
                replay(cases, StringIO(source), StringIO(), self.fail, None)
