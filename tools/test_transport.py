"""Transfer an isolated test checkout and its results over OpenSSH."""

import argparse
import base64
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile


FRAME = b"BATCHNIX-TEST "
SOURCE_ROOTS = (".gitattributes", "Cargo.toml", "Cargo.lock", "batchnix.toml", "src", "tests", "tools")
RUNNER_FILES = {"tools/test_runner.py", "tools/test_transport.py"}
# Run through the target's configured shell with an ASCII-only command. The
# actual job options travel inside the archive rather than through that shell.
BOOTSTRAP = """
import base64,io,pathlib,runpy,sys,tempfile,time,zipfile
tmp=tempfile.TemporaryDirectory(prefix='batchnix-test-')
try:
    root=pathlib.Path(tmp.name)
    with zipfile.ZipFile(io.BytesIO(base64.b64decode(sys.stdin.buffer.read()))) as package:
        package.extractall(root)
    sys.path.insert(0,str(root/'tools'))
    sys.argv=[str(root/'tools/test_transport.py'),str(root)]
    runpy.run_path(sys.argv[0],run_name='__main__')
finally:
    # Windows can briefly retain an image lock after the last process exits.
    for attempt in range(21):
        try:
            tmp.cleanup()
            break
        except PermissionError as error:
            if getattr(error,'winerror',None) not in (5,32) or attempt==20:
                raise
            time.sleep(0.1)
"""


def source_paths(root):
    if (root / ".git").exists():
        output = subprocess.check_output(
            ["git", "ls-files", "-z", "--cached", "--", *SOURCE_ROOTS], cwd=root)
        names = {os.fsdecode(name) for name in output.split(b"\0") if name}
        return sorted(names | RUNNER_FILES)
    # Source distributions already omit untracked workspace data.
    return sorted(path.relative_to(root).as_posix()
                  for name in SOURCE_ROOTS
                  for path in ([root / name] if (root / name).is_file() else (root / name).rglob("*"))
                  if path.is_file() and "__pycache__" not in path.parts)


def bundle(root, request, destination, binary):
    with zipfile.ZipFile(destination, "w", zipfile.ZIP_DEFLATED) as archive:
        for name in source_paths(root):
            path = root / name
            if path.is_symlink() or not path.resolve().is_relative_to(root):
                raise ValueError(f"Cannot stage a source symlink: {name}")
            if path.is_file():
                archive.write(path, name)
        if binary:
            archive.write(binary.resolve(strict=True), ".test-binary")
            request = {**request, "binary": ".test-binary"}
        if fixtures := request.get("fixtures"):
            staged = {}
            for key, path in fixtures.items():
                name = ".test-fixtures/" + path.name
                archive.write(path, name)
                staged[key] = name
            request = {**request, "fixtures": staged}
        archive.writestr(".test-request.json", json.dumps(request))
    destination.seek(0)


def remote_command(launcher):
    parts = launcher.split()
    if not parts or parts[0].startswith("-") or any(not re.fullmatch(r"[\w./:-]+", part, re.ASCII)
                                                    for part in parts):
        raise ValueError("Remote Python must be a program name or path without spaces and simple flags")
    script = base64.b64encode(BOOTSTRAP.encode()).decode("ascii")
    return " ".join(parts) + f' -u -c "exec(__import__(\'base64\').b64decode(\'{script}\'))"'


def extract_results(source, output):
    source.seek(0)
    with zipfile.ZipFile(source) as archive:
        names = set()
        for member in archive.infolist():
            name = PurePosixPath(member.filename)
            if (name.is_absolute() or not name.parts or ".." in name.parts
                    or any(":" in part or "\\" in part for part in name.parts)):
                raise ValueError("Unsafe path in remote results")
            target = output.joinpath(*name.parts)
            key = str(name).casefold() if os.name == "nt" else str(name)
            if key in names or target.exists():
                raise ValueError("Duplicate path in remote results")
            names.add(key)
            target.parent.mkdir(parents=True, exist_ok=True)
            with archive.open(member) as incoming, target.open("xb") as stream:
                shutil.copyfileobj(incoming, stream)


def run_remote(root, destination, launcher, request, output, emit, binary):
    try:
        if not destination or destination.startswith("-") or any(ch.isspace() for ch in destination):
            raise ValueError("Invalid SSH destination")
        command = ["ssh", "-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10",
                   "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3",
                   destination, remote_command(launcher)]
        with (tempfile.TemporaryFile() as package, tempfile.TemporaryFile() as payload,
              tempfile.TemporaryFile() as results):
            bundle(root, request, package, binary)
            base64.encode(package, payload)
            payload.seek(0)
            result = None
            with subprocess.Popen(command, stdin=payload, stdout=subprocess.PIPE) as connection:
                for line in connection.stdout:
                    if not line.startswith(FRAME):
                        sys.stderr.write(line.decode("utf-8", errors="replace"))
                        continue
                    message = json.loads(line[len(FRAME):])
                    if message["type"] == "log":
                        emit(message["text"])
                    elif message["type"] == "archive":
                        results.write(base64.b64decode(message["data"], validate=True))
                    elif message["type"] == "exit" and result is None:
                        result = message["code"]
                    else:
                        raise ValueError("Unexpected remote response")
            if connection.returncode != 0 or result not in (0, 1, 2):
                raise ValueError(f"SSH worker did not return a complete result (SSH exit {connection.returncode})")
            extract_results(results, output)
            return result
    except (KeyError, OSError, ValueError, subprocess.SubprocessError, zipfile.BadZipFile) as error:
        print(f"SSH transport failed: {error}", file=sys.stderr)
        (output / "summary.json").write_text('{"status": "transport-error"}\n', encoding="utf-8")
        return 3


def send(message):
    sys.stdout.buffer.write(FRAME + json.dumps(message).encode("ascii") + b"\n")
    sys.stdout.buffer.flush()


def worker(root):
    from test_runner import execute

    request = argparse.Namespace(**json.loads((root / ".test-request.json").read_text(encoding="utf-8")))
    if getattr(request, "binary", None):
        name = "batchnix.exe" if os.name == "nt" else "batchnix"
        binary_dir = root / ".test-bin"
        binary_dir.mkdir()
        request.binary = (root / request.binary).rename(binary_dir / name)
        request.binary.chmod(0o700)
    if fixtures := getattr(request, "fixtures", None):
        request.fixtures = {key: root / name for key, name in fixtures.items()}
        for path in request.fixtures.values():
            path.chmod(0o700)
    # Keep reports outside the checkout so the build can never be returned as a result.
    with tempfile.TemporaryDirectory(prefix="batchnix-report-") as name:
        output = Path(name)
        code = execute(request, output, lambda text: send({"type": "log", "text": text}))
        with tempfile.TemporaryFile() as results:
            with zipfile.ZipFile(results, "w", zipfile.ZIP_DEFLATED) as archive:
                for path in sorted(output.rglob("*")):
                    if path.is_file():
                        archive.write(path, path.relative_to(output).as_posix())
            results.seek(0)
            while chunk := results.read(48 * 1024):
                send({"type": "archive", "data": base64.b64encode(chunk).decode("ascii")})
        send({"type": "exit", "code": code})


if __name__ == "__main__":
    worker(Path(sys.argv[1]))
