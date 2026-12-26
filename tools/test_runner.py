#!/usr/bin/env python3
"""Run Batchnix release test jobs on this machine or on an SSH host."""

import argparse
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile

import test_transport


WINDOWS = os.name == "nt"
ROOT = Path(__file__).resolve().parents[1]
CONFORMANCE = ROOT / "tests/conformance"
sys.path.insert(0, str(CONFORMANCE))
from inventory import SUITE_PREFIXES
from reference import windows_metadata
from workloads import WORKLOADS
from differential import nonnegative, positive
from workloads.differential.cases import PROFILE_COMMANDS


def parse_args(arguments):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ssh", metavar="DESTINATION", help="OpenSSH destination or config alias")
    parser.add_argument("--remote-python", default=None,
                        help="Python launcher on the SSH host (default python3, or use 'py -3')")
    parser.add_argument("--output", type=Path, help="new directory for job results")
    parser.add_argument("--fixture-dir", type=Path, help="directory of target-native fixture executables")
    jobs = parser.add_subparsers(dest="job", required=True)
    for name in ("candidate", "reference", "record"):
        job = jobs.add_parser(name)
        suites = list(SUITE_PREFIXES)
        if name != "record":
            suites.append("all")
        job.add_argument("--suite", choices=suites, default="standard")
        job.add_argument("--only", default="", help="case ID prefix")
        if name == "record":
            job.add_argument("--refresh", action="append", default=[], metavar="PREFIX")
        else:
            job.add_argument("--stress-profile", choices=("quick", "full"), default="quick")
    jobs.choices["candidate"].add_argument("--binary", type=Path, help="target-native Batchnix binary")
    wildcards = jobs.add_parser("wildcards")
    wildcards.add_argument("--binary", type=Path, help="target-native Batchnix binary")
    wildcards.add_argument("--only", default="", help="case ID prefix")
    differential = jobs.add_parser("differential")
    differential.add_argument("--binary", type=Path, help="target-native Batchnix binary")
    differential.add_argument("--profile", choices=PROFILE_COMMANDS, default="quick")
    differential.add_argument("--command", action="append",
                              choices=sorted({name for profile in PROFILE_COMMANDS.values()
                                              for name in profile}))
    differential.add_argument("--seed", type=int, default=1)
    differential.add_argument("--count", type=positive, default=100)
    differential.add_argument("--start", type=nonnegative, default=0)
    # Accept connection and output options on either side of the job name.
    for job in jobs.choices.values():
        job.add_argument("--ssh", default=argparse.SUPPRESS)
        job.add_argument("--remote-python", default=argparse.SUPPRESS)
        job.add_argument("--output", type=Path, default=argparse.SUPPRESS)
        job.add_argument("--fixture-dir", type=Path, default=argparse.SUPPRESS)
    args = parser.parse_args(arguments)
    if getattr(args, "suite", None) == "all" and args.only:
        parser.error("--suite all cannot be combined with --only")
    if args.output is None:
        parser.error("--output is required")
    if args.remote_python and not args.ssh:
        parser.error("--remote-python requires --ssh")
    if args.job == "differential" and set(args.command or ()) - PROFILE_COMMANDS[args.profile].keys():
        parser.error("--command must belong to the selected profile")
    return args


def conformance_script(script, *arguments):
    return [sys.executable, "-u", str(CONFORMANCE / script), *map(str, arguments)]


def replay_steps(args, binary, output):
    candidate = args.job == "candidate"
    binary_args = ["--binary", binary] if candidate else []
    terminal_args = binary_args if candidate else ["--reference"]
    mode = "run" if candidate else "reference"
    suites = SUITE_PREFIXES if args.suite == "all" else [args.suite]
    for suite in suites:
        filters = ["--suite", suite]
        if args.only:
            filters += ["--only", args.only]
        filters += ["--stress-profile", args.stress_profile]
        name = "replay" if candidate else "reference"
        if candidate and suite == "standard" and not args.only:
            report = output / "terminal.json"
            yield "terminal", conformance_script("terminal.py", *terminal_args, "--results", report)
            # In an all-suite run a failed terminal check is already recorded.
            # Still run the standard cases when that check produced no report.
            if args.suite != "all" or report.is_file():
                filters += ["--terminal-results", report]
        if suite != "standard":
            name += "-" + suite
        yield name, conformance_script("run.py", mode, *binary_args, *filters)
        if not candidate and suite == "standard" and not args.only:
            yield "reference-terminal", conformance_script("terminal.py", *terminal_args)
        if args.suite == "all" and suite == "torture":
            yield name + "-terminal", conformance_script("terminal.py", *terminal_args, "--suite", suite)


def planned_steps(args, binary, output, snapshot):
    supplied_binary = getattr(args, "binary", None)
    job = args.job
    if job == "candidate":
        # An unfiltered candidate run validates the checkout as well as the binary.
        # A supplied binary can be replayed on a host without a Rust toolchain.
        if args.suite in ("standard", "all") and not args.only and not supplied_binary:
            yield "format", ["cargo", "fmt", "--check"]
            yield "clippy", ["cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings"]
            yield "rust-tests", ["cargo", "test", "--locked"]
            yield "python-tests", [sys.executable, "-m", "unittest", "discover", "-s", "tests/conformance"]
        if not supplied_binary:
            yield "build", ["cargo", "build", "--locked"]
        if args.suite in ("standard", "all") and not args.only:
            yield "debug-adapter", [sys.executable, "-u", "tests/debug_adapter.py", str(binary)]
            count = 200 if args.stress_profile == "full" else 12
            yield "debugger", [sys.executable, "-u", "tests/debugger_stress.py", str(binary),
                               "--count", str(count), *(["--reference"] if WINDOWS else [])]
    if job in ("candidate", "reference"):
        yield from replay_steps(args, binary, output)
    elif job == "record":
        filters = ["--suite", args.suite]
        if args.only:
            filters += ["--only", args.only]
        for prefix in args.refresh:
            filters += ["--refresh", prefix]
        yield "record", conformance_script("run.py", "record", "--expectations", snapshot, *filters)
    else:
        if not supplied_binary:
            yield "build", ["cargo", "build", "--locked"]
        if job == "wildcards":
            yield "wildcards", conformance_script("wildcards.py", "--binary", binary,
                                                  "--output", output / "results", "--only", args.only)
        else:
            options = ["--profile", args.profile, "--seed", args.seed, "--count", args.count,
                       "--start", args.start]
            for command in args.command or ():
                options += ["--command", command]
            yield "differential", conformance_script("differential.py", "run", "--binary", binary,
                                                      "--output", output / "results", *options)


def run_step(name, command, output, env, emit):
    emit(f"Running {name}\n")
    with (output / f"{name}.log").open("w", encoding="utf-8") as log:
        with subprocess.Popen(command, cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              text=True, encoding="utf-8", errors="replace") as process:
            for line in process.stdout:
                log.write(line)
                emit(line)
        return process.returncode


def fixture_overrides(directory):
    if not directory.is_dir():
        raise ValueError("The fixture directory must exist")
    keys = {"BATCHNIX_INTERRUPT_FIXTURE"} | {
        workload.program.override for workload in WORKLOADS.values() if workload.program
    }
    fixtures = {}
    for key in sorted(keys):
        filename = key.removeprefix("BATCHNIX_").lower().replace("_", "-") + ".exe"
        path = directory / filename
        if path.is_file():
            fixtures[key] = path
    if not fixtures:
        raise ValueError("The fixture directory does not contain a recognized fixture executable")
    return fixtures


def execute(args, output, emit):
    selection = {name: getattr(args, name) for name in
                 ("suite", "only", "refresh", "stress_profile", "profile", "command", "seed", "count", "start")
                 if hasattr(args, name)}
    summary = {"job": args.job, "platform": sys.platform, "architecture": platform.machine(),
               "selection": selection, "steps": [], "status": "setup-error"}
    code = 2
    try:
        if args.job != "candidate" and not WINDOWS:
            raise ValueError(f"{args.job} requires stock Windows on the execution host")
        if args.job == "reference":
            summary["reference_host"] = windows_metadata()
        supplied_binary = getattr(args, "binary", None)
        if args.job in ("candidate", "differential", "wildcards") and not supplied_binary:
            if not shutil.which("cargo"):
                raise ValueError("Cargo is missing from PATH on the execution host")
        env = dict(os.environ, CARGO_TARGET_DIR=str(ROOT / "target"), PYTHONIOENCODING="utf-8",
                   BATCHNIX_STRESS_FAILURES=str(output / "stress-failures"))
        env.pop("CARGO_BUILD_TARGET", None)
        if fixtures := getattr(args, "fixtures", None):
            env.update({key: str(path) for key, path in fixtures.items()})
        binary = (Path(supplied_binary).resolve(strict=True) if supplied_binary else
                  ROOT / "target/debug" / ("batchnix.exe" if WINDOWS else "batchnix"))
        if supplied_binary and not binary.is_file():
            raise ValueError("The supplied Batchnix binary must be a file")
        with tempfile.TemporaryDirectory(dir=output, prefix=".record-") as pending:
            snapshot = None
            if args.job == "record":
                name = "windows.json" if args.suite == "standard" else f"{args.suite}-windows.json"
                snapshot = Path(pending) / name
                if args.only or args.refresh:
                    shutil.copyfile(CONFORMANCE / name, snapshot)
            failed = []
            for step, command in planned_steps(args, binary, output, snapshot):
                result = run_step(step, command, output, env, emit)
                summary["steps"].append({"name": step, "exit": result})
                if result:
                    failed.append(step)
                    # Independent suites can still diagnose other regressions.
                    # Never replay a stale binary after a failed build.
                    if getattr(args, "suite", None) != "all" or step == "build":
                        break
            if failed:
                emit(f"Failed steps: {', '.join(failed)}\n")
                summary["status"] = "test-failed"
                code = 1
            else:
                if snapshot:
                    snapshot.replace(output / snapshot.name)
                summary["status"] = "passed"
                code = 0
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        emit(f"Setup failed: {error}\n")
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    return code


def main(arguments=None):
    args = parse_args(arguments)
    output = args.output.resolve()
    try:
        output.mkdir(parents=True, exist_ok=False)
    except OSError as error:
        print(f"Cannot create output directory: {error}", file=sys.stderr)
        return 2
    emit = lambda message: print(message, end="", flush=True)
    if args.fixture_dir:
        try:
            args.fixtures = fixture_overrides(args.fixture_dir.resolve())
        except (OSError, ValueError) as error:
            emit(f"Setup failed: {error}\n")
            (output / "summary.json").write_text('{"status": "setup-error"}\n', encoding="utf-8")
            return 2
    if args.ssh:
        request = vars(args).copy()
        for name in ("ssh", "remote_python", "output", "fixture_dir"):
            del request[name]
        binary = request.pop("binary", None)
        return test_transport.run_remote(ROOT, args.ssh, args.remote_python or "python3",
                                         request, output, emit, binary)
    return execute(args, output, emit)


if __name__ == "__main__":
    raise SystemExit(main())
