"""COMP display modes, streamed comparisons, DOS pairing and stdin prompts."""

from .fixtures import batch, utility


def cases():
    def comp(name, *arguments, **fields):
        return utility("comp", name, *arguments, **fields)

    # Place mismatches on both sides of the standard read-buffer boundary.
    # The mixed line endings also check the line counter across refills.
    for offset in (0, 8191, 8192, 8193, 65536):
        prefix = (b"a\r\nb\n" * (offset // 5 + 1))[:offset]
        for mode in ("/D", "/L"):
            yield comp(f"buffer.{mode[1:].lower()}-{offset}",
                       "a", "b", mode, "/M",
                       binary={"a": prefix + b"\x00\xff", "b": prefix + b"\x03\x85"})
    basic = {"a.txt": b"A\r\nb\r\nc\r\n", "b.txt": b"a\r\nB\r\nD\r\n",
             "short.txt": b"A\r\n", "lf.txt": b"A\nb\nc\n", "empty.txt": b""}
    for name, right, flags in (
        ("same", "a.txt", ()), ("hex", "b.txt", ()), ("ascii", "b.txt", ("/A",)),
        ("case", "b.txt", ("/C",)), ("size", "short.txt", ()), ("empty", "empty.txt", ()),
        ("zero", "short.txt", ("/N=0",)), ("prefix", "short.txt", ("/N=1",)),
        ("short-prefix", "short.txt", ("/N=2",)), ("lf", "lf.txt", ("/N=2",)),
        ("short-lf", "lf.txt", ("/N=3",)), ("negative", "b.txt", ("/N=-1",)),
        ("invalid", "b.txt", ("/N:1",)), ("invalid-option", "b.txt", ("/WAT",)),
        ("extra-operand", "b.txt", ("a.txt",)), ("missing", "missing.txt", ()),
        ("offline", "a.txt", ("/OFF",)), ("offline-long", "a.txt", ("/OFFLINE",)),
    ):
        yield comp(f"compare.{name}", "a.txt", right, *flags, "/M", binary=basic)
    yield comp("compare.ten-differences", "a", "b", "/M",
               binary={"a": b"A" * 128, "b": b"B" * 128})
    non_ascii = {"a": b"\x00\xff\x80\x81", "b": b"\x03\x85\xa0\xa1"}
    yield comp("compare.oem-character", "a", "b", "/A", "/M",
               binary=non_ascii, console_output_page=437)
    yield comp("compare.utf8-console-character", "a", "b", "/A", "/M",
               binary=non_ascii, console_output_page=65001, requires_windows=True)
    yield comp("compare.ansi-console-character", "a", "b", "/A", "/M",
               binary=non_ascii, console_output_page=1252, requires_windows=True)
    yield comp("compare.empty-pair", "a", "b", "/N=3", "/M",
               binary={"a": b"", "b": b""})

    files = {"left/a.txt": "one", "left/b.txt": "two", "right/a.txt": "one",
             "first/x1.dat": "same", "second/y1.dat": "same"}
    for name, left, right in (
        ("directories", "left", "right"),
        ("wild", r"left\?.txt", r"right\*.txt"),
        ("single", r"left\*.txt", r"right\a.txt"),
        ("second-directory", r"left\a.txt", "right"),
        ("missing-left", r"left\*.bin", "right"),
        ("stem", r"first\x*.dat", r"second\y*.dat"),
        ("expansion-error", r"first\x*.dat", r"second\mask?.dat"),
    ):
        yield comp(f"pairing.{name}", left, right, "/M", files=files)

    for name, left, right in (
        ("left-literal", "data.txt", "Data.txt"),
        ("right-literal", "Data.txt", "data.txt"),
        ("parent", r"group\Data.txt", r"Group\data.txt"),
        ("directory", "group", "Group"),
        ("wildcard-parent", r"group\*.txt", r"Group\*.txt"),
    ):
        yield comp(f"case-path.{name}", left, right, "/M",
                   files={"Data.txt": "same", "Group/Data.txt": "same"})

    for name, args, stdin in (
        ("missing-operands", (), b"a.txt\r\na.txt\r\n/M\r\n"),
        ("single-operand", ("a.txt",), b"a.txt\r\n/M\r\n"),
        ("only-operands", ("/M",), b"a.txt\r\na.txt\r\n"),
        ("retry", ("a.txt", "a.txt"), b"y\r\na.txt\r\nb.txt\r\n\r\nn\r\n"),
        ("retry-answer", ("a.txt", "a.txt"), b"\r\nmaybe\r\nno\r\n"),
        ("eof", ("a.txt", "a.txt"), b""),
        ("eof-no-operands", (), b""),
        ("retain-difference", ("a.txt", "b.txt"), b"n\r\n"),
        ("blank-filename", (), b"a.txt\r\n\r\n/M\r\n"),
        ("invalid-switch", (), b"a.txt\r\na.txt\r\n/WAT\r\n/M\r\n"),
        ("retry-invalid-length", (), b"a.txt\r\nb.txt\r\n/NOT\r\n/M\r\n"),
    ):
        yield comp(f"prompt.{name}", *args, stdin=stdin, binary=basic)
    yield comp("help", "/?")
    yield comp("help-with-operands", "a.txt", "b.txt", "/M", "/?", binary=basic)


    case = batch("comp", "compare.offline-attributes", "attrib +O b", covers=["ATTRIB", "COMP"],
                 files={"a": "same", "b": "same"})
    case["script"][1:] = [
        "comp a b /M", "echo right=%errorlevel%",
        "comp b a /M", "echo left=%errorlevel%",
        "comp a b /M /OFF", "echo included-right=%errorlevel%",
        "comp b a /M /OFFLINE", "exit /b %errorlevel%",
    ]
    yield case
