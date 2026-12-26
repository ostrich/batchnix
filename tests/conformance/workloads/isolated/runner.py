"""Record bounded command grammars in a disposable Windows VM and replay offline on Linux."""

import argparse
from collections import Counter
from functools import lru_cache
import json
from pathlib import Path

from observations import normalize_output
from reference import windows_metadata
from .sandbox import Sandbox
from .windows import Reference
from workloads.differential.reduction import signature


def observer(driver, normalize=None):
    # Many generated cases share the same shorter reproducer.
    @lru_cache(maxsize=4096)
    def run(line):
        try:
            result = driver.observe(line)
        except Exception as error:
            raise RuntimeError(f"Observation failed for {line!r}") from error
        root = Path(result.pop("root"))
        for stream in ("stdout", "stderr"):
            result[stream] = normalize_output(bytes.fromhex(result[stream]), root)
        return normalize(line, result) if normalize else result
    return run


def variants(case):
    return dict.fromkeys([case.line(), *(item.line() for item in case.reductions())])


def record(grammar, stream, run, seed, start, count, metadata=None):
    def write(obj):
        print(json.dumps(obj, separators=(",", ":")), file=stream)

    write({"format": grammar.FORMAT, "seed": seed, "start": start, "count": count, "windows": metadata})
    for index, case in grammar.generate(seed, start, count):
        write({"index": index, "line": case.line(),
               "observations": {line: run(line) for line in variants(case)}})


def compare(case, expected, run):
    # Always derive commands locally. A recording is data, never a script.
    line = case.line()
    reference = expected[line]
    candidate = run(line)
    difference = signature(reference, candidate)
    if not difference:
        return None
    report = {"line": line, "reference": reference, "candidate": candidate}
    for shorter in variants(case):
        if shorter == line:
            continue
        actual = run(shorter)
        if signature(expected[shorter], actual) == difference:
            report["reduced"] = {"line": shorter, "reference": expected[shorter], "candidate": actual}
            break
    return report


def replay(grammar, stream, output, run, only):
    header = json.loads(stream.readline())
    if header["format"] != grammar.FORMAT:
        raise ValueError("Unsupported reference format")
    seed, start, count = (header[key] for key in ("seed", "start", "count"))
    if only is not None and not start <= only < start + count:
        raise ValueError("Case outside the recorded range")
    failed = checked = 0
    for index, case in grammar.generate(seed, start, count):
        raw = stream.readline()
        if not raw:
            raise ValueError("Incomplete reference")
        if only is not None and only != index:
            continue
        row = json.loads(raw)
        if (row["index"] != index or row["line"] != case.line()
                or set(row["observations"]) != variants(case).keys()):
            raise ValueError(f"Recording does not match the grammar at {index}")
        report = compare(case, row["observations"], run)
        checked += 1
        if report:
            failed += 1
            print(json.dumps({"seed": seed, "index": index, **report}), file=output, flush=True)
    if stream.readline():
        raise ValueError("Unexpected trailing reference data")
    print(f"Seed {seed}: {checked - failed}/{checked} matched, {failed} differences")
    return int(bool(failed))


def main(grammar, description, *, baseline=None):
    parser = argparse.ArgumentParser(description=description)
    jobs = parser.add_subparsers(dest="job", required=True)
    commands = ["record", "smoke", "compare", "probe"]
    if baseline:
        commands.append("baseline")
    for name in commands:
        job = jobs.add_parser(name)
        if name == "record":
            job.add_argument("--disposable-vm", action="store_true", required=True,
                             help="Confirm this VirtualBox guest can be discarded")
            job.add_argument("--allow-elevated", action="store_true",
                             help="Accept administrator privileges inside the disposable guest")
            job.add_argument("--allow-network", action="store_true",
                             help="Keep guest networking available for SSH without mapped drives")
        else:
            job.add_argument("--binary", required=True, type=Path)
        if name in ("record", "smoke"):
            job.add_argument("--seed", type=int, default=1729)
            job.add_argument("--start", type=int, default=0)
            size = job.add_mutually_exclusive_group()
            size.add_argument("--count", type=int)
            size.add_argument("--profile", choices=list(grammar.PROFILES), default="quick")
        if name in ("record", "compare"):
            job.add_argument("--output", type=Path, required=True)
        if name == "compare":
            job.add_argument("--reference", type=Path, required=True)
            job.add_argument("--only", type=int)
    args = parser.parse_args()
    if args.job in ("record", "smoke"):
        count = args.count if args.count is not None else grammar.PROFILES[args.profile]
        if args.start < 0 or count <= 0 or args.start + count > grammar.SIZE:
            parser.error(f"Choose a nonempty range within 0..{grammar.SIZE - 1}")
    if args.job == "record":
        run = observer(Reference(allow_elevated=args.allow_elevated, allow_network=args.allow_network), grammar.normalize)
        with args.output.open("x", encoding="utf-8") as stream:
            record(grammar, stream, run, args.seed, args.start, count, windows_metadata())
        print(f"Recorded {count} cases and their reductions")
        return 0

    run = observer(Sandbox(args.binary), grammar.normalize)
    if args.job == "probe":
        print("Linux sandbox checks passed")
    elif args.job == "baseline":
        baseline(run)
    elif args.job == "smoke":
        commands = Counter()
        for index, case in grammar.generate(args.seed, args.start, count):
            result = run(case.line())
            if result["exit"] < 0:
                raise RuntimeError(f"Candidate terminated by signal at {index}: {case.line()}")
            commands[case.name] += 1
        print(f"Seed {args.seed}: {count} candidate cases, no reference comparison", dict(commands))
    else:
        with args.reference.open(encoding="utf-8") as source, args.output.open("x", encoding="utf-8") as output:
            return replay(grammar, source, output, run, args.only)
    return 0
