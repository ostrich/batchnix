"""Check ordering and record conservation on a multi-run SORT workload."""

import argparse
import os
from pathlib import Path
import random
import subprocess
import tempfile

IDENTIFIERS = 40_000
CASE_MARKERS = (b"A", b"a")
PADDING = b"x" * 1000


def sort_key(identifier):
    # A permutation over 4096 keys gives distinct records the same column key.
    return (identifier * 4051) % 4096


def record(identifier, occurrence):
    return (
        f"{identifier:06}|{sort_key(identifier):04}|".encode("ascii")
        + CASE_MARKERS[occurrence]
        + PADDING
    )


def write_input(path):
    order = list(range(2 * IDENTIFIERS))
    random.Random(5413).shuffle(order)
    with path.open("wb") as stream:
        for index in order:
            identifier, occurrence = divmod(index, 2)
            stream.write(record(identifier, occurrence) + b"\r\n")
    return path.stat().st_size


def check_output(path, *, unique, reverse):
    seen = bytearray(IDENTIFIERS)
    previous_key = None
    count = 0
    with path.open("rb") as stream:
        for count, line in enumerate(stream, 1):
            if not line.endswith(b"\r\n"):
                raise ValueError(f"record {count} has no CRLF terminator")
            value = line[:-2]
            try:
                identifier = int(value[:6])
                occurrence = CASE_MARKERS.index(value[12:13])
            except ValueError:
                raise ValueError(f"record {count} has an invalid identifier or marker") from None
            if not 0 <= identifier < IDENTIFIERS or value != record(identifier, occurrence):
                raise ValueError(f"record {count} differs from input record {identifier}")
            bit = 1 << occurrence
            if (unique and seen[identifier]) or seen[identifier] & bit:
                raise ValueError(f"record {count} repeats input record {identifier}")
            seen[identifier] |= bit

            key = sort_key(identifier)
            if previous_key is not None and (
                (reverse and key > previous_key) or (not reverse and key < previous_key)
            ):
                raise ValueError(f"record {count} has key {key} after {previous_key}")
            previous_key = key
    expected = IDENTIFIERS if unique else 2 * IDENTIFIERS
    if count != expected:
        raise ValueError(f"expected {expected} records, got {count}")
    return count


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--binary", type=Path)
    target.add_argument("--reference", action="store_true", help="run stock Windows SORT")
    args = parser.parse_args()
    if args.reference and os.name != "nt":
        parser.error("--reference requires Windows")
    if args.reference:
        command = [str(Path(os.environ["SystemRoot"]) / "System32" / "sort.exe")]
    else:
        command = [str(args.binary.resolve()), "/C"]

    failed = False
    with tempfile.TemporaryDirectory(prefix="batchnix-sort-spill-") as directory:
        root = Path(directory)
        (root / "runs").mkdir()
        size = write_input(root / "input.dat")
        print(f"Input has {2 * IDENTIFIERS:,} shuffled records, {size:,} bytes", flush=True)
        for label, unique, reverse in (("forward", False, False), ("reverse-unique", True, True)):
            options = ["/L", "C", "/+8", "/T", "runs", "/O", "result.dat"]
            if args.reference:
                # Use a budget below the fixture size so stock SORT also has to spill.
                options += ["/M", "16384"]
            if reverse:
                options.append("/R")
            if unique:
                options.append("/UNIQUE")
            options.append("input.dat")
            invocation = command + options if args.reference else command + ["sort " + " ".join(options)]
            result = root / "result.dat"
            result.unlink(missing_ok=True)
            try:
                completed = subprocess.run(invocation, cwd=root, capture_output=True, timeout=120)
                if completed.returncode or completed.stdout or completed.stderr:
                    raise ValueError(
                        f"exit {completed.returncode}, "
                        f"stdout {completed.stdout!r}, stderr {completed.stderr!r}"
                    )
                count = check_output(result, unique=unique, reverse=reverse)
                if any((root / "runs").iterdir()):
                    raise ValueError("temporary sort run files remain")
            except (OSError, ValueError, subprocess.TimeoutExpired) as error:
                failed = True
                print(f"FAIL sort-spill.{label} {error}", flush=True)
            else:
                print(f"PASS sort-spill.{label} {count:,} records verified", flush=True)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
