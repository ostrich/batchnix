"""Scenarios that force particular switches and input boundaries to interact."""

from .scenarios import MIDNIGHT, choose, scenario


def copy_cases(rng, index):
    # Keep at least two matches in each group. The overlap also exercises
    # returning to a file that a previous group already contributed.
    first, second = rng.choice((
        (r"src\a*.txt", r"src\b*.txt"),
        (r"src\b*.txt", r"src\*.txt"),
        (r"src\*.txt", r"src\a*.txt"),
    ))
    names = ("a.txt", "a space.txt", "b.txt", "b space.txt", "lead.dat")
    binary = {
        f"src/{name}": f"{name}\r\n".encode("ascii") + rng.choice((b"\x1atail", b"\x00tail"))
        for name in names
    }
    destinations = (r"out\result.dat", "out\\", r"out\*.bak", "NUL")
    destination = destinations[index % len(destinations)]
    binary.update({f"out/{name}": b"original" for name in
                   ("a.txt", "a.bak", "b.txt", "b.bak", "lead.dat", "lead.bak", "result.dat")})
    sources = rng.choice((
        [first, second],
        [r"src\lead.dat", first, second],
        [first, r"src\a.txt", second],
        [first, second, "NUL"],
    ))
    return scenario(
        "copy", [[rng.choice(("/Y", "/-Y"))]],
        [destination, *rng.choice(([], ["/A"], ["/B"]))],
        source_parts=[[name, *rng.choice(([], [], ["/A"], ["/B"]))] for name in sources],
        binary=binary, directories=["out"], watch=["src", "out"],
        stdin=rng.choice((b"", b"N\r\nN\r\nA\r\n", b"N\r\nY\r\nN\r\n", b"Y\r\n")),
    )


def xcopy_cases(rng, index):
    files = {
        "src/root.txt": "new root\r\n",
        "src/deep/a.txt": "new a\r\n",
        "src/deep/skip.tmp": "temporary\r\n",
        "src/deep/inner/b.txt": "new b\r\n",
        "src/other/side.txt": "other branch\r\n",
        "dst/root.txt": "old root\r\n",
        "paths.lst": rng.choice(("inner\\\r\n", "deep\\\r\n", "a.txt\r\n")),
        "names.lst": rng.choice((".tmp\r\n", "root.txt\r\n", "side.txt\r\n")),
    }
    blocker = ("dst/deep", "dst/deep/inner", None)[index % 3]
    if blocker:
        files[blocker] = "file at a directory path\r\n"
    else:
        files["dst/deep/a.txt"] = "old a\r\n"
        files["dst/deep/inner/b.txt"] = "old b\r\n"
    recurse = rng.choice(([["/S"]], [["/E"]], [["/T"], ["/E"]]))
    options = [["/Y"], ["/I"], *recurse, *choose(rng, "/U", "/L", "/C", "/F")]
    options += [[rng.choice(("/EXCLUDE:paths.lst", "/EXCLUDE:paths.lst+names.lst"))]]
    options += rng.choice(([], [["/D"]], [["/D:01-02-2024"]]))
    return scenario(
        "xcopy", options, [rng.choice((r"src\*.txt", r"src\*.*")), "dst\\"],
        files=files, directories=["src/deep/empty", "src/other/empty"],
        mtimes={name: MIDNIGHT + rng.choice((-86400, -2, 0, 1, 86400)) for name in files},
        readonly=[blocker] if blocker and rng.choice((False, True)) else [],
        watch=["dst", "src"],
    )


def fc_cases(rng, index):
    capacity = rng.randint(2, 10)
    boundary = capacity + rng.choice((-1, 0, 1))
    blanks = rng.choices(("", " ", "\t", " \t "), k=boundary)
    anchors = ["same", "SAME", "Tabbed\tend", "anchor"]
    family = index % 3
    if family == 0:
        left = [*blanks, *anchors]
        right = [*anchors, *blanks]
    elif family == 1:
        left = ["head", "changed left", *blanks, *anchors]
        right = ["head", "changed right", *anchors[:2], *blanks, *anchors[2:]]
    else:
        left = ["head", *anchors[:2], *blanks]
        right = ["head", *blanks, "extra", *anchors, "tail"]
    if rng.choice((False, True)):
        left, right = right, left

    unicode = index % 2 == 0
    binary = {}
    for name, rows in (("left/a.txt", left), ("right/a.txt", right)):
        text = "\r\n".join(rows) + rng.choice(("", "\r\n"))
        binary[name] = b"\xff\xfe" + text.encode("utf-16-le") if unicode else text.encode("ascii")
    options = [["/U" if unicode else "/L"], [f"/LB{capacity}"], [f"/{rng.randint(1, 4)}"]]
    options += choose(rng, "/A", "/C", "/N", "/T")
    if (index // 2) % 4 != 0:
        options.append(["/W"])
    return scenario(
        "fc", options, rng.choice((
            [r"left\a.txt", r"right\a.txt"],
            [r"left\?.txt", r"right\*.txt"],
        )), binary=binary,
    )


def sort_cases(rng, index):
    limit = rng.choice((128, 256))
    column = rng.choice((2, 4, 8, 12))
    keys = (b"ALPHA", b"alpha", b"same", b"SAME", b"-4.two", b"4+two")
    rows = [rng.choice(keys)[: rng.randint(0, column)] for _ in range(16)]
    # Include records on both sides of the selected column. A separate
    # family advances the long record to the /REC boundary.
    widths = (column - 1, column, column + 1, limit - 3 + index % 3)
    for width in widths:
        key = rng.choice(keys)
        rows.extend(row[:width].ljust(width, b"x") for row in (key, key.swapcase()))
    rng.shuffle(rows)
    data = b"\r\n".join(rows) + rng.choice((b"", b"\r\n"))
    options = [[f"/+{column}"], ["/REC", str(limit)], *choose(rng, "/R", "/UNIQUE")]
    if index % 2 == 0:
        options.append(["/L", "C"])
    binary = {"result.dat": b"existing"}
    fixture = {"binary": binary, "directories": ["runs"], "watch": ["result.dat", "runs"]}
    if rng.choice((False, True)):
        options += [["/T", "runs"], ["/O", "result.dat"]]
    if rng.choice((False, True)):
        binary["rows.dat"] = data
        operands = ["rows.dat"]
    else:
        fixture["stdin"] = data
        operands = []
    return scenario("sort", options, operands, **fixture)


def forfiles_cases(rng, index):
    root = "source tree"
    names = ("a.txt", "two space.txt", "a&b.txt", ".dot.txt", "plain",
             "nested/percent%bang!.txt", "nested/a.txt", "nested/multi.part.txt")
    files = {f"{root}/{name}": f"{name}\r\n" for name in names}
    directories = [f"{root}/nested/empty"]
    stamps = {
        path: MIDNIGHT + rng.choice((-1, -0.5, 0, 0.5, 1, 86399.5, 86400))
        for path in [*files, *directories, f"{root}/nested"]
    }
    options = [["/S"], ["/M", rng.choice(("*", "*.*", "?.txt", "*.txt", "nested"))]]
    options += [["/D", ("+" if index % 2 == 0 else "-") + "01/02/2024"]]
    substitutions = rng.choice((
        ("@isdir", "@fname", "@ext", "@relpath"),
        ("@fdate", "@ftime", "@fsize", "@file"),
        ("@isdir", "@path", "@relpath"),
    ))
    command = "cmd /d /v:off /c echo " + "0x20".join(substitutions)
    return scenario(
        "forfiles", options, ["/P", root, "/C", command],
        files=files, mtimes=stamps, directories=directories,
    )


def dir_cases(rng, index):
    paths = ("a.txt", "B.txt", "a.long.txt", "a.dat", "plain", ".dot", "a space.txt",
             "longer file name.txt", "deep/a.txt", "deep/b.dat", "deep/empty.dat")
    files = {f"tree/{path}": "x" * rng.choice((0, 1, 1, 8)) for path in paths}
    directories = ["tree/deep/empty", "tree/a dir", "tree/z.txt"]
    mtimes = {
        name: MIDNIGHT + rng.choice((0, 60, 3600, 86400))
        for name in [*files, *directories, "tree/deep"]
    }
    options = [[("/B", "/W", "/D", "/N")[index % 4]], *choose(rng, "/S", "/L")]
    options += [[rng.choice(("/A", "/A:-D", "/A:D", "/A:R", "/A:-R"))]]
    options += [[rng.choice(("/O:GEN", "/O:-SGN", "/O:DN", "/O:-EN", "/O:GN"))]]
    return scenario(
        "dir", options, [rng.choice((r"tree\*", r"tree\*.txt", r"tree\a*.*", r"tree\deep\*"))],
        env={"DIRCMD": rng.choice(("", "/O:-N", "/S /O:GEN", "/A:-D", "/T:W"))},
        files=files, mtimes=mtimes, readonly=rng.sample(list(files), rng.randint(1, 4)),
        directories=directories, comparison="dir-listing",
    )


INTERACTION_GENERATORS = {
    "copy": copy_cases,
    "xcopy": xcopy_cases,
    "fc": fc_cases,
    "sort": sort_cases,
    "forfiles": forfiles_cases,
    "dir": dir_cases,
}
