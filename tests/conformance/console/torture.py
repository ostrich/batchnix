"""Preview a staged release and use a case-sensitive key to publish or discard it."""

import os
import subprocess

from capture import retain_failed_workspace
from observations import encoded
from workspace import workspace

from . import Console, Transcript

SCRIPT = [
    '@echo off',
    'md staged',
    'echo staged release>staged\\release.txt',
    'more /e preview.txt notes.txt',
    'choice /c Aa /cs /n /m "Publish with A or discard with a"',
    'if errorlevel 3 exit /b 3',
    'if errorlevel 2 goto discard',
    'if not errorlevel 1 exit /b 4',
    'move /y staged\\release.txt published\\release.txt >nul',
    'if errorlevel 1 exit /b 5',
    'rd staged',
    'echo branch=published',
    'exit /b 0',
    ':discard',
    'rd /s /q staged',
    'echo branch=discarded',
    'exit /b 0',
]


def run_preview(root, publish, transcript, args):
    (root / "preview.txt").write_bytes(
        b"".join(f"manifest-row-{number:02}\r\n".encode() for number in range(80))
    )
    (root / "notes.txt").write_bytes(b"second-file: release notes\r\n")
    published = root / "published"
    published.mkdir()
    (published / "user.ini").write_bytes(b"preserve\r\n")
    (root / "preview.cmd").write_bytes(("\r\n".join(SCRIPT) + "\r\n").encode())
    session = Console(args, root, dict(os.environ, TERM="xterm", MORE=""), transcript.append)
    try:
        transcript.expect(b"manifest-row-22")
        transcript.expect(b"More")
        session.send(b"s")
        transcript.expect_any(b"lines:", b"Lines:")
        session.send(b"3\r")
        transcript.expect(b"manifest-row-26")
        transcript.expect(b"More")
        session.send(b"f")
        transcript.expect(b"second-file: release notes")
        transcript.expect(b"Publish with A or discard with a")
        session.send(b"A" if publish else b"a")
        transcript.expect(b"branch=published" if publish else b"branch=discarded")
        status = session.wait(8)
        if status != 0:
            raise AssertionError(f"Preview exited with {status}")
    finally:
        session.close()
    for number in (23, 24, 25):
        if f"manifest-row-{number:02}".encode() in transcript.data:
            raise AssertionError(f"Pager displayed skipped row {number}")
    if (published / "user.ini").read_bytes() != b"preserve\r\n":
        raise AssertionError("Preview changed user settings")
    if (root / "staged").exists():
        raise AssertionError("Preview left its staging tree")
    release = published / "release.txt"
    if publish:
        if release.read_bytes().strip() != b"staged release":
            raise AssertionError("Preview published the wrong file")
    elif release.exists():
        raise AssertionError("Discard published a release")


def run_torture_terminal(executable, use_reference):
    failures = 0
    for publish, name in ((True, "publish"), (False, "discard")):
        with workspace("batchnix-release-preview-") as root:
            transcript = Transcript()
            args = [str(executable)]
            if use_reference:
                args.extend(["/D", "/E:ON", "/V:OFF", "/C"])
            args.append("preview.cmd")
            try:
                run_preview(root, publish, transcript, args)
            except (AssertionError, OSError, TimeoutError, subprocess.TimeoutExpired) as error:
                print(f"FAIL terminal.torture-{name} {error}", flush=True)
                retain_failed_workspace(root, {"id": f"terminal.torture-{name}"},
                                        {"error": str(error), "console_bytes": encoded(transcript.data)}, args)
                failures += 1
            else:
                print(f"PASS terminal.torture-{name}", flush=True)
    return int(failures != 0)
