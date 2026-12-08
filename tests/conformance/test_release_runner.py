"""Check release job boundaries without depending on an SSH server."""

import argparse
import base64
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
import test_runner
import test_transport


class ReleaseRunnerTests(unittest.TestCase):
    def test_full_candidate_supplies_terminal_results_to_replay(self):
        args = test_runner.parse_args(["--output", "results", "candidate"])
        steps = dict(test_runner.planned_steps(args, Path("binary"), args.output, None))
        self.assertIn("rust-tests", steps)
        self.assertIn("--terminal-results", steps["replay"])
        self.assertEqual(steps["terminal"][-1], steps["replay"][-1])

    def test_filtered_prebuilt_candidate_runs_only_replay(self):
        args = test_runner.parse_args(["candidate", "--output", "results", "--only", "output.",
                                       "--binary", "batchnix"])
        steps = dict(test_runner.planned_steps(args, args.binary, args.output, None))
        self.assertEqual(list(steps), ["replay"])
        self.assertEqual(steps["replay"][-6:],
                         ["--suite", "standard", "--only", "output.", "--stress-profile", "quick"])

    def test_prebuilt_full_replay_keeps_terminal_coverage(self):
        args = test_runner.parse_args(["candidate", "--output", "results", "--binary", "batchnix"])
        steps = dict(test_runner.planned_steps(args, args.binary, args.output, None))
        self.assertNotIn("build", steps)
        self.assertNotIn("rust-tests", steps)
        self.assertIn("--terminal-results", steps["replay"])

    def test_fixture_directory_uses_existing_override_names(self):
        with tempfile.TemporaryDirectory() as name:
            directory = Path(name)
            fixture = directory / "start-fixture.exe"
            fixture.touch()
            (directory / "notes.txt").touch()
            self.assertEqual(test_runner.fixture_overrides(directory), {"BATCHNIX_START_FIXTURE": fixture})

    def test_record_publishes_only_a_successful_snapshot(self):
        args = argparse.Namespace(job="record", suite="standard", only="output.", refresh=[])
        for exit_code in (0, 2):
            with self.subTest(exit_code=exit_code), tempfile.TemporaryDirectory() as name:
                output = Path(name)
                committed = test_runner.CONFORMANCE / "windows.json"
                original = committed.read_bytes()

                def record(_name, command, _output, _env, _emit):
                    snapshot = Path(command[command.index("--expectations") + 1])
                    self.assertEqual(snapshot.read_bytes(), original)
                    snapshot.write_text("recorded", encoding="utf-8")
                    return exit_code

                with patch.object(test_runner, "WINDOWS", True), patch.object(test_runner, "run_step", record):
                    result = test_runner.execute(args, output, lambda _: None)
                self.assertEqual(result, int(bool(exit_code)))
                self.assertEqual((output / "windows.json").exists(), exit_code == 0)
                self.assertEqual(committed.read_bytes(), original)


class TransportTests(unittest.TestCase):
    def test_bundle_uses_worktree_bytes_without_untracked_files(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name).resolve()
            (root / ".git").mkdir()
            (root / "src").mkdir()
            (root / "src/main.rs").write_bytes(b"working-tree contents")
            (root / "src/private.txt").write_bytes(b"untracked")
            payload = io.BytesIO()
            with patch.object(test_transport.subprocess, "check_output", return_value=b"src/main.rs\0"):
                test_transport.bundle(root, {"job": "candidate"}, payload, None)
            with zipfile.ZipFile(payload) as archive:
                self.assertEqual(set(archive.namelist()), {"src/main.rs", ".test-request.json"})
                self.assertEqual(archive.read("src/main.rs"), b"working-tree contents")

    def test_remote_launcher_keeps_shell_syntax_out_of_user_input(self):
        self.assertTrue(test_transport.remote_command("py -3").startswith("py -3 -u -c "))
        with self.assertRaises(ValueError):
            test_transport.remote_command("python3; echo wrong")

    def test_failed_job_still_downloads_results(self):
        with tempfile.TemporaryDirectory() as name:
            output = Path(name)
            archive = io.BytesIO()
            with zipfile.ZipFile(archive, "w") as contents:
                contents.writestr("failure.log", "test failed\n")
            frames = [
                {"type": "log", "text": "test failed\n"},
                {"type": "archive", "data": base64.b64encode(archive.getvalue()).decode("ascii")},
                {"type": "exit", "code": 1},
            ]

            class Connection:
                returncode = 0
                stdout = io.BytesIO(b"".join(test_transport.FRAME + json.dumps(frame).encode() + b"\n"
                                             for frame in frames))

                def __enter__(self):
                    return self

                def __exit__(self, *_):
                    pass

            log = []
            with patch.object(test_transport, "bundle"), patch.object(test_transport.subprocess, "Popen",
                                                                        return_value=Connection()):
                code = test_transport.run_remote(output, "host", "python3", {}, output, log.append, None)
            self.assertEqual(code, 1)
            self.assertEqual(log, ["test failed\n"])
            self.assertEqual((output / "failure.log").read_text(encoding="utf-8"), "test failed\n")

    def test_archive_cannot_escape_output(self):
        with tempfile.TemporaryDirectory() as name:
            archive = io.BytesIO()
            with zipfile.ZipFile(archive, "w") as contents:
                contents.writestr("../escaped", "forbidden")
            with self.assertRaises(ValueError):
                test_transport.extract_results(archive, Path(name))
