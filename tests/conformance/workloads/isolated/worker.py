"""Fixture setup and observation. On Linux this file runs inside Bubblewrap."""

import errno
import json
import os
from pathlib import Path
import stat
import subprocess
import sys


def preflight(sentinel):
    if Path.cwd() != Path("/work") or os.getuid() == 0:
        raise RuntimeError("Unexpected sandbox identity or directory")
    for name in [sentinel, "/home", "/root", "/run", "/proc", "/sys", "/etc", "/dev"]:
        if os.path.lexists(name):
            raise RuntimeError(f"Host path visible: {name}")
    for name in ["/", "/batchnix", "/worker.py", sys.executable, Path(os.__file__).parent]:
        if not os.statvfs(name).f_flag & os.ST_RDONLY:
            raise RuntimeError(f"Writable runtime: {name}")
    fs = os.statvfs(".")
    if fs.f_blocks * fs.f_frsize > 16 << 20:
        raise RuntimeError("Unbounded scratch filesystem")
    Path("escape").symlink_to(sentinel)
    if Path("escape").exists():
        raise RuntimeError("Link escaped the sandbox")
    Path("root").symlink_to("/")
    for name in ["../escape-test", "root/escape-test"]:
        try:
            Path(name).touch(exist_ok=False)
        except OSError as exc:
            if exc.errno != errno.EROFS:
                raise
        else:
            raise RuntimeError("Root was writable")
    Path("local").write_bytes(b"ok")
    os.setxattr("local", "user.test", b"ok")
    return {"isolated": True}


FILES = {"src/a.txt": b"data", "src/sub/b.txt": b"nested", "dst/keep.txt": b"keep"}
ARCHIVE = 32
# Samba v5 mask with VALID_ATTRIB set, as used by the Unix metadata backend.
HEADER = bytes.fromhex("000005000500000001000000")


def prepare(root):
    root.mkdir()
    for name, data in FILES.items():
        path = root / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(data)
        if os.name != "nt":
            os.setxattr(path, "user.DOSATTRIB", HEADER + ARCHIVE.to_bytes(12, "little"))
        os.utime(path, (1704153600, 1704153600))


def attributes(path, info):
    # Compare only flags the grammar can change: R, H, S and A.
    if os.name == "nt":
        return info.st_file_attributes & 39
    flags = 0
    if "user.DOSATTRIB" in os.listxattr(path):
        data = os.getxattr(path, "user.DOSATTRIB")
        if len(data) != 24 or data[:12] != HEADER:
            raise RuntimeError("Unexpected DOS metadata")
        flags = data[12] & 39
    if stat.S_ISREG(info.st_mode) and not info.st_mode & stat.S_IWUSR:
        flags |= 1
    return flags


def snapshot(root):
    tree = {}

    def visit(directory):
        for path in directory.iterdir():
            info = path.lstat()
            # Do not descend into junctions, symlinks or special files.
            if (getattr(info, "st_file_attributes", 0) & 1024
                    or not (stat.S_ISDIR(info.st_mode) or stat.S_ISREG(info.st_mode))):
                raise RuntimeError("Unexpected link or special file")
            if len(tree) >= 128 or info.st_size > 65536:
                raise RuntimeError("Fixture limit exceeded")
            entry = {"attributes": attributes(path, info)}
            tree[path.relative_to(root).as_posix()] = entry
            if stat.S_ISDIR(info.st_mode):
                entry["directory"] = True
                visit(path)
            else:
                entry["bytes"] = path.read_bytes().hex()

    info = root.lstat()
    if not stat.S_ISDIR(info.st_mode) or getattr(info, "st_file_attributes", 0) & 1024:
        raise RuntimeError("Fixture root replaced by a link or file")
    visit(root)
    return tree


def observe(work, line, program, env):
    if os.name != "nt" and (work != Path("/work") or Path.cwd() != work or Path("/proc").exists()
                            or not os.statvfs("/").f_flag & os.ST_RDONLY):
        raise RuntimeError("Missing sandbox")
    root = work / "tree"
    prepare(root)
    script = work / "case.cmd"
    script.write_bytes(("@echo off\r\n" + line + "\r\nexit /b %errorlevel%\r\n").encode("ascii"))
    # Keep the script, answers and capture files outside the watched tree.
    answers = work / "answers"
    answers.write_bytes(b"Y\r\n" * 8)
    with answers.open("rb") as stdin, (work / "out").open("xb+") as stdout, (work / "err").open("xb+") as stderr:
        # Keep guest account names and TEMP paths out of cmd /c syntax.
        argument = r"..\case.cmd" if os.name == "nt" else str(script)
        with subprocess.Popen([*program, argument], cwd=root, env=env, stdin=stdin,
                              stdout=stdout, stderr=stderr) as child:
            try:
                status = child.wait(timeout=5)
            except subprocess.TimeoutExpired:
                if os.name == "nt":
                    subprocess.run([str(Path(env["SystemRoot"]) / "System32/taskkill.exe"),
                                    "/T", "/F", "/PID", str(child.pid)], timeout=5)
                child.kill()
                raise

        if {item.name for item in work.iterdir()} != {"tree", "case.cmd", "answers", "out", "err"}:
            raise RuntimeError("Unexpected changes outside the fixture tree")

        def read(stream):
            stream.seek(0)
            data = stream.read(65536)
            if len(data) == 65536:
                raise RuntimeError("Output limit exceeded")
            return data.hex()

        return {"exit": status, "stdout": read(stdout), "stderr": read(stderr),
                "tree": snapshot(root), "root": str(root)}


if __name__ == "__main__":
    import resource

    resource.setrlimit(resource.RLIMIT_FSIZE, (65536, 65536))
    resource.setrlimit(resource.RLIMIT_CPU, (4, 4))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    request = json.load(sys.stdin)
    if "probe" in request:
        result = preflight(request["probe"])
    else:
        result = observe(Path("/work"), request["line"], ["/batchnix", "-n"], {})
    print(json.dumps(result))
