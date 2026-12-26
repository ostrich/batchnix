"""Seeded Unix filesystem interactions and interrupt recovery for Batchnix."""

import argparse
import os
from pathlib import Path
import random
import subprocess
import tempfile
import time

from conformance.console import Console, Transcript


def snapshot(root):
    """Include link text and modes without following a link to its target."""
    result = {}
    for path in root.rglob("*"):
        value = (os.readlink(path) if path.is_symlink() else
                 None if path.is_dir() else path.read_bytes())
        result[path.relative_to(root)] = (path.lstat().st_mode, value)
    return result


def exercise(binary, root, seed, count):
    rng = random.Random(seed)
    env = dict(os.environ, COPYCMD="", DIRCMD="")

    def run(command, codes=(0,), answer=b""):
        result = subprocess.run([binary, "--drive", f"C={root}", "/c", command], cwd=root,
                                env=env, input=answer, capture_output=True, timeout=15)
        assert result.returncode in codes, (seed, command, result)

    for directory in ("src", "dst", "work", "links"):
        (root / directory).mkdir()
    for i in range(count):
        stem = f'{i:04d}' + rng.choice([" With Space", " & amp", "(group)", "MiXeD", "!", "^"])
        name = stem + rng.choice([".Txt", ".dat", ".bin"])
        path = root / "src" / name
        content = rng.randbytes(rng.choice([1, 64, 4096, 65537]))
        path.write_bytes(content)
        path.chmod(rng.choice([0o600, 0o640, 0o664]))
        if rng.randrange(3) == 0:
            (root / "dst" / name).write_bytes(b"previous")
        run(f'copy /y /b "C:\\SRC\\{name.swapcase()}" work\\a')
        assert (root / "work/a").read_bytes() == content
        run(r'mklink /h links\hard work\a')
        run(r'mklink links\soft ..\work\a')
        run(r'copy /y work\a links\hard', (1,))
        run(r'ren work\a b')
        assert (root / "links/hard").read_bytes() == content
        assert (root / "links/soft").is_symlink() and not (root / "links/soft").exists()
        run(r'move /y work\b work\a')
        run(r'attrib +r work\a')
        run(r'del work\a')
        assert (root / "links/soft").read_bytes() == content
        run(r'xcopy work\a work\b* /y')
        assert (root / "work/b").read_bytes() == content
        run(r'attrib -r work\a')
        before = snapshot(root / "work")
        run(r'move /-y work\a work\b', answer=b"N\r\n")
        assert snapshot(root / "work") == before
        run(r'del /q work\* & del /q links\*')
        assert not snapshot(root / "links") and not snapshot(root / "work")
    (root / "dst/local").write_bytes(b"preserve")
    run(r'mklink /d dst\obsolete ..\src')
    before = snapshot(root)
    mirror = r'robocopy C:\src C:\dst /mir /xf C:\dst\local /is /mt:4 /r:0 /w:0'
    run(mirror + " /l", range(8))
    assert snapshot(root) == before
    run(mirror, range(8))
    assert (root / "dst/local").read_bytes() == b"preserve"
    assert not (root / "dst/obsolete").is_symlink()
    expected = {name.name: contents for name, (_, contents) in before.items()
                if name.parent == Path("src")}
    assert len(expected) == count
    for name, contents in expected.items():
        assert (root / "src" / name).read_bytes() == contents
        assert (root / "dst" / name).read_bytes() == contents
    run(r'robocopy src src\nested /mir /r:0', (16,))
    assert not (root / "src/nested").exists()
    run(r'rd /s /q dst')
    assert not (root / "dst").exists()


def cancel(binary, root, mode):
    # Wait for an actual transfer or retry instead of racing shell startup.
    src, dst = root / "src", root / "dst"
    src.mkdir()
    dst.mkdir()
    retry = mode == "retry"
    purge = mode == "purge"
    restart = mode == "restart"
    low_space = mode == "low-space"
    paced = mode == "paced" or restart
    initial = dst if purge else src
    count = 2 if retry or paced or low_space else 1500
    data = b"original" * (16384 if paced else 1)
    for i in range(count):
        (initial / f"item{i:04}").write_bytes(data)
    if retry:
        (src / "item0000").chmod(0)
    flags = {"parallel": "/mov /mt:4", "purge": "/mir", "paced": "/mov /ipg:30000",
             "low-space": "/mov /lfsm:100%%", "restart": "/mov /z /ipg:30000"}.get(mode, "/mov")
    (root / "move.cmd").write_text(
        f"@echo off\nrobocopy src dst /r:3 /w:30 /np /njh {flags}\necho resumed>resumed\n")
    transcript = Transcript()
    console = Console([str(binary), "-n"], root, dict(os.environ, TERM="xterm", PROMPT="ready$G"),
                      transcript.append, interactive=True)
    try:
        transcript.expect(b"ready>")
        console.type(b"move.cmd\r")
        if retry:
            transcript.expect(b"Retrying...")
        elif low_space:
            transcript.expect(b"Waiting for space")
        elif paced:
            # Interrupt during the inter-packet delay, before publication.
            deadline = time.monotonic() + 8
            pattern = ".batchnix-z-*/partial-*" if restart else "*"
            while not any(p.stat().st_size for p in dst.glob(pattern)):
                if time.monotonic() >= deadline:
                    raise TimeoutError("paced transfer never wrote its first packet")
                time.sleep(0.01)
        else:
            # /MT buffers file rows until all workers have finished.
            deadline = time.monotonic() + 8
            while (initial / "item0000").exists():
                if time.monotonic() >= deadline:
                    raise TimeoutError(f"{mode} never started")
                time.sleep(0.001)
        console.interrupt()
        transcript.expect(b"ready>")
        console.type(b"echo status=[%ERRORLEVEL%]\r")
        transcript.expect(b"status=[130]")
        console.type(b"exit 0\r")
        assert console.wait(5) == 0
        assert not (root / "resumed").exists()
        if purge:
            assert any(dst.iterdir())
            return
        if retry:
            assert (src / "item0001").exists()
            (src / "item0000").chmod(0o600)
        else:
            assert len(list(src.iterdir())) > 1
        for i in range(count):
            name = f"item{i:04}"
            retained = src / name if (src / name).exists() else dst / name
            assert retained.read_bytes() == data, (mode, name)
        if low_space:
            assert not any(dst.iterdir())
        if restart:
            assert len(list(dst.glob(".batchnix-z-*/partial-*"))) == 1
            completed = subprocess.run([binary, "-n", "/c", "robocopy src dst /z /mov /r:0"],
                                       cwd=root, capture_output=True, timeout=10)
            assert completed.returncode == 1, completed
            assert not any(src.iterdir())
            assert {p.name: p.read_bytes() for p in dst.iterdir()} == {f"item{i:04}": data for i in range(count)}
        assert all(path.name.startswith("item") for path in dst.iterdir())
    finally:
        console.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/batchnix"))
    parser.add_argument("--seed", type=int, action="append")
    parser.add_argument("--count", type=int, default=16)
    args = parser.parse_args()
    if args.count < 1:
        parser.error("--count must be positive")
    binary = args.binary.resolve(strict=True)
    for seed in args.seed or [1729, 31415, 65537]:
        with tempfile.TemporaryDirectory() as directory:
            exercise(binary, Path(directory), seed, args.count)
            print(f"PASS filesystem seed={seed} count={args.count}", flush=True)
    for mode in ("serial", "parallel", "purge", "retry", "paced", "low-space", "restart"):
        if mode == "retry" and os.geteuid() == 0:
            print("SKIP retry (root can read a mode-000 file)")
            continue
        with tempfile.TemporaryDirectory() as directory:
            cancel(binary, Path(directory), mode)
            print(f"PASS cancellation {mode}", flush=True)


if __name__ == "__main__":
    main()
