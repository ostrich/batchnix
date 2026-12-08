"""Generate runnable command scenarios with independently removable switches."""

import base64
import random

from workloads.utility_suites.fixtures import batch, utility

from .extended import EXTENDED_GENERATORS
from .interactions import INTERACTION_GENERATORS
from .scenarios import MIDNIGHT, choose, scenario


def batch_token(value):
    if value and not any(ch.isspace() or ch in "&|<>()^%" for ch in value):
        return value
    return f'"{value}"'


BATCH_COMMANDS = {"copy", "xcopy", "dir", "move", "ren", "del", "rd", "start", "more"}


def build_case(spec, identifier):
    command = spec["command"]
    options = [argument for group in spec["options"] for argument in group]
    operands = spec["operands"]
    fixture = spec["fixture"].copy()
    if command in BATCH_COMMANDS:
        before = fixture.pop("before", [])
        redirect_input = fixture.pop("redirect_input", None)
        arguments = [batch_token(value) for value in [*options, *operands]]
        if command == "copy":
            source = "+".join(
                " ".join(batch_token(value) for value in part) for part in spec["source_parts"]
            )
            arguments.insert(len(options), source)
        if command == "start":
            # Keep every generated child attached and bounded, including reduction trials.
            arguments[:0] = ["/B", "/WAIT", f'"{fixture.pop("start_title")}"']
        line = " ".join([command, *arguments])
        if redirect_input:
            line += f" < {batch_token(redirect_input)}"
        case = batch(command, identifier, line, **fixture)
        case["script"][:0] = before
        if "terminal_keys" in fixture:
            case["script"][-1:] = [
                'set "_BN_MORE_STATUS=%errorlevel%"',
                "echo BN_PAGER_DONE",
                "exit /b %_BN_MORE_STATUS%",
            ]
    else:
        case = utility(command, identifier, *options, *operands, **fixture)
    case["id"] = identifier
    case.pop("suite")  # Discovery manages results separately from frozen suite snapshots.
    return case


def copy_cases(rng, _profile):
    files = {
        "src/a.txt": b"A\r\n\x1atail",
        "src/b.txt": b"B\x00\r\n",
        "src/space name.txt": b"C\n",
        "src/plain": b"D\r\n",
        "out/a.txt": b"old A",
        "out/fixed.dat": b"old destination",
    }
    sources = rng.sample(
        [r"src\a.txt", r"src\b.txt", r"src\space name.txt", r"src\*.txt", r"src\missing.txt", "NUL"],
        rng.randint(1, 3),
    )
    parts = [[name, *rng.choice(([], ["/A"], ["/B"]))] for name in sources]
    destination = rng.choice([r"out\fixed.dat", r"out\*.bak", "out\\", "NUL"])
    return scenario(
        "copy",
        choose(rng, rng.choice(("/Y", "/-Y"))),
        [destination, *rng.choice(([], ["/A"], ["/B"]))],
        source_parts=parts,
        binary={name: data for name, data in files.items() if rng.random() < 0.85},
        env={"COPYCMD": rng.choice(("", "/Y", "/-Y"))},
        stdin=rng.choice((b"", b"N\r\nA\r\n", b"Y\r\nN\r\n")),
        directories=["src", "out"],
        watch=["src", "out"],
    )


def xcopy_cases(rng, _profile):
    paths = ("a.txt", "b.txt", "deep/a.txt", "deep/b.tmp", "deep/inner/c.txt")
    files = {f"src/{path}": f"new {path}\r\n" for path in paths if rng.random() < 0.85}
    files.update({f"dst/{path}": f"old {path}\r\n" for path in paths if rng.random() < 0.45})
    if not any(path.startswith("dst/deep/") for path in files) and rng.random() < 0.4:
        files["dst/deep"] = "blocking file\r\n"
    files["exclude.lst"] = rng.choice((".tmp\r\n", "inner\\\r\n", "b.txt\r\n"))
    dates = {
        path: MIDNIGHT + rng.choice((-86400, -2, 0, 1, 86400))
        for path in files
        if path.startswith(("src/", "dst/"))
    }
    options = [["/Y"], ["/I"], *choose(rng, "/U", "/L", "/F", "/C", "/EXCLUDE:exclude.lst")]
    options += rng.choice(([], [["/S"]], [["/E"]], [["/T"], ["/E"]]))
    options += rng.choice(([], [["/D"]], [["/D:01-02-2024"]], [["/D"], ["/D:01-02-2024"]]))
    return scenario(
        "xcopy",
        options,
        [rng.choice((r"src\*", r"src\*.txt")), "dst\\"],
        files=files,
        mtimes=dates,
        directories=["src/empty", "dst"],
        watch=["dst", "src"],
    )


def fc_cases(rng, _profile):
    options = choose(rng, "/A", "/C", "/N", "/T", "/W")
    options += [[f"/LB{rng.randint(2, 12)}"], [f"/{rng.randint(1, 5)}"], ["/L"]]
    rows = [
        rng.choice(("same", "anchor", "Space  here", "Tabbed\tend", "SAME"))
        for _ in range(rng.randint(3, 22))
    ]
    files = {}
    for name in ("a", "b", "c"):
        first = rows.copy()
        second = first.copy()
        for _ in range(rng.randint(0, 4)):
            index = rng.randrange(len(second) + 1)
            second[index : index + rng.randrange(3)] = rng.choices(
                ("same", "extra", "SAME", "anchor"),
                k=rng.randrange(4),
            )
        if rng.random() < 0.9:
            files[f"left/{name}.txt"] = "\r\n".join(first) + "\r\n"
        if rng.random() < 0.75:
            files[f"right/{name}.txt"] = "\r\n".join(second) + "\r\n"
    return scenario(
        "fc",
        options,
        [
            rng.choice((r"left\a.txt", r"left\*.txt", r"left\?.txt")),
            rng.choice((r"right\a.txt", r"right\*.txt", r"right\?.txt")),
        ],
        files=files,
        directories=["left", "right"],
    )


def sort_cases(rng, profile):
    options = choose(rng, "/R", "/UNIQUE")
    options += rng.choice(([], [["/L", "C"]]))
    options += rng.choice(([], [[f"/+{rng.choice((1, 2, 4, 8, 12, 25))}"]]))
    if profile == "sort-memory":
        options += [["/M", str(rng.choice((256, 512, 1024)))], ["/T", "runs"], ["/O", "out.dat"]]
        alphabet = (b"Same", b"same", b"SAME", b"z", b"a-b", b"a_b")
        rows = [
            f"{index % 997:04}|".encode() + rng.choice(alphabet) + b"x" * 85
            for index in range(rng.randint(1600, 7600))
        ]
        rng.shuffle(rows)
    else:
        options += rng.choice(([], [["/REC", str(rng.choice((128, 256)))]]))
        options += rng.choice(([], [["/T", "runs"], ["/O", "out.dat"]]))
        alphabet = (b"", b"Alpha", b"ALPHA", b"alpha", b"-4 two", b"4.two", b"4+two", b"\x82cho")
        rows = [
            rng.choice(alphabet) + b"x" * rng.choice((0, 1, 3, 121, 126))
            for _ in range(rng.randint(2, 55))
        ]
    data = b"\r\n".join(rows) + rng.choice((b"", b"\r\n"))
    fixture = {"binary": {"out.dat": b"keep"}, "directories": ["runs"], "watch": ["out.dat", "runs"]}
    if profile == "sort-memory":
        fixture.update(watch=["runs"], watch_sha256=["out.dat"])
    if profile == "sort-memory" or rng.choice((False, True)):
        fixture["binary"]["rows.dat"] = data
        operands = ["rows.dat"]
    else:
        fixture["stdin"] = data
        operands = []
    return scenario("sort", options, operands, **fixture)


def forfiles_cases(rng, _profile):
    files = {
        f"src/{path}": "abc\r\n"
        for path in (
            "old.txt",
            "q & caret^.txt",
            "percent%bang!.txt",
            "readme",
            ".dot",
            "multi.part.txt",
            "nested/one space.txt",
            "nested/leaf.dat",
            "nested/q.txt",
        )
        if rng.random() < 0.8
    }
    mtimes = {
        path: MIDNIGHT + rng.choice((-86400, -2, -1.5, 0, 43200, 86398, 86398.5, 86400))
        for path in files
    }
    mtimes.update({"src/nested": MIDNIGHT, "src/nested/empty": MIDNIGHT + 43200})
    options = choose(rng, "/S") + [["/M", rng.choice(("*", "*.*", "*.txt", "?.txt", "*.dat"))]]
    options += rng.choice(([], [["/D", "+01/02/2024"]], [["/D", "-01/02/2024"]]))
    command = "cmd /d /v:off /c echo " + " ".join(
        rng.sample(
            ["@file", "@fname", "@ext", "@relpath", "@isdir", "@fsize", "@fdate", "@ftime", "@path"],
            rng.randint(1, 4),
        )
    )
    return scenario(
        "forfiles",
        options,
        ["/P", "src", "/C", command],
        files=files,
        mtimes=mtimes,
        directories=["src/nested/empty"],
    )


def dir_cases(rng, _profile):
    paths = ("a.txt", "ALPHA.dat", ".dot", "x.tar.gz", "plain", "two spaces.txt", "d/y.txt")
    files = {f"tree/{path}": "x" * rng.choice((0, 1, 3, 8)) for path in paths if rng.random() < 0.85}
    directories = ["tree/d", "tree/empty"]
    mtimes = {name: MIDNIGHT + rng.choice((0, 86400, 172800)) for name in [*files, *directories]}
    readonly = rng.sample(list(files), min(len(files), rng.randint(0, 2)))
    options = [["/B"], *choose(rng, "/S", "/L")]
    options += [[rng.choice(("/A", "/A:-D", "/A:D", "/A:R", "/A:-H", "/A:H"))]]
    options += [[rng.choice(("/O:N", "/O:-N", "/O:GN", "/O:SN", "/O:EN", "/O:DN"))]]
    return scenario(
        "dir",
        options,
        [rng.choice((r"tree\*", r"tree\*.", r"tree\*.*", r"tree\?.*", r"tree\*.txt"))],
        env={"DIRCMD": rng.choice(("", "/B", "/S /B /O:N", "/O:-N", "/A:D"))},
        files=files,
        mtimes=mtimes,
        readonly=readonly,
        directories=directories,
        comparison="dir-listing",
    )


def robocopy_cases(rng, _profile):
    paths = ("a.txt", "b.txt", "notes", "deep/a.txt", "deep/b.tmp", "deep/inner/c.txt")
    files = {f"src/{path}": f"new:{path}" for path in paths if rng.random() < .8}
    files.update({f"dst/{path}": f"old:{path}" for path in paths if rng.random() < .55})
    mtimes = {path: MIDNIGHT + rng.choice((-86400, 0, 86400)) for path in files}
    options = rng.choice(([], [["/S"]], [["/E"]], [["/MIR"]], [["/E"], ["/LEV:2"]]))
    options += choose(rng, "/L", "/XC", "/XN", "/XO", "/XL", "/XX")
    options += [[flag] for flag in ("/NJH", "/NJS", "/NDL", "/NFL", "/NP", "/R:0", "/W:0")]
    masks = rng.choice(([], ["*.txt"], ["*.txt", "*.tmp"]))
    return scenario("robocopy", options, ["src", "dst", *masks], files=files, mtimes=mtimes,
                    directories=["src/empty", "dst"], watch=["src", "dst"])


def robocopy_stress_cases(rng, _profile):
    paths = ("top.txt", "base.bin", "a/b/c/d/deep.txt", "a/b/c/d/deep.tmp",
             "a/b/c/peer.txt", "a/empty/leaf.dat", "space dir/long file name.txt")
    files = {f"src/{path}": f"source:{path}" for path in paths if rng.random() < .8}
    files.update({f"dst/{path}": f"target:{path}" for path in paths if rng.random() < .5})
    files.update({"src/Report.TXT": "new case spelling", "dst/report.txt": "old case spelling"})
    if rng.choice((False, True)):
        files.update({"src/file-block/inside": "source child", "dst/file-block": "file blocker"})
    if rng.choice((False, True)):
        files.update({"src/dir-block": "source file", "dst/dir-block/inside": "directory blocker"})
    files["dst/obsolete/deep/old.txt"] = "destination extra"
    readonly = [path for path in files if path.startswith("dst/") and rng.random() < .2]
    mtimes = {path: MIDNIGHT + rng.choice((-86400, 0, 86400)) for path in files}
    options = rng.choice(([], [["/S"]], [["/E"]], [["/MIR"]], [["/E"], ["/LEV:3"]]))
    options += rng.choice(([], [["/MOV"]], [["/MOVE"]]))
    options += rng.choice(([], [["/MT:1"]], [["/MT:8"]], [["/MT:32"]]))
    options += choose(rng, "/L", "/XC", "/XN", "/XO", "/XL", "/XX")
    options += [[flag] for flag in ("/NJH", "/NJS", "/NDL", "/NFL", "/NP", "/R:0", "/W:0")]
    masks = rng.choice(([], ["*.txt"], ["*.txt", "*.tmp"]))
    comparison = "robocopy-parallel" if any(group[0].startswith("/MT:") for group in options) else "robocopy-report"
    return scenario("robocopy", options, ["src", "dst", *masks], files=files, mtimes=mtimes,
                    readonly=readonly, directories=["src/empty/deep/leaf", "dst"],
                    watch=["src", "dst"], comparison=comparison)


GENERATORS = {
    "copy": copy_cases,
    "xcopy": xcopy_cases,
    "fc": fc_cases,
    "sort": sort_cases,
    "forfiles": forfiles_cases,
    "dir": dir_cases,
}
PROFILE_COMMANDS = {
    "quick": GENERATORS,
    "sort-memory": {"sort": sort_cases},
    "robocopy": {"robocopy": robocopy_cases},
    "robocopy-stress": {"robocopy": robocopy_stress_cases},
    "interactions": INTERACTION_GENERATORS,
    "extended": EXTENDED_GENERATORS,
}


def generate(command, seed, index, profile="quick"):
    rng = random.Random(f"batchnix/{command}/{profile}/{seed}/{index}")
    generator = PROFILE_COMMANDS[profile][command]
    spec = generator(rng, index if profile in {"interactions", "extended"} else profile)
    # Store an ordinary JSON document so a finding can be replayed without the generator.
    fixture = spec["fixture"]

    def encode(data):
        return base64.b64encode(data).decode("ascii")

    if "binary" in fixture:
        fixture["files_base64"] = {name: encode(data) for name, data in fixture.pop("binary").items()}
    if "stdin" in fixture:
        fixture["stdin_base64"] = encode(fixture.pop("stdin"))
    return spec
