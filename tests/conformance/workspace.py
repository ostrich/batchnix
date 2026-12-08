"""Own temporary test workspaces, including Windows cleanup retries."""

from contextlib import contextmanager
import os
from pathlib import Path, PurePosixPath
import tempfile
import time

NATIVE = os.name == "nt"


def fixture_path(root, name):
    value = PurePosixPath(name)
    if not value.parts or value.is_absolute() or any(
        p in (".", "..") or ":" in p or "\\" in p for p in value.parts
    ):
        raise ValueError(f"Invalid fixture path {name!r}")
    return root.joinpath(*value.parts)


@contextmanager
def workspace(prefix="batchnix-conformance-"):
    temporary = tempfile.TemporaryDirectory(prefix=prefix)
    try:
        yield Path(temporary.name)
    finally:
        # Windows can briefly retain the mapped fixture executable after
        # cmd.exe and the pipeline have exited.
        for delay in (0.05, 0.1, 0.2, 0.4, 0.8, None):
            try:
                temporary.cleanup()
                break
            except PermissionError as error:
                if not NATIVE or getattr(error, "winerror", None) != 32 or delay is None:
                    raise
                time.sleep(delay)
