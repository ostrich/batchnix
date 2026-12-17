"""Terminal utility scenarios and the switches they assert."""

import os
import re
import time
from dataclasses import dataclass

from . import CONSOLE_LINE, CSI, Console, Transcript


@dataclass(frozen=True)
class Scenario:
    name: str
    lines: list[str]
    prompt: bytes
    key: bytes
    final: bytes
    switches: tuple[str, ...] = ()


SCENARIOS = [
    Scenario("choice", ["choice /c Aa /cs /n /m Pick", "echo selected=%ERRORLEVEL%"],
     b"Pick", b"a", b"selected=2", ("CHOICE:/CS",)),
    Scenario("pause", ["pause", "echo resumed"], b"Press any key to continue . . .", b"x", b"resumed"),
    Scenario("timeout", ["timeout /t 2 /nobreak", "if errorlevel 1 exit /b 35", "echo finished"],
     b"Waiting for 2 seconds, press CTRL+C to quit ...", b"x", b"finished", ("TIMEOUT:/NOBREAK",)),
    Scenario("more", ["more /e page.txt", "echo pager-returned"], b"-- More (38%) --", b"q", b"pager-returned", ("MORE:/E",)),
    Scenario("more-formfeed", ["more /e /p formfeed.txt", "echo formfeed-returned"],
     b"More", b"q", b"formfeed-returned", ("MORE:/P",)),
    Scenario("more-next-file", ["more /e page.txt short.txt", "echo next-file-returned"],
     b"More", b"f", b"second input file"),
    Scenario("more-file-boundary", ["more /e near-page.txt short.txt", "echo file-boundary-returned"],
     b"-- More (100%) --", b" ", b"second input file"),
    Scenario("more-skipped-file", ["more /e +22 near-page.txt page.txt", "echo skipped-file-returned"],
     b"-- More (38%) --", b"q", b"skipped-file-returned"),
    Scenario("more-redirected", ["more /e <page.txt", "echo redirected-pager-returned"],
     b"More", b"q", b"redirected-pager-returned"),
    Scenario("dir", ["dir /p /b /on listing", "echo listing-returned"],
     b"Press any key to continue . . .", b"x", b"listing-returned", ("DIR:/P",)),
]


def run_command_scenarios(executable, use_reference, root):
    (root / "page.txt").write_bytes(b"".join(f"record {n:02}\r\n".encode() for n in range(60)))
    (root / "near-page.txt").write_bytes(b"".join(f"record {n:02}\r\n".encode() for n in range(22)))
    (root / "formfeed.txt").write_bytes(b"before-break\r\n\x0c\r\nafter-break\r\n")
    (root / "short.txt").write_bytes(b"second input file\r\n")
    listing = root / "listing"
    listing.mkdir()
    for index in range(30):
        (listing / f"file{index:02}.txt").touch()
    passed = []
    for scenario in SCENARIOS:
        name = scenario.name
        script = root / "probe.bat"
        script.write_bytes(("@echo off\r\n" + "\r\n".join(scenario.lines) + "\r\nexit /b 0\r\n").encode())
        args = [str(executable), "/D", "/E:ON", "/V:OFF", "/C", script.name] if use_reference else [str(executable), script.name]
        transcript = Transcript()
        started = time.monotonic()
        session = Console(args, root, dict(os.environ, TERM="xterm"), transcript.append)
        try:
            transcript.expect(scenario.prompt)
            session.send(scenario.key)
            if name == "timeout":
                # ConPTY can represent a digit redraw as a backspace and
                # a single character when the rest of the line is unchanged.
                transcript.expect_any(b"Waiting for 1 seconds", b"\x081")
                transcript.expect_any(b"Waiting for 0 seconds", b"\x080")
            transcript.expect(scenario.final)
            assert session.wait(8) == 0, name
            if name == "timeout":
                elapsed = time.monotonic() - started
                assert 0.75 <= elapsed <= 8, f"TIMEOUT duration: {elapsed:.3f}s"
            passed.append(name)
            print(f"PASS terminal.{name}", flush=True)
        finally:
            session.close()
    check_wide_dir(executable, use_reference, root)
    passed.append("dir-wide")
    print("PASS terminal.dir-wide", flush=True)
    return passed


def check_wide_dir(executable, use_reference, root):
    # Each 30-character name needs 33 cells. At 99 columns the third
    # name fits exactly. Redirected output always has room for two.
    listing = root / "wide"
    listing.mkdir()
    for index in range(12):
        (listing / f"f{index:02}{'x' * 27}").touch()

    def first_row(data):
        lines = CSI.sub(b"", CONSOLE_LINE.sub(b"\n", data)).splitlines()
        row = next(line for line in lines if b"f00" in line)
        return [int(n) for n in re.findall(rb"f(\d\d)x{27}", row)]

    for width, switch, expected in [
        (60, "w", [0]),
        (98, "w", [0, 1]),
        (99, "w", [0, 1, 2]),
        (200, "w", [0, 1, 2, 3, 4, 5]),
        (120, "d", [0, 5, 10]),
    ]:
        command = f"dir /{switch} /on wide\\f*"
        script = root / "wide.bat"
        script.write_bytes(f"@echo off\r\n{command} >out.txt\r\n{command}\r\n".encode())
        args = [str(executable), *(["/D", "/C"] if use_reference else []), script.name]
        transcript = Transcript()
        session = Console(args, root, dict(os.environ, TERM="xterm"), transcript.append, size=(24, width))
        try:
            assert session.wait(8) == 0, command
        finally:
            session.close()
        actual = first_row(transcript.data)
        assert actual == expected, (command, width, actual, expected)
        redirected = first_row((root / "out.txt").read_bytes())
        assert redirected == ([0, 7] if switch == "d" else [0, 1]), (command, width, redirected)
