"""Time the same batch workloads on Batchnix and optional reference shells."""

import argparse
import os
import pathlib
import shutil
import statistics
import subprocess
import tempfile
import time


def measure(shells, cwd, script, expected, samples_count, env):
    samples = {name: [] for name, _ in shells}
    for trial in range(samples_count + 1):
        for name, command in (shells if trial % 2 else reversed(shells)):
            started = time.perf_counter()
            result = subprocess.run(
                [*command, script], cwd=cwd, stdout=subprocess.PIPE,
                stderr=subprocess.PIPE, timeout=20, env=env,
            )
            elapsed = time.perf_counter() - started
            actual = result.stdout.replace(b"\r\n", b"\n")
            if result.returncode or actual != expected + b"\n" or result.stderr:
                raise RuntimeError(
                    f"{name} produced incompatible output/status (code={result.returncode}, "
                    f"stdout={result.stdout[:110]!r}, stderr={result.stderr[:110]!r})"
                )
            if trial:
                samples[name].append(elapsed * 1000)
    return samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=pathlib.Path)
    parser.add_argument("--baseline", type=pathlib.Path, help="alternate with a baseline Batchnix executable")
    parser.add_argument("--picobat", action="store_true")
    parser.add_argument("--cmd", action="store_true")
    parser.add_argument("--samples", type=int, default=10)
    parser.add_argument("--only", action="append", default=[], metavar="PREFIX",
                        help="measure only workloads whose names start with a supplied prefix")
    options = parser.parse_args()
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
        "startup": ("echo ready", b"ready"),
        "FOR /L and SET /A (20,000 iterations)": (
            "set n=0\nfor /l %%i in (1,1,20000) do set /a n+=1\necho %n%",
            b"20000",
        ),
        "FOR /F (20,000 lines)": (
            "set n=0\nfor /f %%i in (input.txt) do set /a n+=1\necho %n%",
            b"20000",
        ),
        "Long block (4,000 commands)": (
            "set n=0\nif 1==1 (\n" + "set /a n+=1\n" * 4_000 + ")\necho %n%",
            b"4000",
        ),
        "PATH lookup (1,000 calls, 16 directories)": (
            'set "PATH=' + ";".join(search_dirs) + '"\n'
            'set "PATHEXT=.COM;.EXE;.BAT;.CMD"\n'
            "for /l %%i in (1,1,1000) do call lookup-probe\necho found",
            b"found",
        ),
        "Pipeline (20,000 lines)": (
            'type pipe.txt|find /c "needle"',
            b"20000",
        ),
        "External process (25 launches)": (
            f"for /l %%i in (1,1,25) do {foreground}\necho done",
            b"done",
        ),
        "SETLOCAL and ENDLOCAL (10,000 pairs, 512 extra variables)": (
            "for /l %%i in (1,1,10000) do (\nsetlocal\nendlocal\n)\necho scoped",
            b"scoped",
        ),
        "FINDSTR literal (1.64 MB)": ("findstr /l sentinel search.txt", b"sentinel"),
    }
    if options.only:
        for prefix in options.only:
            if not any(name.startswith(prefix) for name in workloads):
                parser.error(f"No workload starts with {prefix!r}")
        workloads = {name: workload for name, workload in workloads.items()
                     if any(name.startswith(prefix) for prefix in options.only)}
    with tempfile.TemporaryDirectory(prefix="batchnix-bench-") as path:
        cwd = pathlib.Path(path)
        (cwd / "input.txt").write_text("needle\n" * 20_000, encoding="ascii")
        (cwd / "pipe.txt").write_text(("needle " + "x" * 74 + "\n") * 20_000, encoding="ascii")
        (cwd / "search.txt").write_bytes(((b"neither " + b"x" * 72 + b"\r\n") * 20_000) + b"sentinel\r\n")
        for directory in search_dirs:
            (cwd / directory).mkdir()
        (cwd / search_dirs[-1] / "lookup-probe.cmd").write_bytes(b"@exit /b 0\r\n")
        for name, (body, expected) in workloads.items():
            probe = cwd / "probe.cmd"
            probe.write_text(f"@echo off\n{body}\nexit /b 0\n", encoding="ascii")
            env = None
            if name.startswith("SETLOCAL"):
                env = dict(os.environ, **{f"BATCHNIX_BENCH_{index}": "x" * 32 for index in range(512)})
            try:
                samples = measure(shells, cwd, probe.name, expected, options.samples, env)
            except RuntimeError as error:
                parser.exit(1, f"{name} | {error}\n")
            for shell, values in samples.items():
                p95 = sorted(values)[(95 * len(values) + 99) // 100 - 1]
                print(f"{name} | {shell} | {statistics.median(values):.2f} ms median, {p95:.2f} ms p95", flush=True)


if __name__ == "__main__":
    main()
