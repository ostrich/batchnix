"""Run a trusted fixture driver and its candidate in a new Linux sandbox per case."""

import json
import os
from pathlib import Path
import subprocess
import sys
import sysconfig
import tempfile


def runtime():
    # Never run ldd on the candidate. Only expose the system interpreter,
    # its standard library and the runtime libraries needed by a Rust build.
    python = Path(sys.executable).resolve()
    stdlib = Path(sysconfig.get_path("stdlib")).resolve()
    if not all(path.is_relative_to("/usr") for path in (python, stdlib)):
        raise RuntimeError("Use a system Python installed under /usr")
    yield python, python
    yield stdlib, stdlib
    libs = subprocess.check_output(["/usr/bin/ldd", python], text=True)
    for line in libs.splitlines():
        name = line.split("=>")[-1].strip().split()[0]
        if name.startswith("/"):
            # ldd may print the loader's requested path and resolved path.
            requested = line.split()[0]
            yield Path(name).resolve(), requested if requested.startswith("/") else name
    cache = subprocess.check_output(["/sbin/ldconfig", "-p"], text=True)
    gcc = next(row.split()[-1] for row in cache.splitlines()
               if row.strip().startswith("libgcc_s.so.1 "))
    yield Path(gcc).resolve(), gcc


class Sandbox:
    def __init__(self, binary):
        if sys.platform != "linux":
            raise RuntimeError("Candidate execution requires Linux isolation")
        if not binary.is_file() or not os.access(binary, os.X_OK):
            raise ValueError("Candidate must be an executable file")
        self.argv = [
            "/usr/bin/systemd-run", "--user", "--scope", "--quiet",
            "-p", "TasksMax=16", "-p", "MemoryMax=192M", "-p", "MemorySwapMax=0",
            "-p", "CPUQuota=100%", "/usr/bin/bwrap",
            "--unshare-all", "--unshare-user", "--disable-userns", "--assert-userns-disabled",
            "--new-session", "--die-with-parent", "--cap-drop", "ALL", "--clearenv",
        ]
        for source, name in runtime():
            self.argv.extend(["--ro-bind", str(source), str(name)])
        # Mask third-party packages installed under the standard library.
        packages = Path(sysconfig.get_path("stdlib")) / "site-packages"
        if packages.is_dir():
            self.argv.extend(["--tmpfs", str(packages), "--remount-ro", str(packages)])
        self.argv.extend([
            "--ro-bind", str(binary.resolve(strict=True)), "/batchnix",
            "--ro-bind", str(Path(__file__).with_name("worker.py").resolve()), "/worker.py",
            "--size", str(16 << 20), "--tmpfs", "/work", "--chdir", "/work",
            "--remount-ro", "/", str(Path(sys.executable).resolve()), "-ISB", "/worker.py",
        ])
        # No generated command is submitted until these checks have passed.
        with tempfile.NamedTemporaryFile() as sentinel:
            if self._invoke({"probe": sentinel.name}) != {"isolated": True}:
                raise RuntimeError("Sandbox preflight failed")

    def _invoke(self, request):
        result = subprocess.run(self.argv, input=json.dumps(request).encode(), cwd="/",
                                capture_output=True, timeout=15)
        if result.returncode:
            raise RuntimeError(f"Sandbox failure ({result.returncode}): {result.stderr[-2000:]!r}")
        return json.loads(result.stdout)

    def observe(self, line):
        return self._invoke({"line": line})
