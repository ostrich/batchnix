#!/usr/bin/env python3
"""Run console utility and interrupt recovery scenarios."""

import argparse
import hashlib
import json
import os
import sys
from pathlib import Path

from console.interactive import interrupt_recovery, startup_scripts, unix_editor_smoke
from console.torture import run_torture_terminal
from console.utilities import SCENARIOS, run_command_scenarios
from workspace import NATIVE, workspace


def terminal_coverage():
    return {option: scenario.name for scenario in SCENARIOS for option in scenario.switches}


def candidate_identity(path):
    return {"sha256": hashlib.sha256(path.read_bytes()).hexdigest(), "platform": sys.platform}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--binary", type=Path)
    target.add_argument("--reference", action="store_true")
    parser.add_argument("--interactive-only", action="store_true")
    parser.add_argument("--results", type=Path, help="Write candidate results for the conformance coverage check")
    parser.add_argument("--suite", choices=("standard", "torture"), default="standard")
    cli = parser.parse_args()
    if cli.results and (cli.reference or cli.interactive_only or cli.suite != "standard"):
        parser.error("--results requires a complete candidate run")
    if cli.interactive_only and cli.suite == "torture":
        parser.error("--interactive-only applies to the standard suite")
    if cli.results:
        cli.results.unlink(missing_ok=True)
    if cli.reference:
        if not NATIVE:
            parser.error("Windows required for stock cmd.exe")
        executable = Path(os.environ["SystemRoot"]) / "System32/cmd.exe"
    else:
        executable = cli.binary.resolve(strict=True)
    if cli.suite == "torture":
        return run_torture_terminal(executable, cli.reference)
    passed = []
    if not cli.interactive_only:
        with workspace("batchnix-utilities-") as root:
            passed.extend(run_command_scenarios(executable, cli.reference, root))
    with workspace("batchnix-interactive-") as root:
        interrupt_recovery(executable, cli.reference, root)
    passed.append("interrupt")
    if not cli.reference:
        with workspace("batchnix-startup-") as root:
            startup_scripts(executable, root)
        passed.append("startup")
    if not (NATIVE or cli.reference or cli.interactive_only):
        with workspace("batchnix-editor-") as root:
            unix_editor_smoke(str(executable), root)
        print("PASS terminal.editor", flush=True)
        passed.append("editor")
    if cli.results:
        cli.results.write_text(json.dumps({"candidate": candidate_identity(executable), "passed": passed}) + "\n",
                               encoding="utf-8")


if __name__ == "__main__":
    raise SystemExit(main())
