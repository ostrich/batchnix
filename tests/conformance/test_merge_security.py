"""Exercise the security merge policy offline, including the final API call."""

import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
import merge_security

REPO = "example/batchnix"
HEAD, BASE = "a" * 40, "b" * 40
BRANCH = "dependabot/cargo/security-fixes-0123456789"
BOT = "dependabot[bot]"


class SecurityMergeTests(unittest.TestCase):
    def setUp(self):
        self.run = {
            "id": 12, "run_attempt": 2, "path": ".github/workflows/ci.yml",
            "conclusion": "success", "event": "pull_request", "actor": {"login": BOT},
            "head_repository": {"full_name": REPO}, "head_branch": BRANCH, "head_sha": HEAD,
            "pull_requests": [{"number": 3, "head": {"sha": HEAD},
                               "base": {"ref": "master", "sha": BASE}}],
        }
        self.pr = {
            "state": "open", "draft": False, "user": {"login": BOT},
            "head": {"ref": BRANCH, "sha": HEAD, "repo": {"full_name": REPO}},
            "base": {"ref": "master", "sha": BASE}, "commits": 1, "changed_files": 1,
        }
        self.commit = {
            "author": {"login": BOT}, "parents": [{"sha": BASE}],
            "commit": {"verification": {"verified": True},
                       "message": "Bump packages\n\n---\nupdated-dependencies:\n"
                                  "- dependency-name: example\n  dependency-group: security-fixes\n..."},
            "files": [{"filename": "Cargo.lock", "status": "modified"}],
        }
        self.jobs = [{"name": name, "conclusion": "success"} for name in (
            "changes", "audit", "minimum-rust", "minimum-python", "release",
            "test (ubuntu-latest)", "test (macos-latest)", "test (windows-2025)",
        )]
        self.master = {"object": {"sha": BASE}}
        self.responses = {
            "pulls/3": self.pr, f"commits/{HEAD}": self.commit,
            "actions/runs/12/attempts/2/jobs": {"jobs": self.jobs},
            "git/ref/heads/master": self.master,
        }

    def rejected(self):
        # No write endpoint exists in this fake API. Any merge attempt fails the test.
        with patch.object(merge_security, "api", side_effect=self.responses.__getitem__):
            self.assertTrue(merge_security.check_and_merge(self.run, REPO))

    def test_merge_uses_exact_head_and_squash(self):
        def gh(command):
            path = command[2].removeprefix(f"repos/{REPO}/")
            if path == "pulls/3/merge":
                self.assertEqual(command[3:], ["--method", "PUT", "-f", f"sha={HEAD}",
                                              "-f", "merge_method=squash"])
                return '{"merged":true,"sha":"result"}'
            return json.dumps(self.responses[path])

        with patch.dict("os.environ", GITHUB_REPOSITORY=REPO), \
                patch("subprocess.check_output", side_effect=gh) as calls, patch("builtins.print"):
            self.assertIsNone(merge_security.check_and_merge(self.run, REPO))
            self.assertEqual(calls.call_count, 5)

    def test_untrusted_stale_and_non_security_changes(self):
        for obj, key, value in [
            (self.run, "event", "push"), (self.run, "conclusion", "failure"),
            (self.run, "path", ".github/workflows/other.yml"),
            (self.run, "actor", {"login": "other"}), (self.run, "pull_requests", []),
            (self.run, "pull_requests", self.run["pull_requests"] * 2),
            (self.run, "head_repository", {"full_name": "fork/batchnix"}),
            (self.run, "head_branch", "dependabot/cargo/cargo-minor-and-patch-0123456789"),
            (self.pr, "draft", True), (self.pr, "state", "closed"),
            (self.pr["user"], "login", "other"), (self.pr["base"], "ref", "other"),
            (self.pr["head"], "sha", "new"), (self.pr["head"]["repo"], "full_name", "fork"),
            (self.pr, "commits", 2), (self.pr, "changed_files", 2),
            (self.commit, "author", None), (self.commit["author"], "login", "other"),
            (self.commit["commit"]["verification"], "verified", False),
            (self.commit["commit"], "message", "  dependency-group: routine"),
            (self.commit["commit"], "message", "Bump security fixes"),
            (self.commit["parents"][0], "sha", "old"),
            (self.commit["files"][0], "filename", "Cargo.toml"),
            (self.commit["files"][0], "status", "renamed"),
            (self.master["object"], "sha", "advanced"),
        ]:
            with self.subTest(key=key, value=value), patch.dict(obj, {key: value}):
                self.rejected()

    def test_every_job_must_run_and_pass(self):
        for job in self.jobs:
            for conclusion in ("skipped", "failure", "cancelled", None):
                with self.subTest(job=job["name"], outcome=conclusion), \
                        patch.dict(job, conclusion=conclusion):
                    self.rejected()
        self.jobs.pop()
        self.rejected()
