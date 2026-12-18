"""Interactive prompt recovery, history, and completion scenarios."""

import os
import shutil
import subprocess
from pathlib import Path

from . import Console, Transcript


def startup_scripts(binary, root):
    settings = root / "settings"
    settings.mkdir()
    config = settings / "batchnix.toml"
    config.write_text("[interactive]\nstartup = 'init script.cmd'\n")
    (settings / "init script.cmd").write_bytes(
        b"@echo off\r\necho ran>>runs.txt\r\nset TEST_INIT=ready\r\ndoskey greet=echo hello $1\r\n"
    )
    # A same-named file in the launch directory must never win lookup.
    (root / "init script.cmd").write_bytes(b"@exit 9\r\n")
    marker = root / "runs.txt"
    env = dict(os.environ, TERM="xterm", PROMPT="start$G")
    # Give -n a real user configuration to bypass without using the host profile.
    env["APPDATA" if os.name == "nt" else "XDG_CONFIG_HOME"] = str(root)
    user = root / "batchnix"
    user.mkdir()
    (user / "batchnix.toml").write_text("[interactive]\nstartup = '../settings/init script.cmd'\n")
    args = ["-c", "settings/batchnix.toml"]

    def launch(options, *, commands=(), diagnostic=None, prompt=True):
        transcript = Transcript()
        session = Console([str(binary), *options], root, env, transcript.append, interactive=True)
        try:
            if diagnostic:
                transcript.expect(diagnostic)
            if prompt:
                transcript.expect(b"start>")
                for command, result in commands:
                    session.type(command + b"\r")
                    if result:
                        transcript.expect(result)
                    transcript.expect(b"start>")
                session.type(b"exit 0\r")
            assert session.wait(8) == 0, options
        finally:
            session.close()

    launch(args, commands=[(b"greet world", b"hello world"), (b"doskey /history >history.txt", None)])
    assert (root / "history.txt").read_text().splitlines() == ["greet world", "doskey /history >history.txt"]
    launch([*args, "/K", "echo %TEST_INIT%>value.txt"])
    assert (root / "value.txt").read_text().strip() == "ready"
    launch([*args, "/D"])
    launch(["-n"])
    launch([*args, "/C", "exit 0"], prompt=False)
    (root / "plain.cmd").write_bytes(b"@exit 0\r\n")
    launch([*args, "plain.cmd"], prompt=False)
    assert marker.read_text().splitlines() == ["ran", "ran"]

    config.write_text("[interactive]\nstartup = 'missing.cmd'\n")
    launch(args, diagnostic=b"batchnix: startup")
    print("PASS terminal.startup", flush=True)


def interrupt_recovery(executable, use_reference, root):
    scripts = root / "quoted scripts"
    scripts.mkdir()
    child_dir = root / "child cwd"
    child_dir.mkdir()
    child = root / "interrupt.exe"
    if override := os.environ.get("BATCHNIX_INTERRUPT_FIXTURE"):
        shutil.copyfile(override, child)
        child.chmod(0o700)
    else:
        subprocess.run(["rustc", "--edition", "2024",
                        str(Path(__file__).with_name("interrupt_child.rs")), "-o", str(child)],
                       check=True, timeout=60)
    (scripts / "stop here.cmd").write_bytes(
        b'@echo off\r\ncd "child cwd"\r\n"..\\interrupt.exe"\r\necho unexpected>continued.txt\r\n'
    )
    transcript = Transcript()
    args = [str(executable), "/D", "/Q", "/E:ON", "/V:OFF"] if use_reference else [str(executable), "-n"]
    env = dict(os.environ, TERM="xterm", PROMPT="probe:$P$G")
    session = Console(args, root, env, transcript.append, interactive=True)
    try:
        transcript.expect(root.name.encode() + b">")
        session.type(b'"quoted scripts\\stop here.cmd"\r')
        transcript.expect(b"interrupt-ready")
        session.interrupt()
        cwd = b"child cwd>"
        confirm = b"Terminate batch job (Y/N)?"
        if transcript.expect_any(cwd, confirm) == confirm:
            session.type(b"y\r")
            transcript.expect(cwd)
        session.type(b"echo recovered=[%ERRORLEVEL%]\r")
        transcript.expect(b"\nrecovered=[")
        status = b"-1073741510]" if use_reference else b"130]"
        transcript.expect(status)
        print(f"INFO terminal.interrupt status={status[:-1].decode('ascii')}", flush=True)
        transcript.expect(cwd)
        session.type(b"echo input-restored\r")
        transcript.expect(b"\ninput-restored\r\n" if os.name != "nt" else b"\ninput-restored")
        transcript.expect(cwd)
        session.type(b"exit 0\r")
        assert session.wait(8) == 0, "interrupt"
        assert not (child_dir / "continued.txt").exists(), "interrupted batch file resumed"
        print("PASS terminal.interrupt", flush=True)
    finally:
        session.close()


def editing_and_history(binary, directory):
    transcript = Transcript(screen_text=False, timeout=5)
    environment = dict(os.environ, TERM="xterm", PROMPT="batchnix$G")
    terminal = Console([binary, "-n"], directory, environment, transcript.append, interactive=True, size=(28, 100))
    try:
        transcript.expect(b"batchnix>")
        terminal.type(b"echo recorded\r")
        transcript.expect(b"\r\nrecorded\r\n")
        transcript.expect(b"batchnix>")
        terminal.type(b"\x1b[A\r")
        transcript.expect(b"\r\nrecorded\r\n")
        transcript.expect(b"batchnix>")
        terminal.type(b"doskey greet=echo hello $1$Techo done\r")
        transcript.expect(b"batchnix>")
        terminal.type(b"greet world\r")
        transcript.expect(b"\r\nhello world\r\ndone\r\n")
        transcript.expect(b"batchnix>")
        terminal.type(b"doskey /listsize=2\r")
        transcript.expect(b"batchnix>")
        terminal.type(b"doskey /history\r")
        transcript.expect(b"\r\ndoskey /listsize=2\r\ndoskey /history\r\n")
        transcript.expect(b"batchnix>")
        terminal.type(b"type unique-fi\t\r")
        transcript.expect(b"\r\ncompleted\r\n")
        transcript.expect(b"batchnix>")
        for prefix in (b'type "space dir/with sp', b'type space^ dir/with^ sp'):
            terminal.type(prefix + b"\t\r")
            transcript.expect(b"\r\nspace-completed\r\n")
            transcript.expect(b"batchnix>")
        terminal.type(b"./foreground\r")
        transcript.expect(b"foreground-ready\r\n")
        terminal.type(b"\x03")
        transcript.expect(b"batchnix>")
        terminal.type(b"./foreground | findstr foreground-ready\r")
        transcript.expect(b"foreground-ready\r\n")
        terminal.type(b"\x03")
        transcript.expect(b"batchnix>")
        terminal.type(b"echo interrupted=%ERRORLEVEL%\r")
        transcript.expect(b"\r\ninterrupted=130\r\n")
        transcript.expect(b"batchnix>")
        terminal.type(b"echo still-running\r")
        transcript.expect(b"\r\nstill-running\r\n")
        transcript.expect(b"batchnix>")
        terminal.type(b"exit 0\r")
        assert terminal.wait(5) == 0
    finally:
        terminal.close()


def unix_editor_smoke(binary, directory):
    (directory / "unique-file.txt").write_text("completed\n")
    (directory / "space dir").mkdir()
    (directory / "space dir" / "with spaces.txt").write_text("space-completed\n")
    foreground = directory / "foreground"
    foreground.write_text("#!/bin/sh\nprintf 'foreground-ready\\n'\nexec sleep 30\n")
    foreground.chmod(0o700)
    editing_and_history(binary, directory)
