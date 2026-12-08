#!/usr/bin/env python3
"""Find stock Windows SORT /M boundaries for ASCII records."""

import os
from pathlib import Path
import subprocess
import tempfile

LIMIT = 65_536


def fits(root, widths, count, memory, record_max, stdin):
    tails = [b" " + b"x" * (width - 9) + b"\r\n" for width in widths]
    data = b"".join(f"{count - position:08}".encode() + tails[position % len(tails)]
                    for position in range(count))
    output = root / "output.txt"
    output.unlink(missing_ok=True)
    sort = Path(os.environ["SystemRoot"]) / "System32/sort.exe"
    command = [str(sort), "/M", str(memory), "/REC", str(record_max),
               "/T", "scratch", "/O", output.name]
    if not stdin:
        source = root / "input.txt"
        source.write_bytes(data)
        command.append(source.name)
    result = subprocess.run(command, cwd=root, input=data if stdin else b"",
                            capture_output=True, timeout=8)
    if any((root / "scratch").iterdir()):
        raise RuntimeError("SORT left work files")
    if result.returncode == 0 and output.is_file() and output.stat().st_size == len(data):
        return True
    if (result.returncode == 1 and not output.exists()
            and b"Not enough main memory to complete the sort." in result.stderr):
        return False
    raise RuntimeError(f"Unexpected SORT result: {result.returncode}, {result.stderr!r}")


def boundary(root, widths, memory, record_max, stdin):
    def check(count):
        return fits(root, widths, count, memory, record_max, stdin)

    low, high = 0, 1024
    while check(high):
        if high == LIMIT:
            return f">= {LIMIT}"
        low, high = high, min(high * 2, LIMIT)
    while high - low > 1:
        middle = (low + high) // 2
        if check(middle):
            low = middle
        else:
            high = middle
    for _ in range(2):
        if not check(low) or check(high):
            raise RuntimeError("Non-repeatable SORT boundary")
    return f"{low} pass, {high} fail"


def main():
    if os.name != "nt":
        raise SystemExit("Run this probe on the en-US Windows reference VM")
    samples = [((width,), memory, 4096, False)
               for width in (16, 89, 512, 2048) for memory in (160, 256)]
    samples.extend([((89,), 160, 100, False), ((89,), 160, 8192, False),
                    ((89,), 160, 4096, True), ((89,), 80, 4096, False),
                    ((16, 512), 160, 4096, False), ((16, 512), 160, 4096, True),
                    ((16, 512), 160, 700, False)])
    with tempfile.TemporaryDirectory(prefix="batchnix-sort-probe-") as location:
        root = Path(location)
        (root / "scratch").mkdir()
        for widths, memory, record_max, stdin in samples:
            outcome = boundary(root, widths, memory, record_max, stdin)
            source = "stdin" if stdin else "file"
            widths_label = "/".join(map(str, widths))
            print(f"{widths_label:>6} bytes, /M {memory:3}, /REC {record_max:4}, {source}: {outcome}", flush=True)


if __name__ == "__main__":
    main()
