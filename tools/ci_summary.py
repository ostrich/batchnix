"""Summarize failed CI steps without publishing full logs or host metadata."""

import html
import json
import os
from pathlib import Path
import re


def cell(value):
    # Render log fragments as literal text, even inside a Markdown table.
    text = " ".join(str(value).split())
    if len(text) > 200:
        text = text[:199] + "…"
    return "<code>" + html.escape(text).replace("|", "&#124;").replace("`", "&#96;") + "</code>"


def mismatches(log):
    """Read just the case ID and first changed lines from run.py's unified diff."""
    case = None
    count = 0
    with log.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            if line.startswith("FAIL "):
                if case:
                    yield case
                count += 1
                if count > 5:
                    yield ["More cases in the artifact"]
                    return
                case = [line[5:].strip()]
            elif case and line.startswith(("- ", "+ ")) and len(case) < 5:
                case.append(line.strip())
    if case:
        yield case


def runner_rows(directory, label):
    try:
        report = json.loads((directory / "summary.json").read_text(encoding="utf-8"))
        if report.get("status") == "setup-error":
            return [(label, "Setup error", "See job log")]
        rows = []
        for step in report["steps"]:
            name, exit_code = step["name"], step["exit"]
            if not exit_code:
                continue
            details = [f"Exit {exit_code}"]
            # Never use an arbitrary report field as a path.
            if re.fullmatch(r"(replay|reference)(-[a-z0-9-]+)?", name):
                try:
                    for case in mismatches(directory / f"{name}.log"):
                        details.extend(case)
                except OSError:
                    pass
            rows.append((label, name, *details))
        if rows:
            return rows
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        pass
    return [(label, "No usable failure report", "See job log")]


def render(root, steps):
    rows = []
    for name, step in steps.items():
        if step["outcome"] != "failure":
            continue
        if name in ("candidate", "reference"):
            label = "Batchnix" if name == "candidate" else "Stock Windows"
            rows.extend(runner_rows(root / name, label))
        else:
            rows.append(("CI", name, "See job log"))
    lines = ["### CI failures", "", "Stage | Check | Details", "--- | --- | ---"]
    for stage, check, *details in rows:
        lines.append(f"{cell(stage)} | {cell(check)} | " + "<br>".join(map(cell, details)))
    lines.extend(["", "Diff lines show expected (−) and observed (+) values. "
                  "See the job log and any uploaded test results for full details."])
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as output:
        output.write(render(Path("target/test-results"), json.loads(os.environ["CI_STEPS"])))
