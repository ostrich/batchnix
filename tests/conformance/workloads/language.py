"""Generate small batch programs. Only closed choices reach either shell."""

from dataclasses import dataclass, replace
from itertools import combinations
import random

FORMAT = "batch-language-v1"
PROFILES = {"quick": 120, "standard": 3000, "extended": 12000}
SIZE = 100_000
FAMILIES = ("expansion", "scope", "for-f", "call", "chain", "redirect", "pipe",
            "escape", "if", "echo", "for-echo", "loop")


@dataclass(frozen=True)
class Program:
    name: str
    setup: tuple
    body: str
    subroutine: str = ""

    def line(self):
        # Only inspect our own variables. Save ERRORLEVEL before SET changes it.
        lines = [*self.setup, self.body, "@echo off", '@set "BN_STATUS=%errorlevel%"',
                 "@set BN_>state.txt", "@exit /b %BN_STATUS%"]
        if self.subroutine:
            lines.extend([":work", self.subroutine])
        return "\r\n".join(lines)

    def reductions(self):
        # Never slice a block, drop a required label or create a new jump.
        # Test every proper subset of setup statements, shortest first.
        for length in range(len(self.setup)):
            for subset in combinations(self.setup, length):
                yield replace(self, setup=subset)


def program(name, pick):
    value = pick(("aBc", "two words", "a,b,c", "a=b", "one.two", "x_y", "1234", "a^b", "a!b"))
    other = pick(("red", "blue", "two words", "1234", "A,B"))
    initial = f'set "BN_X={value}"'
    update = f'set "BN_X={other}"'
    mode = pick(("setlocal EnableDelayedExpansion", "setlocal DisableDelayedExpansion"))
    expression = pick(("%BN_X%", "!BN_X!", "%BN_X:~1,2%", "!BN_X:~-2!", "!BN_X:b=X!", "%BN_X:~0,-1%"))
    status = pick((0, 1, 3, 7))
    op = pick((" & ", "&&", " || ", "&"))
    condition = pick(('if "a"=="a"', "if 3 GTR 4", "if not defined BN_MISSING",
                      "if /i a==A", "if defined BN_X"))
    if name == "expansion":
        action = pick(("echo", "call echo"))
        return Program(name, (initial, mode), f'({update} & {action} [{expression}][%%BN_X%%][!BN_X!])')
    if name == "scope":
        # SETLOCAL and its matching ENDLOCAL are always kept together.
        return Program(name, (initial, mode),
                       f'setlocal\r\n{update}\r\nendlocal & set "BN_Y={expression}" & echo [{expression}]')
    if name == "for-f":
        options = pick(("tokens=1,2", "tokens=2,*", "tokens=1,*", "tokens=1-2,*", "tokens=2,3"))
        delim = pick((",", ",;", " ,"))
        row = pick(("a,,b,c,d", " a, b, c", "alpha;beta,z,9", "1,2", ",,one,,two,,", ";skip,x,y"))
        return Program(name, (initial, mode),
                       f'for /f "{options} delims={delim}" %%i in ("{row}") do echo [%%i][%%j][%%k][{expression}]')
    if name == "call":
        ret = pick((f"exit /b {status}", "goto :eof"))
        action = pick(("shift", "shift /1", "shift /2", "setlocal"))
        return Program(name, (initial, mode),
                       f'call :work "{other}" Z 3{op}echo follow\r\necho code=%errorlevel%',
                       f'{action}\r\necho [%1][%~2][%*][{expression}]\r\n{ret}')
    if name == "chain":
        return Program(name, (initial, mode),
                       f'cmd /d /c exit {status}{op}echo A{pick(("&&", "||", "&"))}echo B{op}echo C\r\n'
                       f'echo [{expression}][%errorlevel%]')
    if name == "redirect":
        redir = pick((">out.txt 2>&1", "2>&1 >out.txt", "3>out.txt 1>&3", "1>out.txt 2>err.txt"))
        return Program(name, (initial, mode),
                       f'(echo [{expression}] & echo {other} 1>&2) {redir}\r\necho tail>>out.txt')
    if name == "pipe":
        left = pick((f"echo [{expression}]", f"(echo [{expression}] & echo {other})",
                     f'(set "BN_X={other}" & echo !BN_X!)'))
        return Program(name, (initial, mode), f'{left} | find /v "missing" >out.txt\r\necho [%BN_X%][%errorlevel%]')
    if name == "escape":
        literal = pick(("a^^b", "left^&right", "^!BN_X^!", "a^^^^b", '"x^&y"', '"a^^b"', "^^!BN_X!"))
        return Program(name, (initial, mode), f'{pick(("echo", "call echo"))} [{literal}][{expression}]')
    if name == "if":
        return Program(name, (initial, mode),
                       f'{condition} ({update} & if defined BN_X (echo [{expression}]) else (echo inner)) else (echo outer)')
    if name == "loop":
        return Program(name, (initial, mode),
                       f'for %%i in (1 2) do ({update} & set "BN_Y=%%i" & echo [%%i][{expression}][!BN_Y!])')
    # PROMPT is fixed even during reduction so the working directory is never printed.
    pair = f'echo {other}{pick((op, chr(13) + chr(10)))}echo {value}'
    if name == "echo":
        body = pick((f'({pair})', f'{condition} ({pair}) else (echo other)',
                     f'(echo before & ({pair}))', f'{condition} echo {value}', pair))
    else:
        body = pick((f'echo [%%i][{value}]', f'(echo %%i & echo {other})',
                     f'(\r\n echo %%i\r\n if %%i==b echo {other}\r\n)'))
        body = f'for %%i in (a b) do {body}'
    return Program(name, (mode,), 'prompt $G\r\necho on\r\n' + body)


def generate(seed, start, count):
    if start < 0 or count <= 0 or start + count > SIZE:
        raise ValueError("Invalid program range")
    for index in range(start, start + count):
        rng = random.Random(f"{seed}:{index}")
        yield index, program(FAMILIES[index % len(FAMILIES)], rng.choice)


def normalize(line, result):
    # The grammar creates only ordinary text files. Compare exact bytes,
    # ignoring platform-specific defaults for the DOS archive attribute.
    files = {path: entry.get("bytes") for path, entry in result.pop("tree").items()}
    state = files.pop("state.txt", None)
    result["environment"] = sorted(bytes.fromhex(state).decode("ascii").splitlines()) if state else None
    result["files"] = files
    return result
