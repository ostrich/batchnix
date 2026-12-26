"""Exercise the sandbox against checked-in XCOPY observations without a VM."""

from base64 import b64decode
import json
from pathlib import Path

from workloads.utility_suites import xcopy

from ..isolated.worker import FILES


def verify(run):
    snapshot = Path(__file__).resolve().parents[2] / "xcopy-windows.json"
    cases = json.loads(snapshot.read_text(encoding="utf-8"))["cases"]
    checked = 0
    for case in xcopy.cases():
        if not case["id"].startswith("xcopy-torture.switches."):
            continue
        if {name: text.encode() for name, text in case["files"].items()} != FILES:
            raise ValueError("XCOPY fixture differs from the compact fixture")
        expected = cases[case["id"]]["observation"]
        actual = run(case["script"][0])
        # The utility snapshot tracks content and directory shape, but
        # predates the compact runner's per-entry attribute checks.
        tree = {}
        for directory, artifact in expected["artifacts"].items():
            tree[directory] = {"directory": True}
            for name, item in artifact["tree"].items():
                if "bytes" in item:
                    item = {"bytes": b64decode(item["bytes"]).hex()}
                tree[f"{directory}/{name}"] = item
        observed = {name: {k: v for k, v in entry.items() if k != "attributes"}
                    for name, entry in actual["tree"].items()}
        if observed != tree or any(actual[k] != expected[k] for k in ("exit", "stdout", "stderr")):
            raise RuntimeError(f"Mismatch for {case['id']}: {actual!r}")
        checked += 1
    if not checked:
        raise RuntimeError("No XCOPY reference cases found")
    print(f"{checked} stock XCOPY comparisons passed")
