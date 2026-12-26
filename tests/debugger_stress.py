"""Compare ordinary, traced and stepped execution of deterministic batch programs."""
import argparse
import os
from pathlib import Path
import random
import subprocess
import tempfile

from conformance.console import Console, Transcript


def generate(rng):
    # Randomness chooses only literals and bounded counts. Every output
    # operand is a fixed relative filename in a fresh private directory.
    n = rng.randint(1, 8)
    before, after = rng.sample(range(100, 10000), 2)
    prefix = "  " * rng.randint(1, 4)
    lines = [
        "@echo off", "setlocal enabledelayedexpansion", f"set x={before}",
        "if defined x (", f"{prefix}set x={after}",
        f"{prefix}for /l %%i in (1,1,{n}) do (",
        f"{prefix}  echo %%i=%x%/!x!",
        f"{prefix}  call :record %%i",
        f"{prefix}  if %%i EQU {rng.randint(1,n)} echo selected",
        f"{prefix})", ") else (", "  echo skipped>unexpected", ")",
        "echo a ^", "continuation", "echo checked&&echo yes||echo no>unexpected",
        "for /f %%i in ('echo value') do echo %%i",
        "echo filtered|find \"filtered\"", f"exit /b {rng.randint(0, 9)}",
        ":record", ">>records echo %1", "exit /b 0",
    ]
    return ("\r\n".join(lines) + "\r\n").encode(), n


def execute(root, name, script, argv, commands=None):
    cwd = root / name
    cwd.mkdir()
    (cwd / "probe.cmd").write_bytes(script)
    if commands:
        (cwd / "commands").write_text(commands)
    result = subprocess.run([*argv, "probe.cmd"], cwd=cwd, capture_output=True,
                            stdin=subprocess.DEVNULL, timeout=20)
    files = {p.name: p.read_bytes() for p in cwd.iterdir() if p.name not in ("commands", "probe.cmd")}
    assert set(files) == {"records"}, (name, files.keys(), result.returncode)
    return (result.returncode, result.stdout, files), result.stderr


def compare(binary, script, count, reference):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        base = [binary, "--no-config"]
        plain, errors = execute(root, "plain", script, base)
        assert not errors and plain[2]["records"].splitlines() == [str(i).encode() for i in range(1, count + 1)]
        traced, events = execute(root, "trace", script, [*base, "--trace"])
        assert traced == plain and b"[trace]" in events
        stepped, stops = execute(root, "debug", script, [*base, "--debug-commands", "commands"],
                                 "break 7\ncontinue\n" + "locals\ncontinue\n" * count)
        assert stepped == plain and stops.count(b"Breakpoint 1 in ") == count, stops[-1200:]
        for i in range(1, count + 1):
            assert f"%%i={i}".encode() in stops
        if reference:
            windows, errors = execute(root, "reference", script, [reference, "/D", "/E:ON", "/V:OFF", "/C"])
            assert not errors and windows == plain, (windows, plain)


def workers(binary, root):
    payload = b"match\r\n" * 180000
    (root / "input").write_bytes(payload)
    (root / "workers.cmd").write_bytes(
        b'@echo off\r\ntype input|find "match">output\r\n'
        b"for /f %%i in ('type input') do goto done\r\n:done\r\necho drained\r\n")
    (root / "steps").write_text("b command find\nb command type\nc\n" + "threads\ncontinue thread\n" * 8)
    result = subprocess.run([binary, "-n", "--debug-commands", "steps", "workers.cmd"], cwd=root,
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
    assert result.returncode == 0 and result.stdout.strip() == b"drained", result.stderr[-1000:]
    assert b"FOR /F capture" in result.stderr and b"pipeline 2" in result.stderr
    assert (root / "output").read_bytes() == payload


def terminal(binary, root):
    (root / "tty.cmd").write_bytes(b"@echo off\r\nset /p answer=Input?\r\necho Answer=%answer%\r\n")
    transcript = Transcript()
    session = Console([str(binary), "-n", "--debug", "tty.cmd"], root,
                      dict(os.environ, TERM="xterm", NO_COLOR="1"), transcript.append, interactive=True)
    try:
        transcript.expect(b"(bn)")
        session.type(b"next\r")
        transcript.expect(b"(bn)")
        session.type(b"continue\r")
        transcript.expect(b"Input?")
        session.type(b"test-data\r")
        transcript.expect(b"Answer=test-data")
        assert session.wait(8) == 0
    finally:
        session.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--seed", type=int, default=1729)
    parser.add_argument("--count", type=int, default=12)
    parser.add_argument("--reference", action="store_true", help="Also compare with stock Windows CMD")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    rng = random.Random(args.seed)
    reference = Path(os.environ["SystemRoot"]) / "System32/cmd.exe" if args.reference else None
    for index in range(args.count):
        try:
            compare(binary, *generate(rng), reference)
        except Exception as e:
            raise AssertionError(f"debugger seed {args.seed}, case {index}") from e
    with tempfile.TemporaryDirectory() as directory:
        workers(binary, Path(directory))
        terminal(binary, Path(directory))
    print(f"PASS debugger seed {args.seed}, {args.count} programs, concurrent workers and console")


if __name__ == "__main__":
    main()
