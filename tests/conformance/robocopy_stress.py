#!/usr/bin/env python3
"""Exercise ROBOCOPY against a stock NTFS reference in disposable workspaces."""

import argparse
from contextlib import ExitStack, contextmanager
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time

from workspace import workspace


QUIET = ("/NJH", "/NJS", "/NDL", "/NFL", "/NP")
OLD = 1704067200
NEW = 1704153600
MIB = 1024 * 1024


def digest(path):
    if not path.is_file():
        return None
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def put(path, data, timestamp):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    os.utime(path, (timestamp, timestamp))


def invocation(binary, *options, retries=0, wait_seconds=0):
    args = ("src", "dst", *options, *QUIET, f"/R:{retries}", f"/W:{wait_seconds}")
    if binary is None:
        return [str(Path(os.environ["SystemRoot"]) / "System32" / "robocopy.exe"), *args]
    return [str(binary), "/C", " ".join(("robocopy", *args))]


def execute(binary, root, *options):
    started = time.monotonic()
    result = subprocess.run(invocation(binary, *options), cwd=root, capture_output=True, timeout=300)
    return {
        "exit": result.returncode,
        "seconds": round(time.monotonic() - started, 3),
        "stdout": result.stdout.decode("cp437", errors="replace")[-2000:],
        "stderr": result.stderr.decode("cp437", errors="replace")[-2000:],
    }


@contextmanager
def open_handle(path, access, sharing=7, flags=0):
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    create = kernel.CreateFileW
    create.argtypes = (wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
                       wintypes.LPVOID, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE)
    create.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = (wintypes.HANDLE,)
    handle = create(str(path), access, sharing, None, 3, flags, None)
    if handle == ctypes.c_void_p(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        yield handle
    finally:
        kernel.CloseHandle(handle)


def locked_move(binary, root):
    src, dst = root / "src/file.bin", root / "dst/file.bin"
    put(src, b"new source content", NEW)
    put(dst, b"old destination", OLD)
    before = (digest(src), digest(dst))
    with open_handle(dst, access=0x80000000, sharing=1):
        result = execute(binary, root, "/MOVE", "/E")
    result["source_preserved"] = digest(src) == before[0]
    result["destination_preserved"] = digest(dst) == before[1]
    result["passed"] = result["exit"] >= 8 and result["source_preserved"] and result["destination_preserved"]
    return result


def locked_source_retry(binary, root, recover):
    src, dst = root / "src/file.bin", root / "dst/file.bin"
    put(src, b"source held open without read sharing", NEW)
    expected = digest(src)
    log = root / "retry.log"
    retries, wait_seconds = (3, 2) if recover else (2, 1)
    waiting_while_locked = False
    started = time.monotonic()
    with ExitStack() as lock, log.open("wb") as output:
        lock.enter_context(open_handle(src, access=0x80000000, sharing=0))
        with subprocess.Popen(invocation(binary, retries=retries, wait_seconds=wait_seconds),
                              cwd=root, stdout=output, stderr=subprocess.STDOUT) as child:
            try:
                if recover:
                    deadline = time.monotonic() + 12
                    marker = f"Waiting {wait_seconds} seconds".encode("ascii")
                    while child.poll() is None and time.monotonic() < deadline:
                        if marker in log.read_bytes():
                            waiting_while_locked = child.poll() is None
                            break
                        time.sleep(0.02)
                    lock.close()
                child.wait(timeout=15)
            finally:
                if child.poll() is None:
                    child.kill()
    output = log.read_bytes()
    retry_count = output.count(b"Retrying...")
    seconds = time.monotonic() - started
    source_preserved = digest(src) == expected
    destination_matches = digest(dst) == expected
    destination_absent = not dst.exists()
    if recover:
        passed = (waiting_while_locked and 1 <= retry_count <= retries
                  and child.returncode == 1 and destination_matches)
    else:
        passed = (retry_count == retries and seconds >= retries * wait_seconds
                  and child.returncode == 8 and destination_absent)
    return {
        "exit": child.returncode,
        "seconds": round(seconds, 3),
        "retry_count": retry_count,
        "waiting_while_locked": waiting_while_locked,
        "source_preserved": source_preserved,
        "destination_matches": destination_matches,
        "destination_absent": destination_absent,
        "output": output.decode("cp437", errors="replace"),
        "passed": source_preserved and passed,
    }


def unreadable_mirror(binary, root):
    src, dst = root / "src/denied", root / "dst/denied"
    put(src / "source.bin", b"new source", NEW)
    put(dst / "keep.bin", b"existing destination", OLD)
    put(root / "src/accessible/copy.bin", b"copy from readable sibling", NEW)
    before = digest(dst / "keep.bin")

    # FILE_LIST_DIRECTORY with no sharing makes FindFirstFile fail while the
    # directory and its children still exist. Closing the handle undoes it.
    with open_handle(src, access=1, sharing=0, flags=0x02000000):
        try:
            list(src.iterdir())
        except PermissionError as error:
            if error.winerror != 32:
                raise
            result = execute(binary, root, "/MIR")
        else:
            raise RuntimeError("The directory handle did not block enumeration")
    result["destination_preserved"] = digest(dst / "keep.bin") == before
    result["sibling_copied"] = digest(root / "dst/accessible/copy.bin") == digest(root / "src/accessible/copy.bin")
    result["passed"] = result["exit"] == 9 and result["destination_preserved"] and result["sibling_copied"]
    return result


def parallel_retry_progress(binary, root):
    src, dst = root / "src", root / "dst"
    locked = "a-locked"
    independent = ("b", "c", "d")
    for name in (locked, *independent):
        put(src / name, name.encode("ascii"), NEW)
    log = root / "parallel-retry.log"
    copied_during_retry = False
    with open_handle(src / locked, access=0x80000000, sharing=0), log.open("wb") as output:
        with subprocess.Popen(invocation(binary, "/MT:2", retries=2, wait_seconds=2),
                              cwd=root, stdout=output, stderr=subprocess.STDOUT) as child:
            try:
                deadline = time.monotonic() + 10
                while child.poll() is None and time.monotonic() < deadline:
                    trace = log.read_bytes()
                    if trace.count(b"Retrying...") >= 2:
                        break
                    if b"Waiting 2 seconds" in trace and all((dst / name).is_file() for name in independent):
                        copied_during_retry = True
                        break
                    time.sleep(0.02)
                child.wait(timeout=12)
            finally:
                if child.poll() is None:
                    child.kill()
    files_match = all(digest(dst / name) == digest(src / name) for name in independent)
    return {
        "exit": child.returncode,
        "copied_during_retry": copied_during_retry,
        "output": log.read_bytes().decode("cp437", errors="replace"),
        "passed": child.returncode == 9 and copied_during_retry and files_match and not (dst / locked).exists(),
    }


def interrupted_overwrite(binary, root, size_mib):
    src, dst = root / "src/file.bin", root / "dst/file.bin"
    src.parent.mkdir()
    block = hashlib.shake_256(b"interrupted robocopy source").digest(MIB)
    with src.open("wb") as output:
        for _ in range(size_mib):
            output.write(block)
    os.utime(src, (NEW, NEW))
    put(dst, b"old destination content", OLD)
    expected_source, expected_destination = digest(src), digest(dst)

    def in_flight():
        if binary is None:
            return dst.exists() and dst.stat().st_size != len(b"old destination content")
        return any(0 < path.stat().st_size < size_mib * MIB
                   for path in dst.parent.iterdir() if path != dst)

    with subprocess.Popen(invocation(binary, "/MOV"), cwd=root,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        deadline = time.monotonic() + 20
        interrupted = False
        try:
            while child.poll() is None and time.monotonic() < deadline:
                try:
                    interrupted = in_flight() and child.poll() is None
                except FileNotFoundError:
                    interrupted = False
                if interrupted:
                    break
                time.sleep(0.002)
        finally:
            if child.poll() is None:
                child.kill()
            child.communicate(timeout=15)
    source_preserved = digest(src) == expected_source
    destination_preserved = digest(dst) == expected_destination
    return {
        "exit": child.returncode,
        "interrupted_in_flight": interrupted,
        "source_preserved": source_preserved,
        "destination_preserved": destination_preserved,
        "partial_outputs": sorted((path.name, path.stat().st_size)
                                  for path in dst.parent.iterdir() if path != dst),
        "passed": interrupted and source_preserved and destination_preserved,
    }


def manifest(root):
    records = {}
    for path in root.rglob("*"):
        info = path.stat()
        if path.is_file():
            records[path.relative_to(root).as_posix()] = (info.st_size, info.st_mtime_ns, digest(path))
    return records


def scale(name, binary, root, files):
    src = root / "src"
    for index in range(files):
        put(src / f"group-{index // 100:03}/nested/file-{index:05}.txt",
            f"record {index:05}\r\n".encode("ascii"), NEW)
    for index in range(3):
        put(src / f"large/{index}.bin", hashlib.shake_256(str(index).encode()).digest(8 * MIB), NEW)
    expected = manifest(src)
    scenarios = {}
    for workers in (1, 8, 32):
        with workspace("batchnix-robocopy-scale-run-") as run:
            # A Windows junction would change the subject of the copy. Use a
            # separate tree inside each run for both implementations.
            for relative in expected:
                source = src / relative
                target = run / "src" / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                os.link(source, target)
            first = execute(binary, run, "/E", f"/MT:{workers}")
            actual = manifest(run / "dst")
            second = execute(binary, run, "/E", f"/MT:{workers}")
            after = manifest(run / "dst")
            mismatch = sorted(key for key in expected.keys() | actual.keys()
                              if expected.get(key) != actual.get(key))
            print(f"{name} /MT:{workers}: {first['seconds']} s copy, {second['seconds']} s rerun",
                  flush=True)
            scenarios[str(workers)] = {
                "files": len(expected),
                "first": first,
                "second": second,
                "mismatch_count": len(mismatch),
                "examples": mismatch[:10],
                "unchanged": actual == after,
                "passed": not mismatch and actual == after and first["exit"] == 1 and second["exit"] == 0,
            }
    return scenarios


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--files", type=int, default=10_000)
    parser.add_argument("--interrupt-mib", type=int, default=512)
    parser.add_argument("--only", choices=("failures", "retry", "scale"))
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("Windows with a disposable NTFS temporary directory is required")
    if not 1 <= args.files <= 100_000 or not 32 <= args.interrupt_mib <= 2048:
        parser.error("Use 1–100,000 files and 32–2,048 MiB")
    binary = args.binary.resolve(strict=True)
    result = {}
    success = True
    for name, candidate in (("batchnix", binary), ("stock", None)):
        checks = result[name] = {}
        if args.only in (None, "failures"):
            for test in (locked_move, unreadable_mirror):
                with workspace("batchnix-robocopy-failure-") as root:
                    checks[test.__name__] = test(candidate, root)
                if candidate is not None:
                    success &= checks[test.__name__]["passed"]
            with workspace("batchnix-robocopy-interrupt-") as root:
                checks["interrupted_overwrite"] = interrupted_overwrite(candidate, root, args.interrupt_mib)
            if candidate is not None:
                success &= checks["interrupted_overwrite"]["passed"]
        if args.only in (None, "failures", "retry"):
            for recover in (False, True):
                scenario = "retry_recovers" if recover else "retry_exhausts"
                with workspace("batchnix-robocopy-retry-") as root:
                    checks[scenario] = locked_source_retry(candidate, root, recover)
                success &= checks[scenario]["passed"]
            with workspace("batchnix-robocopy-parallel-retry-") as root:
                checks["parallel_retry_progress"] = parallel_retry_progress(candidate, root)
            success &= checks["parallel_retry_progress"]["passed"]
        if args.only in (None, "scale"):
            with workspace("batchnix-robocopy-scale-") as root:
                checks["scale"] = scale(name, candidate, root, args.files)
            success &= all(run["passed"] for run in checks["scale"].values())
        print(f"Finished {name}", flush=True)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("x", encoding="utf-8") as output:
        json.dump(result, output, indent=2)
        output.write("\n")
    return int(not success)


if __name__ == "__main__":
    raise SystemExit(main())
