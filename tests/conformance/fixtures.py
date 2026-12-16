"""Build isolated fixture workspaces and declare the sources for each workload."""

import base64
import datetime
import hashlib
import inspect
import json
import os
import stat
import subprocess
import sys
import tempfile
from contextlib import contextmanager
from pathlib import Path

from workloads import WORKLOAD_ROOT, WORKLOADS, install
from workspace import NATIVE, fixture_path

HERE = Path(__file__).resolve().parent
# Bump when the launch protocol or generic fixture setup changes the recorded behavior.
CAPTURE_PROTOCOL = 1
FIXTURE_TIME = 1704110400  # 2024-01-01 noon UTC


def environment(root, case):
    env = dict(os.environ)
    for key in list(env):
        if key.upper() in {"BATCHNIX_ENCODING", "COPYCMD", "DIRCMD", "MORE", "ERRORLEVEL", "PROMPT",
                           "TIME", "RANDOM"}:
            env.pop(key)
    if NATIVE:
        env["PATH"] = str(Path(os.environ["SystemRoot"]) / "System32")
    else:
        env["PATH"] = os.defpath
    env.update(OS="Windows_NT", PATHEXT=".COM;.EXE;.BAT;.CMD")
    env.update(case.get("env", {}))
    if workload := WORKLOADS.get(case.get("workload")):
        if workload.configure:
            workload.configure(root, env, case)
    return env


def prepare(root, case, programs):
    for name in case.get("directories", []):
        fixture_path(root, name).mkdir(parents=True, exist_ok=True)
    for name, data in case.get("files_base64", {}).items():
        path = fixture_path(root, name)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(base64.b64decode(data, validate=True))
    for name, body in case.get("files", {}).items():
        path = fixture_path(root, name)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(body.encode("utf-8"))
        # Windows sets archive on creation. Seed only the files whose archive
        # state the case explicitly checks. Samba v5 with valid_flags=1, A=0x20.
        if not NATIVE and name in case.get("archive_flags", ()):
            record = bytes.fromhex("0000050005000000 01000000 20000000 0000000000000000")
            if hasattr(os, "setxattr"):
                os.setxattr(path, "user.DOSATTRIB", record)
            else:
                subprocess.run(["xattr", "-wx", "user.DOSATTRIB", record.hex(), path], check=True)
        calendar = datetime.datetime.fromtimestamp(FIXTURE_TIME, datetime.timezone.utc).replace(tzinfo=None)
        stamp = calendar.timestamp()
        os.utime(path, (stamp, stamp))
    for name, records in case.get("sort_records", {}).items():
        with fixture_path(root, name).open("wb") as output:
            if isinstance(records, int):
                for index in range(records, 0, -1):
                    output.write(f"{index:08} {'payload-' * 10}\r\n".encode("ascii"))
            else:
                count, widths = records["count"], records["widths"]
                for position in range(count):
                    payload = "x" * (widths[position % len(widths)] - 9)
                    output.write(f"{count - position:08} {payload}\r\n".encode("ascii"))
    for name, size in case.get("sparse_files", {}).items():
        path = fixture_path(root, name)
        path.touch()
        if NATIVE:
            subprocess.run([str(Path(os.environ["SystemRoot"]) / "System32/fsutil.exe"),
                            "sparse", "setflag", str(path)], check=True, capture_output=True, timeout=8)
        with path.open("r+b") as output:
            output.seek(size - 1)
            output.write(b"!")
            if sys.platform == "darwin":
                import fcntl
                import struct
                output.flush()
                block = os.fstat(output.fileno()).st_blksize
                # Darwin's fpunchhole_t clears allocated APFS blocks.
                length = (size - 1) // block * block
                fcntl.fcntl(output.fileno(), 99, struct.pack("=IIqq", 0, 0, 0, length))
    if workload := WORKLOADS.get(case.get("workload")):
        for source, destination in workload.scripts:
            install(root, WORKLOAD_ROOT / source, destination)
        if workload.program:
            program = programs.build(workload.program)
            for destination in workload.program.destinations:
                install(root, program, destination, executable=True)
        else:
            program = None
        if workload.prepare:
            workload.prepare(root, case, program)
    for name in case.get("grant_builtin_users_read", ()):
        system = Path(os.environ["SystemRoot"]) / "System32"
        subprocess.run([str(system / "icacls.exe"), str(fixture_path(root, name)),
                        "/grant", "*S-1-5-32-545:(R)"], check=True, capture_output=True, timeout=8)
    for name, content in case.get("streams", {}).items():
        base, stream = name.split(":")
        Path(f"{fixture_path(root, base)}:{stream}").write_bytes(content.encode("utf-8"))
    # Creating a child updates its parent mtime, so set fixture dates last.
    for name, timestamp in case.get("mtimes", {}).items():
        calendar = datetime.datetime.fromtimestamp(timestamp, datetime.timezone.utc).replace(tzinfo=None)
        stamp = calendar.timestamp()
        os.utime(fixture_path(root, name), (stamp, stamp))
    for name in case.get("readonly", []):
        fixture_path(root, name).chmod(stat.S_IREAD)
    if NATIVE and case.get("hidden"):
        import ctypes

        set_attributes = ctypes.WinDLL("kernel32", use_last_error=True).SetFileAttributesW
        set_attributes.argtypes = (ctypes.c_wchar_p, ctypes.c_uint32)
        for name in case["hidden"]:
            path = fixture_path(root, name)
            attributes = path.stat().st_file_attributes | stat.FILE_ATTRIBUTE_HIDDEN
            if not set_attributes(str(path), attributes):
                raise ctypes.WinError(ctypes.get_last_error())


class FixturePrograms:
    def __init__(self, directory):
        self.directory = directory
        self.executables = {}

    def build(self, program):
        override = os.environ.get(program.override)
        if override:
            return Path(override).resolve(strict=True)
        if program.source not in self.executables:
            output = self.directory / f"{len(self.executables)}.exe"
            subprocess.run(["rustc", "--edition", "2024", str(WORKLOAD_ROOT / program.source),
                            "-o", str(output)], check=True, timeout=60)
            self.executables[program.source] = output
        return self.executables[program.source]


@contextmanager
def executable_workspace():
    with tempfile.TemporaryDirectory(prefix="batchnix-fixture-exes-") as directory:
        yield FixturePrograms(Path(directory))


def fingerprint(case):
    comparison = {"covers", "switches", "help_command", "help_options", "host_expectations", "comparison"}
    inputs = {name: value for name, value in case.items() if name not in comparison}
    digest = hashlib.sha256(json.dumps([CAPTURE_PROTOCOL, inputs], sort_keys=True).encode())
    if "script_file" in case:
        script = fixture_path(HERE / "scripts", case["script_file"])
        digest.update(script.read_bytes().replace(b"\r\n", b"\n"))
    if workload := WORKLOADS.get(case.get("workload")):
        layout = [workload.scripts, workload.input_sources]
        if workload.program:
            layout.append([workload.program.source, workload.program.destinations])
        digest.update(json.dumps(layout).encode())
        # The hook bodies are part of the recorded input. Keep explanatory
        # notes outside these functions to preserve their fingerprints.
        for hook in (workload.prepare, workload.configure):
            if hook:
                digest.update(inspect.getsource(hook).encode())
        for source in workload.sources:
            contents = (WORKLOAD_ROOT / source).read_bytes()
            digest.update(hashlib.sha256(contents).digest())
    return digest.hexdigest()
