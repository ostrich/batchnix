"""FC resynchronization, matching modes, wildcard pairing, and binary boundaries."""

from itertools import product

from .fixtures import utility


def cases():
    for buffer, run, order in product((3, 5, 9), (1, 2, 3), ("insert", "delete", "ambiguous")):
        prefix = ["begin", "header"]
        common = ["same", "same", "anchor", "same", "tail"]
        left = prefix + common
        mismatch = [f"extra {number:02}" for number in range(buffer - 1)]
        right = prefix + mismatch + common
        if order == "delete":
            left, right = right, left
        elif order == "ambiguous":
            right = prefix + ["SAME", "bad"] + common[:2] + ["off by one"] + common
        flags = ("/A", "/N") if order == "ambiguous" else ("/N",)
        yield utility(
            "fc",
            f"resync.{order}-lb{buffer}-run{run}",
            "/L",
            f"/LB{buffer}",
            f"/{run}",
            *flags,
            "a.txt",
            "b.txt",
            files={"a.txt": "\r\n".join(left) + "\r\n", "b.txt": "\r\n".join(right) + "\r\n"},
        )
    short = "head\r\nsame\r\nSAME\r\n"
    long = "head\r\n" + "extra\r\n" * 4 + "same\r\n" + "changed\r\n" * 7
    for side, left, right in (("left", short, long), ("right", long, short)):
        yield utility(
            "fc", f"resync.repeated-line-short-{side}",
            "/C", "/N", "/LB7", "/1", "a.txt", "b.txt",
            files={"a.txt": left, "b.txt": right},
        )
    for flags in ((), ("/C",), ("/W",), ("/T",), ("/C", "/W"), ("/A", "/N", "/T"), ("/N", "/W", "/T")):
        suffix = "-".join(flag[1:].lower() for flag in flags) or "plain"
        yield utility(
            "fc",
            f"text.{suffix}",
            "/L",
            *flags,
            "left.txt",
            "right.txt",
            binary={
                "left.txt": b"lead\t\r\nMixed Case\r\nend\nfinish",
                "right.txt": b"lead    \nMIXED  CASE\r\nend\r\nfinish\r\n",
            },
        )
        yield utility(
            "fc",
            f"utf16.{suffix}",
            "/U",
            *flags,
            "left.txt",
            "right.txt",
            binary={
                "left.txt": b"\xff\xfe" + "Écho\t\r\nend\r\n".encode("utf-16le"),
                "right.txt": b"\xff\xfe" + "écho  \nend\r\n".encode("utf-16le"),
            },
        )
    for label, flags in (("plain", ()), ("ignore-whitespace", ("/W",))):
        yield utility(
            "fc", f"text.blank-file-{label}",
            "/L", *flags, "a.txt", "b.txt",
            binary={"a.txt": b"", "b.txt": b"\r\n \t\r\n"},
        )
    for mode, label in (("/L", "text"), ("/U", "utf16")):
        lines = {
            "a.txt": "head\r\n\r\nleft\r\n \t\r\nsame\r\nnext\r\n",
            "b.txt": "head\r\nright\r\nsame\r\n\r\nnext\r\n",
        }
        yield utility(
            "fc", f"{label}.numbered-whitespace-resync",
            mode, "/W", "/N", "/LB4", "a.txt", "b.txt",
            binary={name: b"\xff\xfe" + text.encode("utf-16-le") if mode == "/U"
                    else text.encode("ascii") for name, text in lines.items()},
        )
    yield utility(
        "fc", "resync.whitespace-read-budget",
        "/L", "/W", "/N", "/LB3", "/1", "a.txt", "b.txt",
        binary={"a.txt": b"\r\n" * 3 + b"left\r\n",
                "b.txt": b"\r\n" * 3 + b"right\r\n"},
    )
    for index in (0, 65535, 65536, 65537):
        left = b"A" * index + b"\x00\x1a\xfftail"
        yield utility(
            "fc",
            f"binary.difference-{index}",
            "/B",
            "left.dat",
            "right.dat",
            binary={"left.dat": left, "right.dat": left[:index] + b"\x1a" + left[index + 1 : -1]},
        )
    files = {
        "left/a.txt": "A\r\n",
        "left/b.txt": "B\r\n",
        "left/x.txt": "X\r\n",
        "right/a.txt": "A\r\n",
        "right/b.txt": "different\r\n",
        "right/z.txt": "Z\r\n",
        "right/a.dat": "A\r\n",
    }
    for label, left, right in (
        ("both-wildcards", r"left\*.txt", r"right\*.txt"),
        ("extension-pairing", r"left\*.txt", r"right\*.dat"),
        ("left-only-wildcard", r"left\*.txt", r"right\a.txt"),
        ("right-only-wildcard", r"left\a.txt", r"right\*.txt"),
        ("partial-mask", r"left\?.txt", r"right\?.txt"),
        ("missing-first", r"left\absent.txt", r"right\*.txt"),
    ):
        yield utility("fc", f"pairing.{label}", "/L", "/N", left, right, files=files)
