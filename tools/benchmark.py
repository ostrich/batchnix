"""Time the same batch workloads on Batchnix and optional reference shells."""

import argparse
import json
import os
import pathlib
import shutil
import statistics
import subprocess
import tempfile
import time
from typing import NamedTuple


class Workload(NamedTuple):
    body: str
    expected: bytes
    copy_mode: str | None = None


def measure(shells, cwd, script, workload, samples_count, env):
    samples = {name: [] for name, _ in shells}
    copy_mode = workload.copy_mode
    source, destination = cwd / "source", cwd / "destination"
    if copy_mode:
        expected_files = snapshot(source)
    for trial in range(samples_count + 1):
        for name, command in (shells if trial % 2 else reversed(shells)):
            # Give each shell the same initial tree, outside the timed interval.
            if copy_mode:
                if destination.exists():
                    shutil.rmtree(destination)
                if copy_mode == "unchanged":
                    shutil.copytree(source, destination)
            started = time.perf_counter()
            result = subprocess.run(
                [*command, script], cwd=cwd, stdout=subprocess.PIPE,
                stderr=subprocess.PIPE, timeout=20, env=env,
            )
            elapsed = time.perf_counter() - started
            actual = result.stdout.replace(b"\r\n", b"\n")
            if result.returncode or actual != workload.expected + b"\n" or result.stderr:
                raise RuntimeError(
                    f"{name} produced incompatible output/status (code={result.returncode}, "
                    f"stdout={result.stdout[:110]!r}, stderr={result.stderr[:110]!r})"
                )
            if copy_mode and snapshot(destination) != expected_files:
                raise RuntimeError(f"{name} produced a different destination tree")
            if trial:
                samples[name].append(elapsed * 1000)
    return samples


def snapshot(root):
    return {path.relative_to(root): path.read_bytes() if path.is_file() else None
            for path in root.rglob("*")}


def file_workloads(cwd):
    # Fixed-width keys sort identically in both shells. Verify the full output.
    records = [f"{i:06} record".encode("ascii") for i in range(50_000)]
    (cwd / "records.txt").write_bytes(b"\r\n".join(reversed(records)) + b"\r\n")
    data = bytes(range(256)) * 65_536
    for filename in ("left.bin", "right.bin"):
        (cwd / filename).write_bytes(data)
    for index in range(64):
        path = cwd / "source" / f"group{index // 8}" / f"item{index:02}.bin"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(bytes([index]) * 65_536)
    workloads = {
        "SORT /L C (50,000 lines)": Workload("sort /l C records.txt", b"\n".join(records)),
        "FC /B (equal 16 MiB files)": Workload("fc /b left.bin right.bin >nul && echo equal", b"equal"),
    }
    for mode, status in (("fresh", 1), ("unchanged", 0)):
        for workers in ("", " /mt:4"):
            name = f"ROBOCOPY{workers.upper()} {mode} (64 files, 4 MiB)"
            body = f"robocopy source destination /e /r:0 /w:0{workers} >nul\necho %errorlevel%"
            workloads[name] = Workload(body, str(status).encode("ascii"), mode)
    return workloads


def summarize(samples):
    # Nearest-rank p95 includes the slowest trial for fewer than 20 runs.
    return {shell: {"median_ms": statistics.median(values),
                    "p95_ms": sorted(values)[(95 * len(values) + 99) // 100 - 1],
                    "samples_ms": values}
            for shell, values in samples.items()}


def write_report(path, shells, measurements):
    # Keep machine-specific paths, command lines and environment values out
    # of reports. File sizes are for the shell executables themselves.
    sizes = {name: pathlib.Path(command[0]).stat().st_size for name, command in shells}
    with path.open("x", encoding="utf-8") as output:
        json.dump({"format": "batchnix-benchmark-v1", "executable_bytes": sizes,
                   "workloads": measurements}, output, indent=2, allow_nan=False)
        output.write("\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=pathlib.Path)
    parser.add_argument("--baseline", type=pathlib.Path, help="alternate with a baseline Batchnix executable")
    parser.add_argument("--picobat", action="store_true")
    parser.add_argument("--cmd", action="store_true")
    parser.add_argument("--files", action="store_true", help="include SORT, FC and ROBOCOPY workloads")
    parser.add_argument("--json", type=pathlib.Path, metavar="FILE",
                        help="save samples, medians, p95 and executable sizes to a new file")
    parser.add_argument("--samples", type=int, default=10)
    parser.add_argument("--only", action="append", default=[], metavar="PREFIX",
                        help="measure only workloads whose names start with a supplied prefix")
    options = parser.parse_args()
    if options.json and options.json.exists():
        parser.error("Choose a new JSON output file")
    measurements = {}
    if options.samples < 1:
        parser.error("--samples must be positive")
    shells = [("Batchnix", [str(options.binary.resolve(strict=True))])]
    if options.baseline:
        shells.append(("Baseline", [str(options.baseline.resolve(strict=True))]))
    if options.picobat:
        shells.append(("PicoBat", [shutil.which("pbat") or parser.error("pbat not found")]))
    if options.cmd:
        root = os.environ.get("SystemRoot")
        if os.name != "nt" or not root:
            parser.error("--cmd requires stock Windows")
        cmd = pathlib.Path(root) / "System32/cmd.exe"
        if not cmd.is_file():
            parser.error("Stock cmd.exe not found")
        shells.append(("Windows cmd", [cmd, "/D", "/E:ON", "/V:OFF", "/C"]))
    foreground = (r'"%SystemRoot%\System32\cmd.exe" /D /C "exit /b 0"'
                  if os.name == "nt" else "/usr/bin/true")
    search_dirs = [f"lookup-{index:02}" for index in range(16)]
    workloads = {
        "startup": Workload("echo ready", b"ready"),
        "FOR /L and SET /A (20,000 iterations)": Workload(
            "set n=0\nfor /l %%i in (1,1,20000) do set /a n+=1\necho %n%",
            b"20000",
        ),
        "FOR /F (20,000 lines)": Workload(
            "set n=0\nfor /f %%i in (input.txt) do set /a n+=1\necho %n%",
            b"20000",
        ),
        "Long block (4,000 commands)": Workload(
            "set n=0\nif 1==1 (\n" + "set /a n+=1\n" * 4_000 + ")\necho %n%",
            b"4000",
        ),
        "PATH lookup (1,000 calls, 16 directories)": Workload(
            'set "PATH=' + ";".join(search_dirs) + '"\n'
            'set "PATHEXT=.COM;.EXE;.BAT;.CMD"\n'
            "for /l %%i in (1,1,1000) do call lookup-probe\necho found",
            b"found",
        ),
        "Pipeline (20,000 lines)": Workload(
            'type pipe.txt|find /c "needle"',
            b"20000",
        ),
        "External process (25 launches)": Workload(
            f"for /l %%i in (1,1,25) do {foreground}\necho done",
            b"done",
        ),
        "SETLOCAL and ENDLOCAL (10,000 pairs, 512 extra variables)": Workload(
            "for /l %%i in (1,1,10000) do (\nsetlocal\nendlocal\n)\necho scoped",
            b"scoped",
        ),
        "FINDSTR literal (1.64 MB)": Workload("findstr /l sentinel search.txt", b"sentinel"),
    }
    with tempfile.TemporaryDirectory(prefix="batchnix-bench-") as path:
        cwd = pathlib.Path(path)
        if options.files:
            workloads.update(file_workloads(cwd))
        if options.only:
            for prefix in options.only:
                if not any(name.startswith(prefix) for name in workloads):
                    parser.error(f"No workload starts with {prefix!r}")
            workloads = {name: workload for name, workload in workloads.items()
                         if any(name.startswith(prefix) for prefix in options.only)}
        (cwd / "input.txt").write_text("needle\n" * 20_000, encoding="ascii")
        (cwd / "pipe.txt").write_text(("needle " + "x" * 74 + "\n") * 20_000, encoding="ascii")
        (cwd / "search.txt").write_bytes(((b"neither " + b"x" * 72 + b"\r\n") * 20_000) + b"sentinel\r\n")
        for directory in search_dirs:
            (cwd / directory).mkdir()
        (cwd / search_dirs[-1] / "lookup-probe.cmd").write_bytes(b"@exit /b 0\r\n")
        for name, workload in workloads.items():
            probe = cwd / "probe.cmd"
            probe.write_text(f"@echo off\n{workload.body}\nexit /b 0\n", encoding="ascii")
            env = None
            if name.startswith("SETLOCAL"):
                env = dict(os.environ, **{f"BATCHNIX_BENCH_{index}": "x" * 32 for index in range(512)})
            try:
                samples = measure(shells, cwd, probe.name, workload, options.samples, env)
            except RuntimeError as error:
                parser.exit(1, f"{name} | {error}\n")
            measurements[name] = summarize(samples)
            for shell, stats in measurements[name].items():
                print(f"{name} | {shell} | {stats['median_ms']:.2f} ms median, "
                      f"{stats['p95_ms']:.2f} ms p95", flush=True)
    if options.json:
        write_report(options.json, shells, measurements)


if __name__ == "__main__":
    main()
