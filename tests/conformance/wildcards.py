#!/usr/bin/env python3
"""Compare the same wildcard fixtures across stock Windows commands and Batchnix."""

import argparse
from collections import Counter
from pathlib import Path

from differential import compare_case, provenance, write_json
from fixtures import executable_workspace
from workloads import wildcard_matrix
from workspace import NATIVE, workspace


def probe_short_name():
    import ctypes

    with workspace("batchnix-wildcard-alias-") as root:
        target = root / wildcard_matrix.LONG_NAME
        target.touch()
        get_short_name = ctypes.WinDLL("kernel32", use_last_error=True).GetShortPathNameW
        get_short_name.argtypes = (ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_uint32)
        get_short_name.restype = ctypes.c_uint32
        length = get_short_name(str(target), None, 0)
        if not length:
            return None
        short_path = ctypes.create_unicode_buffer(length)
        if not 0 < get_short_name(str(target), short_path, length) < length:
            return None
        name = Path(short_path.value).name
        return name if "~" in name and name.casefold() != target.name.casefold() else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--only", default="", help="run case IDs starting with this prefix")
    args = parser.parse_args()
    if not NATIVE:
        parser.error("The matrix requires stock Windows")
    binary = args.binary.resolve(strict=True)
    short_name = probe_short_name()
    metadata = provenance(binary)
    selected = [case for case in wildcard_matrix.cases(short_name)
                if case["id"].startswith(args.only)]
    if not selected:
        parser.error("No matching wildcard cases")
    args.output.mkdir(parents=True)
    counts = Counter()
    commands = {}
    with executable_workspace() as programs:
        for case in selected:
            identifier = case["id"]
            command = case["covers"][0]
            status, observations = compare_case(case, binary, programs)
            counts[status] += 1
            commands.setdefault(command, Counter())[status] += 1
            write_json(args.output / f"{identifier}.json", {
                "id": identifier, "case": case, "status": status, **observations,
            })
            if status != "match":
                print(status.upper(), identifier, flush=True)
    write_json(args.output / "summary.json", {
        **metadata, "short_alias": short_name, "counts": counts, "commands": commands,
    })
    print(", ".join(f"{name} {count}" for name, count in sorted(counts.items())))
    return int(any(counts[name] for name in ("difference", "timeout", "unstable")))


if __name__ == "__main__":
    raise SystemExit(main())
