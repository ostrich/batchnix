"""Input tree and invariants for the release torture workload."""

import os
from datetime import datetime

from observations import encoded

OLD_RELEASE = b"previous release\r\n"
USER_DATA = b"keep this setting=1\r\n"
MERGED = b"head\r\n" + b"tail\x1aEND" + b"\x1a"

SUPPLIED_REPORT = (
    b"A1:release-alpha\r\n"
    b"B2:release-beta\r\n"
    b"C3:release-gamma\r\n"
)
MANIFEST_ROWS = (
    b"C3:release-gamma\r\n"
    b"B2:release-beta\r\n"
    b"A1:release-alpha\r\n"
    b"B2:release-beta\r\n"
)
META_ROWS = (
    b"X9:words !literal! ^ 100% & | <in> (group)\r\n"
    b"Y8:double^^ paired!!\r\n"
)
STREAM_INPUT = b"0123456789ABCDEF\r\n" * 65536


def prepare(root, case, _program):
    mode = case.get("env", {}).get("TORTURE_MODE", "clean")
    for path in ("input data", "tool area!", "audit work", "published",
                 "payload/@file docs", "payload/nested", "published/nested"):
        (root / path).mkdir(parents=True, exist_ok=True)

    rows = [b"# suppressed", b"", *MANIFEST_ROWS.rstrip(b"\r\n").split(b"\r\n")]
    if mode == "metacharacters":
        rows.extend(META_ROWS.rstrip(b"\r\n").split(b"\r\n"))
    if mode == "no-match":
        rows = [b"# suppressed", b"", b"X9:no release on this line"]
    inputs = {
        "input data/manifest.txt": b"header\r\n" + b"\r\n".join(rows) + b"\r\n",
        "input data/head.dat": b"head\r\n\x1aDISCARD",
        "input data/tail.bin": b"tail\x1aEND",
        "input data/expected.bin": MERGED,
        "input data/expected.txt": SUPPLIED_REPORT,
        "input data/stream.bin": STREAM_INPUT,
        "published/previous.txt": OLD_RELEASE,
        "published/user.ini": USER_DATA,
        "published/nested/newer.txt": b"old\r\n",
        "published/nested/older.txt": b"keep newer destination\r\n",
        "published/nested/same.txt": b"keep same-date destination\r\n",
        "published/nested/excluded.obj": b"keep excluded destination\r\n",
        "payload/nested/newer.txt": b"update this\r\n",
        "payload/nested/older.txt": b"older source\r\n",
        "payload/nested/same.txt": b"same-date source\r\n",
        "payload/nested/excluded.obj": b"exclude this\r\n",
        "payload/nested/missing-in-destination.txt": b"do not create this\r\n",
        "payload/@file docs/@file notes.txt": b"discover this\r\n",
        "exclude.txt": b".obj\r\n",
        "input data/exclude.txt": b".obj\r\n",
    }
    for name, data in inputs.items():
        (root / name).write_bytes(data)
    phase = case.get("env", {}).get("TORTURE_PHASE")
    if phase == "transform":
        (root / "audit work/selected.txt").write_bytes(MANIFEST_ROWS)
    if phase == "stage":
        (root / "audit work/merged.bin").write_bytes(MERGED)
        (root / "audit work/sorted.txt").write_bytes(SUPPLIED_REPORT)
    for name in ("newer.txt", "older.txt", "same.txt", "excluded.obj", "missing-in-destination.txt"):
        for directory, day in (("payload", {"newer.txt": 4, "older.txt": 1}.get(name, 2)), ("published", 2)):
            path = root / directory / "nested" / name
            if path.exists():
                timestamp = datetime(2024, 1, day, 12).timestamp()
                os.utime(path, (timestamp, timestamp))
    stamp = datetime(2024, 1, 3, 12).timestamp()
    os.utime(root / "payload/@file docs/@file notes.txt", (stamp, stamp))


def configure(root, env, _case):
    env["TORTURE_ROOT"] = str(root)
    env["TORTURE_SCOPE"] = "startup"


def reference_satisfies_contract(case, result):
    """Check the workflow's intent independently of the captured transcript."""
    mode = case.get("env", {}).get("TORTURE_MODE", "clean")
    status, steps = {
        "clean": (0, (10, 20, 30, 40, 90)),
        "metacharacters": (0, (10, 20, 30, 40, 90)),
        "early-consumer": (0, (10, 20, 30, 40, 90)),
        "no-match": (6, (10, 20, 92)),
        "helper-failure": (23, (10, 20, 30, 40, 93)),
    }[mode]
    artifacts = result.get("artifacts", {})
    work = (artifacts.get("audit work") or {}).get("tree", {})
    release = (artifacts.get("published") or {}).get("tree", {})
    checkpoints = [line.split()[1] for line in result.get("stdout", "").splitlines()
                   if line.startswith("CHECKPOINT ")]
    if result.get("exit") != status or checkpoints != list(map(str, steps)):
        return False
    def content(data):
        return {"bytes": encoded(data)}
    if release.get("user.ini") != content(USER_DATA) or artifacts.get("staged") is not None:
        return False
    witnesses = {
        "live.txt": b'cwd=[tool area!]\r\nscope=[live]\r\nargv=["two words", "", "100%"]\r\n',
        "initial.txt": b'cwd=[tool area!]\r\nscope=[startup]\r\nargv=["same argument"]\r\n',
        "via-cmd.txt": b'cwd=[tool area!]\r\nscope=[live]\r\nargv=["preferred", "one two"]\r\n',
        "combined.txt": b"native stdout\r\nnative stderr\r\n",
        "stdout.txt": b"native stdout\r\n",
    }
    if mode == "metacharacters":
        witnesses["rows.txt"] = MANIFEST_ROWS + META_ROWS
    if mode != "no-match":
        consumed = 128 if mode == "early-consumer" else len(STREAM_INPUT)
        witnesses["stream.txt"] = f"bytes={consumed}\r\n".encode()
    if any(work.get(name) != content(value) for name, value in witnesses.items()):
        return False
    if mode in {"helper-failure", "no-match"}:
        return (release.get("previous.txt") == content(OLD_RELEASE)
                and release.get("nested/newer.txt") == content(b"old\r\n")
                and "release.bin" not in release)
    return (release.get("release.bin") == content(MERGED)
            and release.get("release.txt") == content(SUPPLIED_REPORT)
            and release.get("nested/newer.txt") == content(b"update this\r\n")
            and release.get("nested/older.txt") == content(b"keep newer destination\r\n")
            and release.get("nested/same.txt") == content(b"keep same-date destination\r\n")
            and release.get("nested/excluded.obj") == content(b"keep excluded destination\r\n")
            and "nested/missing-in-destination.txt" not in release)
