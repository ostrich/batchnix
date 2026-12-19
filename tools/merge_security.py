"""Merge a verified Dependabot Cargo security fix after its PR checks pass."""

import json
import os
from pathlib import Path
import re
import subprocess

BOT = "dependabot[bot]"
REQUIRED = {
    "changes", "audit", "minimum-python", "minimum-rust", "release",
    "test (ubuntu-latest)", "test (macos-latest)", "test (windows-2025)",
}


def api(path, **fields):
    command = ["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"]
    if fields:
        command.extend(["--method", "PUT"])
        for key, value in fields.items():
            command.extend(["-f", f"{key}={value}"])
    return json.loads(subprocess.check_output(command))


def check_and_merge(run, repo):
    """Return a manual-review reason, or None after a successful merge."""
    if (run["event"] != "pull_request" or run["conclusion"] != "success"
            or run["path"] != ".github/workflows/ci.yml"
            or run["actor"]["login"] != BOT or run["head_repository"]["full_name"] != repo
            or len(run["pull_requests"]) != 1):
        return "unexpected CI run"

    link = run["pull_requests"][0]
    number, head, base = link["number"], run["head_sha"], link["base"]["sha"]
    branch = run["head_branch"]
    if (not re.fullmatch(r"dependabot/cargo/security-fixes-[a-z0-9]+", branch)
            or link["head"]["sha"] != head or link["base"]["ref"] != "master"):
        return "unexpected branch or revision"

    pr = api(f"pulls/{number}")
    if (pr["state"] != "open" or pr["draft"] or pr["user"]["login"] != BOT
            or pr["head"]["repo"]["full_name"] != repo or pr["head"]["ref"] != branch
            or pr["head"]["sha"] != head or pr["base"]["ref"] != "master"
            or pr["base"]["sha"] != base or pr["commits"] != 1 or pr["changed_files"] != 1):
        return "PR is no longer a single current Dependabot change"

    commit = api(f"commits/{head}")
    if ((commit["author"] or {}).get("login") != BOT
            or not commit["commit"]["verification"]["verified"]
            or [parent["sha"] for parent in commit["parents"]] != [base]):
        return "unverified commit or different parent"

    # Check the group recorded in the signed commit, never the editable PR
    # title or body. CI also checks that this group is security-only.
    groups = re.findall(r"^  dependency-group: (.+)$", commit["commit"]["message"], re.M)
    if set(groups) != {"security-fixes"}:
        return "missing or unexpected Dependabot group"
    files = commit["files"]
    if len(files) != 1 or files[0]["filename"] != "Cargo.lock" or files[0]["status"] != "modified":
        return "change is not confined to the existing Cargo.lock"

    # A successful workflow can include skipped jobs. Require every check
    # on this attempt, even when someone reran only a subset of failures.
    jobs = api(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs")["jobs"]
    passed = {job["name"] for job in jobs if job["conclusion"] == "success"}
    if missing := REQUIRED - passed:
        return "checks missing or unsuccessful: " + ", ".join(sorted(missing))

    if api("git/ref/heads/master")["object"]["sha"] != base:
        return "master advanced, rebase and retest"
    # GitHub rejects the merge if Dependabot has since updated the head.
    result = api(f"pulls/{number}/merge", sha=head, merge_method="squash")
    if not result["merged"]:
        raise RuntimeError("GitHub declined the merge")
    print(f"Merged PR #{number} at {result['sha']}")
    return None


if __name__ == "__main__":
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text(encoding="utf-8"))
    reason = check_and_merge(event["workflow_run"], os.environ["GITHUB_REPOSITORY"])
    if reason:
        print(f"Manual review: {reason}")
