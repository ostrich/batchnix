"""Windows observations, per-case provenance, and atomic snapshot updates."""

import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path

from fixtures import fingerprint
from inventory import read_json

FORMAT_VERSION = 2


def empty_snapshot():
    return {"version": FORMAT_VERSION, "references": {}, "cases": {}}


def load_snapshot(path):
    snapshot = read_json(path)
    if snapshot.get("version") != FORMAT_VERSION:
        raise ValueError(f"Unsupported snapshot format in {path}")
    return snapshot


def verify_snapshot(snapshot, cases, *, allow_stale=False):
    entries = snapshot["cases"]
    references = snapshot["references"]
    missing = {case["id"] for case in cases} - entries.keys()
    extra = entries.keys() - {case["id"] for case in cases}
    stale = [case["id"] for case in cases if case["id"] in entries
             and entries[case["id"]]["fingerprint"] != fingerprint(case)]
    for name, entry in entries.items():
        if entry["reference"] not in references or "timeout" in entry["observation"]:
            raise ValueError(f"Invalid reference observation for {name}")
    if extra or (not allow_stale and (missing or stale)):
        raise ValueError(f"Reference inventory differs. Missing {sorted(missing)}, "
                         f"removed {sorted(extra)}, stale {stale}")


def add_reference(snapshot, metadata):
    label = hashlib.sha256(json.dumps(metadata, sort_keys=True).encode()).hexdigest()[:16]
    snapshot["references"][label] = metadata
    return label


def write_snapshot(path, snapshot, cases):
    verify_snapshot(snapshot, cases, allow_stale=True)
    # A partial recording may mix Windows builds. Keep provenance for all
    # unchanged cases and drop only references no case uses.
    used = {entry["reference"] for entry in snapshot["cases"].values()}
    snapshot["references"] = {key: value for key, value in snapshot["references"].items() if key in used}
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", newline="\n",
                                         dir=path.parent, delete=False) as stream:
            temporary = Path(stream.name)
            json.dump(snapshot, stream, indent=2, sort_keys=True)
            stream.write("\n")
        # Write the full snapshot beside its destination so an interrupted write
        # cannot truncate the previous reference in place.
        os.replace(temporary, path)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def windows_user_locale():
    # Query the current user's locale directly. Starting PowerShell just to
    # run Get-Culture can exceed the setup timeout on a busy runner.
    import ctypes

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    name = ctypes.create_unicode_buffer(85)  # LOCALE_NAME_MAX_LENGTH
    if not kernel.GetUserDefaultLocaleName(name, len(name)):
        raise ctypes.WinError(ctypes.get_last_error())
    return name.value


def windows_metadata():
    system = Path(os.environ["SystemRoot"]) / "System32"
    cmd = system / "cmd.exe"

    def query(value):
        return subprocess.check_output([str(cmd), "/D", "/C", value], timeout=8).decode("ascii", "backslashreplace").strip()

    locale = os.environ.get("BATCHNIX_REFERENCE_LOCALE") or windows_user_locale()
    return {"build": query("ver"), "code_page": query("chcp"), "locale": locale}
