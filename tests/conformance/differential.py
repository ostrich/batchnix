#!/usr/bin/env python3
"""Discover, replay, and reduce differences against stock Windows utilities."""

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path

from capture import observe
from fixtures import executable_workspace
from observations import normalize_observation
from reference import windows_metadata
from workloads.differential.cases import PROFILE_COMMANDS, build_case, generate
from workloads.differential.reduction import reduce_scenario, signature
from workspace import NATIVE


def write_json(path, value):
    with path.open("x", encoding="utf-8", newline="\n") as stream:
        json.dump(value, stream, indent=2, ensure_ascii=True)
        stream.write("\n")


def compare(spec, identifier, binary, programs):
    return compare_case(build_case(spec, identifier), binary, programs)


def compare_case(case, binary, programs):
    def observation(reference):
        result, _ = observe(case, binary, programs=programs, use_reference=reference)
        return normalize_observation(case, result)

    reference = observation(True)
    candidate = observation(False)
    result = {"reference": reference, "candidate": candidate}
    if reference == candidate and not reference.get("timeout"):
        return "match", result

    # Re-run both sides in fresh workspaces. An unstable stock observation
    # never becomes an oracle for the reducer.
    second_reference = observation(True)
    second_candidate = observation(False)
    if reference != second_reference or candidate != second_candidate:
        return "unstable", {
            **result,
            "reference_repeat": second_reference,
            "candidate_repeat": second_candidate,
        }
    if reference.get("timeout") or candidate.get("timeout"):
        return "timeout", result
    return "difference", result


def inputs(args):
    profile = f"{args.profile}." if args.profile in {"interactions", "extended", "robocopy-stress"} else ""
    for command in dict.fromkeys(args.command or PROFILE_COMMANDS[args.profile]):
        for index in range(args.start, args.start + args.count):
            identifier = f"{command}-generated.{profile}{args.seed}.{index}"
            yield identifier, index, generate(command, args.seed, index, args.profile)


def provenance(binary):
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    return {"reference_host": windows_metadata(), "candidate_sha256": digest}


def discover(args, binary, programs):
    args.output.mkdir(parents=True, exist_ok=False)
    environment = provenance(binary)
    totals = Counter()
    commands = {}
    for identifier, index, spec in inputs(args):
        if index == args.start:
            print(f"Running {spec['command'].upper()} with seed {args.seed}", flush=True)
        status, result = compare(spec, identifier, binary, programs)
        totals[status] += 1
        commands.setdefault(spec["command"], Counter())[status] += 1
        if status != "match":
            finding = {
                "format": 1,
                "id": identifier,
                "seed": args.seed,
                "index": index,
                "profile": args.profile,
                **environment,
                "status": status,
                "scenario": spec,
                **result,
            }
            path = args.output / f"{identifier}.json"
            write_json(path, finding)
            print(f"{status.upper()} {identifier} {path}", flush=True)

    write_json(args.output / "summary.json", {**environment, "counts": totals, "commands": commands})
    print(", ".join(f"{status} {count}" for status, count in sorted(totals.items())))
    return int(bool(totals["difference"] or totals["unstable"] or totals["timeout"]))


def load_finding(path):
    finding = json.loads(path.read_text(encoding="utf-8"))
    if finding.get("format") != 1:
        raise ValueError("Unknown differential finding format")
    return finding


def replay(args, binary, programs):
    finding = load_finding(args.input)
    spec, identifier = finding["scenario"], finding["id"]
    status, result = compare(spec, identifier, binary, programs)
    if args.mode == "replay":
        print(json.dumps({"status": status, **result}, indent=2, ensure_ascii=True))
        return int(status != "match")

    if status != "difference" or finding["status"] != "difference":
        raise ValueError(f"Reduction requires a stable difference. Replay reported {status}")
    target = signature(finding["reference"], finding["candidate"])
    if signature(result["reference"], result["candidate"]) != target:
        raise ValueError("Replay no longer has the recorded difference signature")

    def reproduces(candidate):
        status, result = compare(candidate, identifier, binary, programs)
        return status == "difference" and signature(result["reference"], result["candidate"]) == target

    minimized, trials = reduce_scenario(spec, reproduces, args.max_trials)
    status, result = compare(minimized, identifier, binary, programs)
    if status != "difference" or signature(result["reference"], result["candidate"]) != target:
        raise ValueError("Reduced case failed its final replay")
    changed = minimized != spec
    write_json(
        args.output,
        {
            **finding,
            **provenance(binary),
            "scenario": minimized,
            **result,
            "reduction": {"trials": trials, "changed": changed},
        },
    )
    print(f"{'Reduced' if changed else 'Retained'} {identifier} after {trials} trials at {args.output}")
    return 0


def positive(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("expected a positive integer")
    return number


def nonnegative(value):
    number = int(value)
    if number < 0:
        raise argparse.ArgumentTypeError("expected a nonnegative integer")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    for mode in ("generate", "run"):
        options = modes.add_parser(mode)
        options.add_argument(
            "--command", action="append",
            choices=sorted({command for group in PROFILE_COMMANDS.values() for command in group}),
            help="repeat to select multiple",
        )
        options.add_argument("--seed", type=int, default=1)
        options.add_argument("--start", type=nonnegative, default=0, help="first case index")
        options.add_argument("--count", type=positive, default=100, help="cases per selected command")
        options.add_argument("--profile", choices=PROFILE_COMMANDS, default="quick")
        options.add_argument("--output", type=Path, required=True)
        if mode == "run":
            options.add_argument("--binary", type=Path, required=True)
    for mode in ("replay", "reduce"):
        options = modes.add_parser(mode)
        options.add_argument("input", type=Path)
        options.add_argument("--binary", type=Path, required=True)
        if mode == "reduce":
            options.add_argument("--output", type=Path, required=True)
            options.add_argument("--max-trials", type=positive, default=120)
    export = modes.add_parser("export", help="render a finding as an ordinary conformance case")
    export.add_argument("input", type=Path)
    export.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.mode in ("generate", "run") and args.command:
        unsupported = set(args.command) - PROFILE_COMMANDS[args.profile].keys()
        if unsupported:
            parser.error(f"--profile {args.profile} does not include {', '.join(sorted(unsupported))}")
    if args.mode == "generate":
        write_json(
            args.output,
            [
                {
                    "id": identifier,
                    "seed": args.seed,
                    "index": index,
                    "profile": args.profile,
                    "case": build_case(spec, identifier),
                }
                for identifier, index, spec in inputs(args)
            ],
        )
        return 0
    if args.mode == "export":
        finding = load_finding(args.input)
        write_json(args.output, [build_case(finding["scenario"], finding["id"])])
        return 0
    if not NATIVE:
        parser.error("Comparison and reduction require Windows to run the stock reference")
    binary = args.binary.resolve(strict=True)
    with executable_workspace() as programs:
        if args.mode == "run":
            return discover(args, binary, programs)
        return replay(args, binary, programs)


if __name__ == "__main__":
    raise SystemExit(main())
