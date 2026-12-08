"""SORT collation, ties, byte boundaries, and destination failure effects."""

from itertools import product

from .fixtures import utility

RECORDS = (
    b"03 alpha\r\n10 SAME\r\n02 same\r\n02 same\r\n01 Same\r\n"
    b" 8 Z\r\n09 9\r\n02 Alpha\r\n02 alpha\r\n--[A]\r\n"
)
PUNCTUATION = (
    b"space\r\nAlpha\r\na-lpha\r\na_lpha\r\nalpha\r\nALPHA\r\n\x82cho\r\n"
    b"\x90CHO\r\n10 two\r\n2 two\r\n 2 two\r\n-2 two\r\n2-two\r\n"
    b"2+two\r\n2.two\r\n2_two\r\n.\r\n!\r\n\t\r\n\r\n"
)


def cases():
    for column, reverse, unique, culture in product(
        (1, 4, 12), (False, True), (False, True), ("default", "c")
    ):
        flags = [f"/+{column}"]
        if reverse:
            flags.append("/R")
        if unique:
            flags.append("/UNIQUE")
        if culture == "c":
            flags.extend(("/L", "C"))
        yield utility(
            "sort",
            f"ties.col{column}-{'reverse' if reverse else 'forward'}-"
            f"{'unique' if unique else 'all'}-{culture}",
            *flags,
            "rows.dat",
            binary={"rows.dat": RECORDS},
        )
    for flags, label in (
        ((), "default"),
        (("/L", "C"), "c"),
        (("/UNIQUE",), "default-unique"),
        (("/L", "C", "/UNIQUE"), "c-unique"),
        (("/R", "/+2", "/UNIQUE"), "reverse-col2-unique"),
    ):
        yield utility("sort", f"collation.{label}", *flags, "rows.dat", binary={"rows.dat": PUNCTUATION})
    # The repeated long record forces three runs at 256 KiB. Case variants
    # in each run make the final representative depend on the merge.
    padding = (b"z" * 1000 + b"\r\n") * 221
    yield utility(
        "sort", "memory.unique-across-runs",
        "/M", "256", "/L", "C", "/UNIQUE", "/T", "temp", "/O", "result.dat", "rows.dat",
        binary={"rows.dat": b"000\r\nAlpha\r\nbETA\r\n" + padding
                + b"alpha\r\nBETA\r\n" + padding + b"ALPHA\r\nbeta\r\n"},
        directories=["temp"],
        watch=["result.dat", "temp"],
    )
    yield utility(
        "sort", "memory.unique-first-merge-key",
        "/M", "256", "/L", "C", "/R", "/UNIQUE", "/T", "temp", "/O", "result.dat", "rows.dat",
        binary={"rows.dat": b"~Zed\r\n" + padding + b"~zED\r\n" + padding + b"~zed\r\n"},
        directories=["temp"],
        watch=["result.dat", "temp"],
    )
    for length, ending, how in product((125, 126, 127, 128, 129), (b"\r\n", b""), ("file", "stdin")):
        records = b"first\r\n" + b"Z" * length + ending
        data = {"stdin": records} if how == "stdin" else {"binary": {"rows.dat": records}}
        arg = () if how == "stdin" else ("rows.dat",)
        yield utility(
            "sort",
            f"capacity.rec128-{length}-{'crlf' if ending else 'eof'}-{how}",
            "/REC",
            "128",
            *arg,
            **data,
        )
    for label, content in (
        ("lf-crlf", b"b\na\r\nb\r\n\nZ"),
        ("nul", b"A\x00X\r\nA\x00Y\r\nA\r\n"),
        ("ctrl-z", b"Z\x1a\r\nA\r\n"),
        ("utf8-bom", b"\xef\xbb\xbfZ\r\nA\r\n"),
        ("utf16le", b"\xff\xfe" + "z\r\na\r\n".encode("utf-16le")),
    ):
        yield utility(
            "sort",
            f"records.{label}",
            "/UNIQUE",
            "/O",
            "result.dat",
            "rows.dat",
            binary={"rows.dat": content, "result.dat": b"KEEP"},
            watch=["result.dat"],
        )
    for label, args in (
        ("success", ("/R", "/T", "temp", "rows.dat")),
        ("input-missing", ("missing.dat",)),
        ("records-too-long", ("/REC", "128", "long.dat")),
        ("temporary-dir-missing", ("/M", "160", "/T", "missing", "rows.dat")),
        ("invalid-column", ("/+0", "rows.dat")),
    ):
        yield utility(
            "sort",
            f"output.{label}",
            "/O",
            "result.dat",
            *args,
            binary={"rows.dat": RECORDS, "result.dat": b"KEEP", "long.dat": b"X" * 160 + b"\r\n"},
            directories=["temp"],
            watch=["result.dat", "temp"],
        )
