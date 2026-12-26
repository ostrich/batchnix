"""Compare raw CMD command strings with Windows, including nested parsers.

Run with py -3 tests/quoting.py on Windows to capture a reference. On any
host, pass the Batchnix executable and the saved JSON file to compare.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

CASES = [
    ('/c', '"echo hello"'), ('/s /c', '"echo hello"'),
    ('/c', 'cmd /d /c "echo hello"'), ('/c', 'cmd /s /c "echo hello"'),
    ('/c', 'cmd /c echo "hello world"'),
    ('/c', '""two words.cmd" "one two""'),
    ('/c', 'cmd /c ""two words.cmd" "one two""'),
    ('/c', 'call "two words.cmd" "a b"'),
    ('/c', 'call echo "a^b"'), ('/c', 'call echo "a^^b"'),
    ('/c', 'call echo a^^b'), ('/c', 'call echo a^^^^b'),
    ('/c', 'call echo ^"ab cd^"'),
    ('/c', 'call echo ok>out.txt'), ('/c', 'echo "a&b"'),
    ('/c', 'start "" /b /wait cmd /d /c "echo child"'),
    ('/c', 'test.cmd'), ('/c', 'echo-block.cmd'),
    ('/q /c', 'quiet.cmd'), ('/c', 'cmd /q /c quiet.cmd'),
]


def capture(binary):
    results = {}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / 'two words.cmd').write_bytes(b'@echo [%1] [%~1]\r\n')
        (root / 'test.cmd').write_bytes(
            b'@echo off\r\nset "v=abc"\r\ncall echo %%v%%\r\n'
            b'call :show "x y"\r\nexit /b\r\n:show\r\necho [%1] [%~1]\r\n')
        (root / 'quiet.cmd').write_bytes(
            b'@prompt $G\r\necho\r\necho on\r\necho\r\necho hello\r\n'
            b'for %%i in (a b) do echo %%i\r\n')
        (root / 'echo-block.cmd').write_bytes(
            b'@prompt $G\r\n(echo one)\r\n(echo one & echo two)\r\n'
            b'(\r\n echo one\r\n  echo two\r\n)\r\n'
            b'if 1==1 (\r\n echo one\r\n echo two\r\n) else ( echo three )\r\n'
            b'(echo a&&echo b)\r\nif 1==1 (echo one)\r\n'
            b'(if 1==1 (echo a & echo b) else (echo c))\r\n'
            b'echo abc>out.txt 2>&1\r\necho ^& done\r\n'
            b'for %%i in (a\r\nb c) do echo [%%i]\r\n'
            b'for %%i in ("a b" c,d;e=f) do echo %%i\r\n'
            b'for /l %%i in (1,1,2) do (echo %%i & echo hi)\r\n'
            b'for %%i in (one two) do @echo %%i\r\n')
        for switches, command in CASES:
            output = root / 'out.txt'
            output.unlink(missing_ok=True)
            # Give cmd.exe the exact text, bypassing Python's argv quoting.
            args = ([binary, '/d', *switches.split(), command] if binary else
                    f'cmd.exe /d {switches} {command}')
            p = subprocess.run(args, cwd=root, input=b'', capture_output=True, timeout=10)
            results[switches + ' ' + command] = [
                p.returncode, p.stdout.decode('ascii').replace('\r\n', '\n'),
                p.stderr.decode('ascii').replace('\r\n', '\n'),
                output.read_text() if output.exists() else None]
    return results


if __name__ == '__main__':
    if len(sys.argv) == 1 and os.name == 'nt':
        print(json.dumps(capture(None), indent=2))
    elif len(sys.argv) == 3:
        actual = capture(str(Path(sys.argv[1]).resolve()))
        expected = json.loads(Path(sys.argv[2]).read_text(encoding='utf-8-sig'))
        for case in actual.keys() | expected.keys():
            if actual.get(case) != expected.get(case):
                print(case, 'expected', expected.get(case), 'got', actual.get(case))
        sys.exit(actual != expected)
    else:
        sys.exit('usage: quoting.py BINARY REFERENCE.json (no arguments on Windows)')
