"""Select platform and audit checks from the entire tested diff."""

import os
from pathlib import Path
import re
import subprocess

PROSE = {
    b"README.md", b"tests/README.md", b"docs/usage.md", b"docs/architecture.md",
    b"docs/compatibility.md", b"docs/performance.md",
}
MANUAL = {b"docs/batchnix.1", b"tools/check_manpage.py"}


def classify(diff):
    # --no-renames exposes both sides of a rename. A deletion, type change
    # or unfamiliar path always keeps the complete matrix.
    if not diff or not diff.endswith(b"\0"):
        return "all"
    fields = diff[:-1].split(b"\0")
    if len(fields) % 2 or set(fields[::2]) != {b"M"}:
        return "all"
    paths = set(fields[1::2])
    if paths <= PROSE:
        return "prose"
    if paths <= PROSE | MANUAL:
        return "manpage"
    return "all"


def select(base):
    # Run the audit as well as the full matrix when the comparison is unavailable.
    if not re.fullmatch("[0-9a-f]{40}", base) or base == "0" * 40:
        return "all", True
    diff = subprocess.run(["git", "diff", "--no-renames", "--name-status", "-z",
                           base, "HEAD", "--"], stdout=subprocess.PIPE)
    if diff.returncode or not diff.stdout:
        return "all", True
    paths = set(diff.stdout.split(b"\0")[1::2])
    audit = bool(paths & {b"Cargo.toml", b"Cargo.lock", b".github/workflows/ci.yml",
                          b"tools/ci_paths.py"})
    return classify(diff.stdout), audit


if __name__ == "__main__":
    base = os.environ["BASE_SHA"]
    scope, audit = select(base)
    print(f"CI scope: {scope}")
    if scope != "all":
        subprocess.run(["git", "diff", "--check", base, "HEAD", "--"], check=True)
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
        print(f"scope={scope}", file=output)
        print(f"audit={str(audit).lower()}", file=output)
