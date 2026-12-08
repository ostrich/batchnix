"""Deterministic FINDSTR probes grouped by the behavior under test."""

from base64 import b64encode
from itertools import product
import random


def encode(data):
    return b64encode(data).decode("ascii")


def case(name, *, files=None, stdin=None, **invocation):
    result = dict(id="findstr-torture." + name, suite="findstr", covers=["FINDSTR"],
                  raw_bytes=True, raw_stderr=True, **invocation)
    if files:
        result["files_base64"] = {path: encode(data) for path, data in files.items()}
    if stdin is not None:
        result["stdin_base64"] = encode(stdin)
    return result


def utility(name, *args, **inputs):
    return case(name, invocation="utility", direct=["findstr", *args], **inputs)


def batch(name, *script, **inputs):
    return case(name, invocation="batch", script=[*script, "exit /b %ERRORLEVEL%"], **inputs)


def anchoring():
    records = b"alpha\r\nALPHA\nXalpha\r\nalphaX\rx\r\nxALPHAX\n\r\nalpha"
    modes = {"contains": (), "begin": ("/B",), "end": ("/E",),
             "both": ("/B", "/E"), "whole": ("/X",)}
    for (name, flags), insensitive, invert in product(modes.items(), (False, True), (False, True)):
        options = (*flags, *(("/I",) if insensitive else ()), *(("/V",) if invert else ()))
        yield utility(f"anchors.{name}.{'ignore-case' if insensitive else 'case-sensitive'}."
                      f"{'invert' if invert else 'select'}", "/L", "/N", "/O", *options,
                      "/C:alpha", "input.dat", files={"input.dat": records})


def dialect():
    # Mix CR and LF because Windows handles anchors and record endings separately.
    records = (b"\r\nA\r\nZ\nabc\r\naabbc\r\nabcc\r\na-c\r\na+c\r\na.c\r\n"
               b"[a]\r\n]x\r\na^b\r\na$b\r\n a_B3 \r\n-a-\r\nxa\r\n"
               b"aaa\r\nxabyyc\r\na\x00b\r\n\x82\r\n\x90\r\n\xE1\r\n\xE4\r\nEND")
    patterns = {
        "backtrack-two-runs": b"^a*a*b*c$",
        "star-before-different-class": b"^[ab]*[bc]c$",
        "star-with-end-anchor": b"^a.*c$",
        "two-adjacent-negated-classes": b"^[^a][^b]*$",
        "word-edges-around-digits": rb"\<[a-z_]*[0-9]\>",
        "word-edge-after-punctuation": rb"\<a\>",
        "word-edge-before-symbol": rb"\<a\-",
        "word-edge-mid-pattern": rb"a\>[^a-z]",
        "broad-collation-range": b"^[Z-a]*$",
        "descending-range-in-class": b"^[z-a0-9]$",
        "leading-hyphen-in-class": b"^[-a]$",
        "trailing-hyphen-in-class": b"^[a-]$",
        "leading-close-bracket": b"^[]ax]$",
        "escaped-close-bracket": rb"^\][a-z]",
        "quoted-meta-literals": rb"^a[+.\-]c$",
        "escaped-anchors": rb"^a\^b$",
        "anchor-in-middle": b"^a$b$",
        "unsupported-operators-as-text": b"^a(+c|b)?$",
        "duplicate-star-with-valid-alternative": b"a**\r\n^abc$",
        "empty-class-with-valid-alternative": b"[]\r\n^abc$",
        "truncated-escape": b"abc\\",
        "truncated-class": b"[abc",
        "negated-oem-range": b"^[^\x82-\x90]$",
        "folded-oem-class": b"^[\x90\xE4]$",
        "folded-oem-literal": b"\x90",
        "zero-width-matches": rb"^$" + b"\r\n" + rb"\<\>",
    }
    for name, pattern in patterns.items():
        yield utility(f"dialect.{name}", "/I", "/N", "/O", "/R", "/G:patterns.txt",
                      "input.dat", files={"patterns.txt": pattern + b"\r\n", "input.dat": records})
    word_end_records = b"\n\r\nA\nA\r\n!\n!\r\nAA\r\nA"
    for name, pattern in (("word-end-alone", r"\>"), ("word-end-after-byte", r"a\>")):
        yield utility(f"dialect.{name}", "/I", "/N", "/O", "/R", "/C:" + pattern,
                      "input.dat", files={"input.dat": word_end_records})


def generated_patterns():
    # Small alphabets deliberately produce overlapping matches and near misses.
    fragments = (b"a", b"b", b".", b"[a-c]", b"[^b]", rb"\.", b"[A-Z]")
    for seed in (1729, 31415, 65537):
        rng = random.Random(seed)
        symbols = b"abcAZ_ .-!"
        lines = [bytes(rng.choice(symbols) for _ in range(rng.randrange(13))) for _ in range(48)]
        lines.extend((b"a", b"abc", b"AAA", b"a.a", b"bbbbc", b"caba", b"xA"))
        records = b"".join(line + (b"\n" if index % 7 == 0 else b"\r\n")
                           for index, line in enumerate(lines))
        records += b"last"
        for index in range(12):
            pattern = b"".join(rng.choice(fragments) + rng.choice((b"", b"", b"*"))
                               for _ in range(rng.randrange(1, 5)))
            if index % 3 == 0:
                pattern = b"^" + pattern
            if index % 4 == 0:
                pattern += b"$"
            options = (("/I",) if index % 2 == 0 else ()) + (("/V",) if index % 5 == 0 else ())
            yield utility(f"generated.seed-{seed}-{index:02}", "/R", "/N", "/O", *options,
                          "/G:patterns.txt", "input.dat",
                          files={"patterns.txt": pattern + b"\r\n", "input.dat": records})


def input_boundaries():
    for name, records in {
        "empty": b"",
        "single-byte": b"A",
        "two-byte": b"AB",
        "trailing-cr": b"AB\r",
        "mixed-endings": b"A\nAB\r\nAB\rAB\nAB",
        "embedded-nul": b"AB\x00AB\r\nAB\r\n",
        "control-z": b"AB\x1aAB\r\nAB\r\n",
        "utf8-bom": b"\xef\xbb\xbfAB\r\nAB\n",
        "utf16le-bom": b"\xff\xfe" + "AB\r\nAB".encode("utf-16le"),
        "utf16be-bom": b"\xfe\xff" + "AB\r\nAB".encode("utf-16be"),
    }.items():
        options = ("/I", "/N", "/O", "/R", "/C:AB$")
        yield utility(f"input.{name}.file", *options, "input.dat", files={"input.dat": records})
        yield utility(f"input.{name}.pipe", *options, stdin=records)
        if name in {"mixed-endings", "embedded-nul", "utf16le-bom"}:
            yield batch(f"input.{name}.redirect", 'findstr /i /n /o /r /c:"AB$" <input.dat',
                        files={"input.dat": records})
    for size in (4095, 4096, 8190, 8191, 8192, 8193, 16384, 32768, 65536):
        records = b"x" * (size - 2) + b"\r\nTAIL\r\nEND"
        options = ("/N", "/O", "/R", "/C:^TAIL$", "/C:^END$")
        yield utility(f"records.{size}.tail-file", *options, "input.dat", files={"input.dat": records})
        yield utility(f"records.{size}.tail-pipe", *options, stdin=records)
        if size in {8191, 8192, 8193}:
            yield batch(f"records.{size}.long-match", 'findstr /b /r /c:"^x.*" input.dat >match.bin',
                        files={"input.dat": records}, watch_sha256=["match.bin"])
            yield batch(f"records.{size}.long-match-pipe", 'findstr /b /r /c:"^x.*" >match.bin',
                        stdin=records, watch_sha256=["match.bin"])


def limits():
    for name, pattern, mode in (
        ("literal-510", b"a" * 510, "/L"), ("literal-511", b"a" * 511, "/L"),
        ("literal-512", b"a" * 512, "/L"), ("regex-253", b"a" * 252 + b"$", "/R"),
        ("regex-254", b"a" * 253 + b"$", "/R"), ("regex-255", b"a" * 254 + b"$", "/R"),
        ("regex-256", b"a" * 255 + b"$", "/R"),
        ("classes-14", b"[a]" * 14, "/R"), ("classes-15", b"[a]" * 15, "/R"),
        ("classes-16", b"[a]" * 16, "/R"),
        ("classes-17", b"[a]" * 17, "/R"),
    ):
        sample = pattern.removesuffix(b"$").replace(b"[a]", b"a") + b"\r\n"
        yield utility(f"limits.{name}.argument", mode, "/M", "/C:" + pattern.decode("ascii"),
                      "input.dat", files={"input.dat": sample})
        yield utility(f"limits.{name}.list", mode, "/M", "/G:patterns.txt", "input.dat",
                      files={"patterns.txt": pattern + b"\r\n", "input.dat": sample})


def sources_and_options():
    files = {
        "a.txt": b"old\r\nAlpha beta\r\nend\r\n",
        "b space.txt": b"beta\nAlpha\r\nA.B\r\n",
        "nested/z.txt": b"Alpha\r\nother\r\n",
        "nested/deep/c.txt": b"BETA\r\n",
        "other/mixed.txt": b"Alpha\x00\x01beta\r\n",
        "files.lst": b"b space.txt\r\n\r\nmissing.txt\r\n\"a.txt\"\r\na*.txt\r\na.txt\r\n"
                     b"nested\\z.txt\r\na.txt",
        "patterns.lst": b"\r\nAlpha beta\r\n^BETA$\r\nA.B\r\n",
        "empty.lst": b"",
        "blank.lst": b"\r\n\r\n",
        "utf8.lst": b"\xef\xbb\xbfAlpha\r\n",
        "utf16.lst": b"\xff\xfe" + "Alpha\r\n".encode("utf-16le"),
        "nul.lst": b"Alpha\x00BETA\r\nA.B\r\n",
    }
    sources = {
        "explicit-order-and-misses": ("/N", "/O", "/C:Alpha", "b space.txt", "missing.txt", "a.txt", "a.txt"),
        "file-list-missing-entries": ("/N", "/O", "/C:Alpha", "/F:files.lst", "nested\\z.txt"),
        "file-list-and-regex-list": ("/R", "/I", "/N", "/O", "/F:files.lst", "/G:patterns.lst"),
        "file-list-and-literal-list": ("/L", "/I", "/N", "/O", "/F:files.lst", "/G:patterns.lst"),
        "literal-plus-regex-list": ("/N", "/O", "/C:old", "/G:patterns.lst", "a.txt"),
        "regex-list-plus-literal": ("/N", "/O", "/G:patterns.lst", "/C:old", "a.txt"),
        "replace-both-lists": ("/F:missing.lst", "/G:missing.lst", "/F:files.lst", "/G:patterns.lst"),
        "empty-file-list": ("/C:Alpha", "/F:empty.lst"),
        "missing-file-list": ("/C:Alpha", "/F:missing.lst", "a.txt"),
        "missing-pattern-list": ("/C:Alpha", "/G:missing.lst", "a.txt"),
        "blank-pattern-list": ("/G:blank.lst", "a.txt"),
        "utf8-pattern-list": ("/G:utf8.lst", "a.txt"),
        "utf16-pattern-list": ("/G:utf16.lst", "a.txt"),
        "nul-in-pattern-list": ("/R", "/G:nul.lst", "a.txt", "b space.txt"),
        "recursive-wildcard": ("/S", "/N", "/O", "/I", "/C:Alpha", "*.txt"),
        "recursive-prefixed-wildcard": ("/S", "/N", "/O", "/I", "/C:beta", "nested\\*.txt"),
        "recursive-exact-name": ("/S", "/I", "/C:Alpha", "z.txt"),
        "filename-only-wins": ("/M", "/N", "/O", "/V", "/I", "/C:beta", "a.txt", "nested\\z.txt"),
        "bare-pattern-dialect": ("/N", "/O", "A.B", "b space.txt", "dialect.txt"),
        "bare-literal-mode": ("/L", "/N", "/O", "A.B", "b space.txt", "dialect.txt"),
        "literal-option-versus-bare": ("/N", "/O", "/C:A.B", "dialect.txt"),
    }
    options = {
        "combined-switch-token": ("/INO", "/C:Alpha", "a.txt"),
        "switch-after-pattern": ("Alpha", "/I", "/N", "a.txt"),
        "unknown-switch-before-pattern": ("/Z", "/C:Alpha", "a.txt"),
        "unknown-switch-after-pattern": ("/C:Alpha", "/Z", "a.txt"),
        "missing-c-operand": ("/C:", "a.txt"),
        "missing-f-operand": ("/F", "/C:Alpha"),
        "missing-g-operand": ("/G", "a.txt"),
        "conflicting-literal-then-regex": ("/L", "/R", "/C:Alpha", "a.txt"),
        "conflicting-regex-then-literal": ("/R", "/L", "/C:Alpha", "a.txt"),
        "directory-list": ("/D:nested;other", "/I", "/N", "/O", "/C:Alpha", "*.txt"),
        "directory-list-recursive": ("/S", "/D:nested;other", "/I", "/C:BETA", "*.txt"),
        "skip-binary-files": ("/P", "/S", "/I", "/C:Alpha", "*.txt"),
        "offline-short": ("/C:Alpha", "/OFF", "a.txt"),
        "offline-long": ("/C:Alpha", "/OFFLINE", "a.txt"),
        "color-with-redirected-output": ("/N", "/O", "/C:Alpha", "/A:0a", "a.txt"),
        "color-invalid": ("/A:xx", "/C:Alpha", "a.txt"),
        "quiet-unicode-warning": ("/G:utf16.lst", "/Q:u", "a.txt"),
    }
    for group, commands in (("sources", sources), ("options", options)):
        for name, args in commands.items():
            inputs = {**files, "dialect.txt": b"A.B\r\nAxB\r\nB.A\r\n"} if "dialect.txt" in args else files
            yield utility(f"{group}.{name}", *args, files=inputs)
    yield utility("sources.file-list-from-stdin", "/I", "/N", "/O", "/F:/", "/G:patterns.lst",
                  files=files, stdin=b"b space.txt\r\na.txt\r\n\x1a\r\nmissing.txt\r\n")
    yield utility("sources.pattern-list-from-stdin", "/I", "/R", "/G:/", "/F:files.lst",
                  files=files, stdin=b"\r\n^Alpha\r\n^BETA$\r\n\x1a\r\nend\r\n")
    yield utility("sources.both-lists-from-stdin", "/G:/", "/F:/",
                  files=files, stdin=b"Alpha\r\n\x1a\r\na.txt\r\n")
    yield utility("sources.filename-only-stdin", "/M", "/N", "/O", "/C:Alpha", stdin=b"Alpha\r\n")
    yield utility("options.skip-binary-permits-nul", "/P", "/C:Alpha", "input.dat",
                  files={"input.dat": b"Alpha\r\n\x00tail\r\n"})
    yield utility("options.skip-binary-rejects-late-control", "/P", "/C:Alpha",
                  stdin=b"Alpha\r\n" + b"x" * 8192 + b"\x01tail\r\n")
    yield batch("pipeline.type-and-findstr", 'type "b space.txt" | findstr /I /N /O /R /G:patterns.lst >rows.bin',
                files=files, watch=["rows.bin"])
    yield batch("pipeline.findstr-chain",
                'type "b space.txt" | findstr /I /N /O /C:Alpha /C:beta | findstr /V /C:beta >rows.bin',
                files=files, watch=["rows.bin"])
    yield batch("pipeline.for-f-output",
                'for /f "usebackq tokens=1,2,* delims=:" %%A in (`findstr /n /o /c:Alpha a.txt`) do '
                'echo [%%A][%%B][%%C]>rows.bin',
                files=files, watch=["rows.bin"])


def findstr_cases():
    yield from anchoring()
    yield from dialect()
    yield from generated_patterns()
    yield from input_boundaries()
    yield from limits()
    yield from sources_and_options()
