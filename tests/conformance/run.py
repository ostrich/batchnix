#!/usr/bin/env python3
"""Capture Windows command behavior and replay it against Batchnix."""

import argparse
import difflib
import json
import subprocess
from pathlib import Path

from capture import matches_workload_expectation, observe
from fixtures import HERE, executable_workspace, fingerprint
from inventory import SUITE_PREFIXES, load_case_inventory, read_json
from observations import normalize_observation
from reference import add_reference, empty_snapshot, load_snapshot, verify_snapshot, windows_metadata, write_snapshot
from terminal import terminal_coverage
from workspace import NATIVE


def verify_registry(candidate, catalog):
    result = subprocess.run([str(candidate), "/C", "HELP"], capture_output=True, check=True, timeout=8)
    headings = {"Shell commands", "Bundled companion commands"}
    names = {name for line in result.stdout.decode().splitlines() if line not in headings
             for name in line.split()}
    expected = {name for entry in catalog for name in entry["names"]}
    if names != expected:
        raise ValueError(f"Catalog drift. Uncatalogued {sorted(names - expected)}, absent {sorted(expected - names)}")


def record(args, all_cases, selected, programs):
    partial = args.refresh or args.only
    snapshot = load_snapshot(args.expectations) if partial and args.expectations.exists() else empty_snapshot()
    entries = snapshot["cases"]
    reference = add_reference(snapshot, windows_metadata())
    if args.refresh:
        selected = [case for case in selected
                    if entries.get(case["id"], {}).get("fingerprint") != fingerprint(case)
                    or any(case["id"].startswith(prefix) for prefix in args.refresh)]
    for case in selected:
        identifier = case["id"]
        print(f"Recording {identifier}", flush=True)
        observation, invocation = observe(case, programs=programs, use_reference=True, recording=True)
        if observation.get("timeout"):
            raise ValueError(f"Timed-out reference case {identifier}: {invocation!r}")
        if case.get("stress") or case.get("suite", "standard") != "standard":
            if not matches_workload_expectation(case, observation):
                raise ValueError(f"Unexpected workload outcome in {identifier}: {observation}")
            repeat, _ = observe(case, programs=programs, use_reference=True, expected=observation)
            if normalize_observation(case, repeat) != normalize_observation(case, observation):
                raise ValueError(f"Non-repeatable Windows observation in {identifier}")
        # Store only what replay compares. Raw listings can include the Windows
        # account, volume label, serial number and available disk space.
        observation = normalize_observation(case, observation)
        entries[identifier] = {"observation": observation, "fingerprint": fingerprint(case), "reference": reference}
    write_snapshot(args.expectations, snapshot, all_cases)


def expected_observation(case, entry, use_reference):
    expected = entry["observation"]
    if not use_reference and not NATIVE:
        expected = case.get("host_expectations", {}).get("posix", expected)
        if case.get("windows_bytes") and not case.get("raw_bytes"):
            expected = expected.copy()
            if case.get("raw_stderr") and "windows_bytes" in expected:
                expected["windows_bytes"] = {"stderr": expected["windows_bytes"]["stderr"]}
            else:
                expected.pop("windows_bytes", None)
        if expected["exit"] > 255:
            expected = {**expected, "exit": expected["exit"] & 255}
    return expected


def report_difference(identifier, expected, observed, entry, snapshot, stress, invocation):
    print(f"FAIL {identifier}")
    print(f"Invocation: {invocation!r}")
    print(f"Reference: {snapshot['references'][entry['reference']]}")
    if stress:
        def checkpoints(result):
            return [line for line in result.get("stdout", "").splitlines() if line.startswith("CHECKPOINT ")]
        observed_steps = checkpoints(observed)
        for index, step in enumerate(checkpoints(expected)):
            if observed_steps[index:index + 1] != [step]:
                print(f"First divergent checkpoint was expected to be {step}")
                break
    for line in difflib.unified_diff(
        json.dumps(expected, indent=2, sort_keys=True).splitlines(),
        json.dumps(observed, indent=2, sort_keys=True).splitlines(),
        fromfile="Windows reference", tofile="observed", lineterm="",
    ):
        print(line)


def show_output(identifier, observation):
    status = "timed out" if observation.get("timeout") else f"exit {observation['exit']}"
    print(f"OUTPUT {identifier} ({status})")
    for stream in ("stdout", "stderr"):
        value = observation.get(stream, "")
        if not value:
            print(f"  {stream}: (empty)")
            continue
        print(f"  {stream}:")
        # Show control bytes without letting the test move the cursor or alter the terminal.
        for line in value.removesuffix("\n").split("\n"):
            visible = "".join(ch if ch.isprintable() else ascii(ch)[1:-1] for ch in line)
            print(f"    {visible}")


def replay(args, cases, snapshot, candidate, programs):
    use_reference = args.mode == "reference"
    passed = set()
    for case in cases:
        identifier = case["id"]
        entry = snapshot["cases"][identifier]
        expected = expected_observation(case, entry, use_reference)
        normalized_expected = normalize_observation(case, expected)
        stress = case.get("stress")
        retain = stress or case.get("suite", "standard") != "standard"
        repetitions = 2 if stress and stress["profile"] == "full" else 1
        for _ in range(repetitions):
            try:
                observed, invocation = observe(case, candidate, programs=programs, use_reference=use_reference,
                                               expected=expected if retain else None)
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                raise RuntimeError(f"{identifier}: {error}") from error
            if args.show_output:
                show_output(identifier, observed)
            normalized_observed = normalize_observation(case, observed)
            if normalized_observed != normalized_expected:
                break
        else:
            passed.add(identifier)
            continue
        report_difference(identifier, normalized_expected, normalized_observed, entry, snapshot, retain, invocation)
    failed = len(cases) - len(passed)
    print(f"{len(passed)}/{len(cases)} matched, {failed} failed")
    return passed, failed == 0


def coverage_report(catalog, cases):
    terminal = terminal_coverage()
    print("| Command | Linked command cases | Linked terminal cases | Switches without a linked case | Documented interface |")
    print("| --- | ---: | ---: | --- | --- |")
    for entry in catalog:
        names = set(entry["names"])
        canonical = entry["names"][0]
        linked = [case for case in cases if names.intersection(case["covers"])]
        terminal_checks = {option: scenario for option, scenario in terminal.items()
                           if option.split(":")[0] in names}
        linked_switches = {option for case in linked for option in case.get("switches", ())} | terminal_checks.keys()
        missing = [option for option in entry["switches"] if canonical + ":" + option not in linked_switches]
        command = ", ".join(entry["names"])
        if entry.get("doc"):
            command = f"[{command}]({entry['doc']})"
        print(f"| {command} | {len(linked)} | {len(set(terminal_checks.values()))} | "
              f"{', '.join(missing)} | {entry['interface']} |")


def check_coverage(catalog, cases, passed, terminal_results):
    terminal = terminal_coverage()
    all_switches = {entry["names"][0] + ":" + option for entry in catalog for option in entry["switches"]}
    linked = {option for case in cases for option in case.get("switches", ())}
    if missing := all_switches - linked - terminal.keys():
        print(f"Switches without a linked case: {', '.join(sorted(missing))}")
        return False
    exercised = {option for case in cases if case["id"] in passed for option in case.get("switches", ())}
    pending = {scenario for option, scenario in terminal.items() if option not in exercised}
    if terminal_results is None:
        if pending:
            print(f"Terminal coverage not run here: {', '.join(sorted(pending))}")
        return True
    exercised.update(option for option, scenario in terminal.items() if scenario in terminal_results)
    if missing := all_switches - exercised:
        print(f"Switches without a passing case in this run: {', '.join(sorted(missing))}")
        return False
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("run", "record", "reference", "coverage"))
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--expectations", type=Path)
    parser.add_argument("--suite", choices=SUITE_PREFIXES, default="standard",
                        help="Select a conformance corpus")
    parser.add_argument("--only", default="", help="Case ID prefix")
    parser.add_argument("--stress-profile", choices=("quick", "full"), default="quick")
    parser.add_argument("--show-output", action="store_true",
                        help="Print exit status, stdout, and stderr for each replayed case")
    parser.add_argument("--refresh", action="append", default=[], metavar="PREFIX",
                        help="Re-record matching, new, or changed cases, retaining other observations")
    parser.add_argument("--terminal-results", type=Path,
                        help="Require passing terminal coverage from terminal.py --results")
    args = parser.parse_args()
    if args.show_output and args.mode not in ("run", "reference"):
        parser.error("--show-output requires run or reference mode")
    catalog, all_cases = load_case_inventory()
    all_cases = [case for case in all_cases if case.get("suite", "standard") == args.suite]
    if args.expectations is None:
        name = "windows.json" if args.suite == "standard" else f"{args.suite}-windows.json"
        args.expectations = HERE / name
    cases = [case for case in all_cases if case["id"].startswith(args.only)]
    if args.mode == "run" and not NATIVE:
        skipped = sum(bool(case.get("requires_windows")) for case in cases)
        cases = [case for case in cases if not case.get("requires_windows")]
        if skipped:
            print(f"Skipping {skipped} case(s) requiring Windows")
    if args.mode != "record" and args.stress_profile == "quick":
        cases = [case for case in cases if case.get("stress", {}).get("profile") != "full"]
    if not cases:
        parser.error("No matching cases")
    if args.refresh and (args.mode != "record" or any(
            not any(case["id"].startswith(prefix) for case in cases) for prefix in args.refresh)):
        parser.error("--refresh requires record mode and a prefix matching a selected case")
    if args.terminal_results and (args.mode != "run" or args.only or args.suite != "standard"):
        parser.error("--terminal-results requires an unfiltered candidate run")
    if args.mode in ("record", "reference") and not NATIVE:
        parser.error("Windows is required to run the reference")
    if args.mode == "record":
        with executable_workspace() as programs:
            record(args, all_cases, cases, programs)
        return 0

    snapshot = load_snapshot(args.expectations)
    verify_snapshot(snapshot, all_cases)
    if args.mode == "coverage":
        coverage_report(catalog, cases)
        return 0

    candidate = None
    results = None
    if args.mode == "run":
        if not args.binary:
            parser.error("--binary is required")
        candidate = args.binary.resolve(strict=True)
        verify_registry(candidate, catalog)
        if args.terminal_results:
            from terminal import candidate_identity
            report = read_json(args.terminal_results)
            if report["candidate"] != candidate_identity(candidate):
                parser.error("Terminal results belong to another candidate")
            results = set(report["passed"])
    with executable_workspace() as programs:
        passed, success = replay(args, cases, snapshot, candidate, programs)
    if args.mode == "run" and not args.only and args.suite == "standard":
        success = check_coverage(catalog, cases, passed, results) and success
    return int(not success)


if __name__ == "__main__":
    raise SystemExit(main())
