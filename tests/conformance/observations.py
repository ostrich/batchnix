"""Capture filesystem effects and normalize reference observations."""

import base64
import datetime
import hashlib
import os
import re
import stat
import subprocess
from pathlib import Path

from workspace import NATIVE, fixture_path

OUTPUT_LIMIT = 4 * 1024 * 1024


def encoded(data):
    return base64.b64encode(data).decode("ascii")


def file_effect(path, hash_large):
    if hash_large and (size := path.stat().st_size) >= 65536:
        digest = hashlib.sha256()
        with path.open("rb") as source:
            for chunk in iter(lambda: source.read(65536), b""):
                digest.update(chunk)
        return {"size": size, "sha256": digest.hexdigest()}
    data = path.read_bytes()
    return {"bytes": encoded(data)}


def archived(path):
    if NATIVE:
        return bool(path.stat().st_file_attributes & stat.FILE_ATTRIBUTE_ARCHIVE)
    if hasattr(os, "getxattr"):
        flags = os.getxattr(path, "user.DOSATTRIB")
    else:
        flags = bytes.fromhex(subprocess.check_output(
            ["xattr", "-px", "user.DOSATTRIB", path], text=True))
    # The archive fixtures use Samba v5, with the DOS mask at byte 12.
    if len(flags) != 24 or flags[:8] != bytes.fromhex("0000050005000000") or not flags[8] & 1:
        raise ValueError(f"Invalid Samba DOS attributes on {path}")
    return bool(flags[12] & 32)


def artifacts(workspace_root, names, archive_flags=(), *, hash_large=False, text_paths=()):
    text_paths = set(text_paths)

    def effect(path):
        if path.relative_to(workspace_root).as_posix() in text_paths:
            return {"text": normalize_output(path.read_bytes(), workspace_root)}
        return file_effect(path, hash_large)

    result = {}
    for name in names:
        path = fixture_path(workspace_root, name)
        if path.is_file():
            result[name] = effect(path)
        elif path.is_dir():
            result[name] = {
                "tree": {
                    entry.relative_to(path).as_posix(): (
                        {"directory": True} if entry.is_dir() else effect(entry)
                    )
                    for entry in sorted(path.rglob("*"))
                }
            }
        else:
            result[name] = None
    if archive_flags:
        result["archive_flags"] = {
            name: archived(fixture_path(workspace_root, name))
            for name in archive_flags
        }
    return result


def normalize_output(data, workspace_root):
    if len(data) > OUTPUT_LIMIT:
        raise ValueError("Output exceeded the fixture limit")
    try:
        value = data.decode("utf-8")
    except UnicodeDecodeError:
        value = data.decode("cp437")
    value = value.replace("\r\n", "\n")
    roots = sorted({str(workspace_root), str(workspace_root.resolve())}, key=len, reverse=True)
    root_pattern = "(?:" + "|".join(map(re.escape, roots)) + ")"
    # Mask the temporary root while retaining separators in command-relative names.
    def substitute(match):
        return "$ROOT" + match[1].replace("\\", "/")
    return re.sub(root_pattern + r'([/\\][^\r\n"<>|:*?]*)?', lambda m: substitute(m) if m[1] else "$ROOT",
                  value, flags=re.IGNORECASE if NATIVE else 0)


def contains_help_switch(value, switch):
    # A colon-terminated spelling includes its operand. Other switches need
    # token boundaries, including digit boundaries for switches such as /C.
    end = "" if switch.endswith(":") else r"(?![A-Za-z0-9_])"
    return bool(re.search(r"(?<![A-Za-z0-9_/])" + re.escape(switch) + end, value))


def owner_listing_names(case):
    # DIR /Q pads short owners but lets long ones spill past the column.
    # Match the longest declared name from the right, since both fields can contain spaces.
    names = {".", ".."}
    for field in ("files", "files_base64", "directories"):
        for path in case.get(field, ()):
            names.update(re.split(r"[/\\]", path))
    return sorted(names - {""}, key=len, reverse=True)


def mask_listing_owner(line, names):
    if not line.strip() or line.startswith((" Directory of ", "     Total Files Listed:")):
        return line
    if re.fullmatch(r"\s*[\d,]+ (?:File\(s\)\s+[\d,]+ bytes|Dir\(s\))", line):
        return line
    timestamp = r"(?:\$DIRECTORY_TIME|\d{2}/\d{2}/\d{4}  \d{2}:\d{2} [AP]M)"
    row = re.fullmatch(rf"({timestamp}\s+(?:<DIR>|[\d,]+))\s+(.+)", line)
    if row:
        for name in names:
            owner = row[2].removesuffix(" " + name)
            if owner != row[2] and owner.strip():
                return f"{row[1]} $OWNER {name}"
    # Never include the original row in the error or a saved reference.
    raise ValueError("Unrecognized DIR /Q row or undeclared filename")


def normalize_observation(case, observation):
    """Only normalize presentation fields specific to the machine or host."""
    result = dict(observation)
    value = result.get("stdout", "")
    comparison = case.get("comparison", "exact")
    if comparison == "help-options" and isinstance(value, str):
        command = case["help_command"]
        if command == "PAUSE":
            has_usage = "Press any key to continue" in value
        else:
            has_usage = re.search(rf"(?m)^\s*(?:Usage :: )?{command}\b|(?m:^\s*[^\n]*\|\s*{command}\b)", value)
        tokens = sorted(option for option in case.get("help_options", [])
                        if contains_help_switch(value, option))
        result["stdout"] = {"command": command, "usage": bool(has_usage), "options": tokens}
    elif comparison == "host-version":
        if re.fullmatch(r"\s*(?:Microsoft Windows \[Version \d+(?:\.\d+)+\]|Batchnix \d+(?:\.\d+)+(?: \([a-z]+\))?)\s*", value):
            result["stdout"] = "$HOST_VERSION"
    elif comparison == "copy-help-options" and isinstance(value, str):
        synopsis = next((line for line in value.splitlines() if line.startswith("COPY [")), "")
        result["stdout"] = sorted(set(re.findall(r"/-?[A-Z]+", synopsis))) if "source" in synopsis else []
    elif comparison in {"dir-listing", "dir-listing-owner"}:
        names = owner_listing_names(case) if comparison == "dir-listing-owner" else None
        lines = []
        for line in value.splitlines():
            if line.startswith((" Volume in drive ", " Volume Serial Number ")):
                continue
            line = re.sub(r"^(\s*\d+ Dir\(s\))\s+[-,0-9]+ bytes free$", r"\1", line)
            line = re.sub(r"^\d{2}/\d{2}/\d{4}  \d{2}:\d{2} [AP]M(?=    <DIR>)", "$DIRECTORY_TIME", line)
            if names is not None:
                line = mask_listing_owner(line, names)
            lines.append(line)
        result["stdout"] = "\n".join(lines) + ("\n" if lines and value.endswith("\n") else "")
    elif comparison == "tree-header":
        lines = value.split("\n")
        if (len(lines) >= 2
                and (lines[0] == "Folder PATH listing" or lines[0].startswith("Folder PATH listing for volume "))
                and lines[1].startswith("Volume serial number is ")):
            lines = lines[2:]
        if lines and lines[0].startswith("$ROOT/"):
            lines[0] = lines[0].casefold()
        result["stdout"] = "\n".join(lines)
    elif comparison == "robocopy-job":
        value = re.sub(r"(?m)(Job File : [^\n]+)", lambda match: match[0].casefold(), value)
    if comparison in {"robocopy-job", "robocopy-report", "robocopy-parallel"}:
        value = re.sub(r"(?m)^(\s*(?:Started|Ended) :)[^\n]*", r"\1 $TIME", value)
        value = re.sub(r"(?m)^(\s*Times :)[^\n]*", r"\1 $DURATION", value)
        value = re.sub(r"(?m)^\d{4}/\d{2}/\d{2} \d{2}:\d{2}:\d{2}(?= ERROR \d)", "$TIME", value)
        # A zero-duration stock copy omits both rate rows.
        value = re.sub(r"(?m)\n\n^   Speed :[^\n]*\n   Speed :[^\n]*\n", "", value)
        result["stdout"] = value
    if comparison == "robocopy-parallel":
        # Quiet /MT runs may report an extra and a copy error in either order.
        # Keep duplicates and error details, and preserve unrecognized output.
        records = re.findall(
            r"(?m)^\$TIME ERROR \d+[^\n]*\n[^\t\n][^\n]*\n"
            r"|^\t[^\n]*\n|^ERROR: RETRY LIMIT EXCEEDED\.\n|^\n",
            value,
        )
        if "".join(records) == value:
            result["stdout"] = "".join(sorted(record for record in records if record != "\n"))
    if comparison == "xcopy-source-drive":
        # Windows prefixes a relative source name with the drive of the fixture.
        result["stdout"] = re.sub(r"(?m)^[A-Z]:(?=[^/\\:\r\n]+(?:\n| \(Y/N\)\?))", "", value)
    return result


def collect_observation(workspace_root, case, result):
    observation = {
        "exit": result.returncode,
        "stdout": normalize_output(result.stdout, workspace_root),
        "stderr": normalize_output(result.stderr, workspace_root),
        "artifacts": artifacts(workspace_root, case.get("watch", []), case.get("archive_flags", []),
                               hash_large="stress" in case or case.get("suite") == "torture",
                               text_paths=case.get("watch_text", ())),
    }
    for name in case.get("watch_builtin_users_read", ()):
        system = Path(os.environ["SystemRoot"]) / "System32"
        path = fixture_path(workspace_root, name)
        output = subprocess.check_output([str(system / "icacls.exe"), str(path)], timeout=8)
        observation["artifacts"].setdefault("builtin_users_read", {})[name] = b"BUILTIN\\Users:(R)" in output
    for name in case.get("watch_streams", ()):
        base, stream = name.split(":")
        path = Path(f"{fixture_path(workspace_root, base)}:{stream}")
        try:
            value = encoded(path.read_bytes())
        except FileNotFoundError:
            value = None
        observation["artifacts"].setdefault("streams", {})[name] = value
    for name in case.get("watch_mtime", ()):
        path = fixture_path(workspace_root, name)
        timestamp = path.stat().st_mtime_ns if path.exists() else None
        if timestamp is not None:
            seconds, nanos = divmod(timestamp, 10**9)
            wall_time = datetime.datetime.fromtimestamp(seconds).replace(tzinfo=datetime.timezone.utc)
            timestamp = int(wall_time.timestamp()) * 10**9 + nanos
        observation["artifacts"].setdefault("mtime", {})[name] = timestamp
    if case.get("watch_attributes"):
        attributes = {}
        for root in case.get("watch", ()):
            for name, effect in (observation["artifacts"].get(root) or {}).get("tree", {}).items():
                if effect.get("directory"):
                    continue
                relative = f"{root}/{name}"
                info = fixture_path(workspace_root, relative).stat()
                attributes[relative] = {
                    "readonly": not bool(info.st_mode & stat.S_IWUSR),
                    "hidden": (bool(info.st_file_attributes & stat.FILE_ATTRIBUTE_HIDDEN)
                               if NATIVE else name.rsplit("/", 1)[-1].startswith(".")),
                }
        observation["artifacts"]["attributes"] = attributes
    if case.get("raw_bytes"):
        observation["windows_bytes"] = {"stdout": encoded(result.stdout)}
    elif NATIVE and case.get("windows_bytes"):
        observation["windows_bytes"] = {
            "stdout": encoded(result.stdout),
            "stderr": encoded(result.stderr),
        }
    if case.get("raw_stderr"):
        observation.setdefault("windows_bytes", {})["stderr"] = encoded(result.stderr)
    for name in case.get("watch_sha256", []):
        path = fixture_path(workspace_root, name)
        observation["artifacts"][name] = {
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest()
        } if path.is_file() else None
    for name in case.get("watch_sparse", []):
        path = fixture_path(workspace_root, name)
        info = path.stat() if path.is_file() else None
        if info is None:
            sparse = None
        elif NATIVE:
            sparse = bool(info.st_file_attributes & stat.FILE_ATTRIBUTE_SPARSE_FILE)
        else:
            sparse = info.st_blocks * 512 < info.st_size
        observation["artifacts"].setdefault("sparse_flags", {})[name] = sparse
    return observation
