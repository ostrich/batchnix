"""Interaction-heavy cases for file mutation, lookup, launch, and paging."""

from .scenarios import MIDNIGHT, choose, scenario


OVERWRITE_INPUT = (
    b"N\r\nA\r\n",
    b"Y\r\nN\r\nY\r\n",
    b"N\r\nN\r\nN\r\nN\r\n",
    b"A\r\n",
)


def where_cases(rng, index):
    names = ("tool", "tool.exe", "tool.com", "tool.cmd", "tool.bat", "tool.py", "tool extra.exe")
    files = {
        f"{prefix}{name}": f"{prefix}{name}" for prefix in ("", "bin/", "two dirs/", "bin/deep/")
        for name in names if name in ("tool.exe", "tool.cmd") or rng.random() < 0.7
    }
    files["bin/deep/child/tool.exe"] = "nested"
    dirs = ["bin/deep/tool.com", "empty"]
    # Keep file and directory fixtures disjoint while testing a directory whose
    # name also satisfies the executable pattern.
    files.pop("bin/deep/tool.com", None)
    search = rng.choice(("two dirs;bin;.;bin", 'bin;"two dirs";empty;bin', "bin;bin\\deep;two dirs;bin"))
    env = {
        "PATH": search, "BNLOOKUP": search,
        "PATHEXT": rng.choice((".CMD;.EXE;.COM", ".EXE;.BAT;.PY;.EXE", ".COM;.CMD;.EXE", ".PY;.CMD")),
    }
    options = choose(rng, "/F", "/T", "/Q")
    family = index % 6
    operands = (
        ["tool", rng.choice(("tool.*", "tool extra", "missing"))],
        ["$BNLOOKUP:tool", rng.choice(("$BNLOOKUP:*.exe", "$BNLOOKUP:tool extra", "missing"))],
        ["bin;two dirs:tool", rng.choice(("bin;bin:*.cmd", "tool", "empty:tool"))],
        ["tool", rng.choice(("tool.*", "tool extra", "*.cmd"))],
        [rng.choice(("tool?.exe", "tool extra", "tool.*")), "tool", "tool"],
        ["$BNLOOKUP:missing", "missing.exe"],
    )[family]
    if family == 3:
        options.append(["/R", rng.choice(("bin", "two dirs", "empty"))])
    if family == 5:
        options = [["/Q"]] if rng.choice((False, True)) else []
    return scenario("where", options, operands, files=files, directories=dirs, env=env,
                    mtimes={name: MIDNIGHT + 60 * i for i, name in enumerate(files)})


def move_cases(rng, index):
    files = {
        "src/a.txt": "source A", "src/b.txt": "source B", "src/c.txt": "source C",
        "src/two words.txt": "spaced source", "src/lead.dat": "source lead",
        "src/folder/inside.txt": "nested source", "dst/a.txt": "old A",
        "dst/b.txt": "old B", "dst/fixed.dat": "old destination", "keep/check": "sentinel",
    }
    family = index % 8
    operands = (
        [r"src\*.txt", "dst\\"],
        [r"src\?.txt", r"dst\fixed.dat"],
        [r"src\two words.txt", r"dst\renamed file.dat"],
        [r"src\folder", rng.choice(("dst", r"dst\new folder"))],
        [r"src\lead.dat", r"src\LEAD.DAT"],
        [r"src\missing.*", "dst\\"],
        [r"src\a.txt", r"dst\missing\a.txt"],
        [r"src\*.txt", r"dst\*.bak"],
    )[family]
    if family == 3 and rng.choice((False, True)):
        files["dst/folder/keep.txt"] = "destination child"
    return scenario(
        "move", rng.choice(([], [["/Y"]], [["/-Y"]])), operands,
        files=files, readonly=rng.choice(([], ["src/b.txt"], ["dst/a.txt"])),
        env={"COPYCMD": rng.choice(("", "/Y", "/-Y"))}, stdin=rng.choice(OVERWRITE_INPUT),
        watch=["src", "dst", "keep"], watch_attributes=True,
    )


def ren_cases(rng, index):
    files = {
        "src/a.txt": "one", "src/ab.txt": "two", "src/abc.txt": "three",
        "src/a.bak": "prior backup", "src/a.long.txt": "multi-dot",
        "src/plain": "extensionless", "src/two words.txt": "spaced",
        "src/folder/inside.txt": "directory contents", "keep/check": "sentinel",
    }
    if rng.choice((False, True)):
        files["src/abc.bak"] = "late collision"
    operands = (
        [r"src\a*.txt", "*.bak"],
        [r"src\a*.txt", rng.choice(("?.bak", "same.bak", "pre*.bak"))],
        [r"src\*.", rng.choice(("*.*", "*.bak", "renamed."))],
        [r"src\a.txt", "A.TXT"],
        [r"src\two words.txt", rng.choice(("Two Words.TXT", "spaced file.bak"))],
        [r"src\folder", "renamed directory"],
        [r"src\a*.txt", "*.txt"],
        [r"src\missing.?xt", "*.old"],
    )[index % 8]
    return scenario("ren", [], operands, files=files, readonly=rng.choice(([], ["src/ab.txt"])),
                    watch=["src", "keep"], watch_attributes=True)


def del_cases(rng, index):
    files = {
        "tree/a.txt": "visible", "tree/b.txt": "read-only", "tree/hidden.txt": "hidden",
        "tree/.dot": "leading dot", "tree/plain": "extensionless", "tree/two words.txt": "spaced",
        "tree/nested/a.txt": "nested", "tree/nested/hidden.txt": "nested hidden",
        "tree/nested/child.txt/keep": "directory with a file suffix", "keep/check": "sentinel",
    }
    options = choose(rng, "/Q", "/F", "/P")
    family = index % 6
    if family in (1, 2, 4):
        options.append(["/S"])
    if family in (0, 1, 2, 4):
        options.append([rng.choice(("/A", "/A:R", "/A:-R", "/A:H", "/A:-H", "/A:R-H", "/A:-D"))])
    operands = (
        [r"tree\*.txt", r"tree\missing.txt", r"tree\two words.txt"],
        [r"tree\?.txt", r"tree\nested\*.txt"],
        [r"tree\*.*", r"tree\nested\a.txt"],
        [r"tree\nested", r"tree\b.txt"],
        [r"tree\*.", r"tree\hidden.txt"],
        [r"tree\missing\*.txt", r"tree\a.txt", r"tree\b.txt"],
    )[family]
    answers = rng.choice((b"N\r\nY\r\nY\r\n", b"Y\r\nN\r\nY\r\n", b"N\r\n")) * 12
    return scenario(
        "del", options, operands, files=files, directories=["tree/empty"],
        readonly=["tree/b.txt", rng.choice(("tree/nested/a.txt", "tree/hidden.txt"))],
        hidden=["tree/hidden.txt", "tree/nested/hidden.txt"], stdin=answers,
        watch=["tree", "keep"], watch_attributes=True,
    )


def rd_cases(rng, index):
    files = {
        "tree/full/first.txt": "first", "tree/full/child/locked.txt": "read-only",
        "tree/full/child/hidden.txt": "hidden", "tree/space dir/leaf": "spaced",
        "tree/file.txt": "file", "keep/check": "sentinel",
    }
    options = choose(rng, "/S", "/Q")
    family = index % 7
    operands = (
        [r"tree\empty", r"tree\full", r"tree\missing"],
        [r"tree\missing", r"tree\space dir", r"tree\empty"],
        [r"tree\full\child", r"tree\full"],
        [r"tree\file.txt", r"tree\empty"],
        [r"tree\full"],
        [r"tree\space dir", r"tree\space dir"],
        [r"tree\full\."],
    )[family]
    before = ["cd /d tree\\full\\child"] if family == 4 else []
    if before:
        operands = [r"%~dp0tree\full"]
    return scenario(
        "rd", options, operands, before=before, files=files, directories=["tree/empty"],
        hidden=["tree/full/child/hidden.txt"], readonly=["tree/full/child/locked.txt"],
        stdin=rng.choice((b"N\r\nY\r\nY\r\n", b"Y\r\nN\r\nY\r\n")),
        watch=["tree", "keep"], watch_attributes=True,
    )


def start_cases(rng, index):
    title = rng.choice(("", "test title", "quote & parentheses (title)"))
    options = choose(rng, "/I")
    family = index % 6
    arguments = ["two words", "", rng.choice(("x&y", "(paren)", "a^b", "!", "one;two"))]
    operands = (
        [r"..\start-probe.exe", "inspect", *arguments],
        [r"..\tool files\start probe.exe", "inspect", *arguments],
        ["start-probe.exe", "exit", str(rng.choice((0, 1, 7, 23, 255)))],
        ["cmd", "/d", "/c", rng.choice(("echo child shell", "(echo grouped child)", "exit 13"))],
        [r"space dir\child.cmd", *arguments],
        ["start-probe", "record", "written.txt", rng.choice(("one & two", "a (b)", "two words"))],
    )[family]
    if family == 1:
        options.append(["/D", "working folder"])
    if family == 5 and rng.choice((False, True)):
        options.append(["/D", "working folder"])
        operands[0] = r"..\start-probe.exe"
    before = ['set "START_MARKER=live & changed"']
    if family == 0:
        before.append('cd /d "launch folder"')
    return scenario(
        "start", options, operands, before=before,
        start_title=title,
        directories=["working folder", "launch folder"], workload="start",
        env={"START_MARKER": "initial"}, watch=["written.txt", "working folder"],
        files={"space dir/child.cmd": '@echo ARGS=[%*]\r\n@exit /b 7\r\n'},
    )


def more_cases(rng, index):
    family = index % 8
    redirected = family in (6, 7)
    rows = rng.choice((8, 12, 15) if redirected else (22, 23, 24, 46, 47, 49, 70))
    first = [f"ROW_A_{number:03}\ttab" for number in range(rows)]
    second = [f"ROW_B_{number:03} second" for number in range(29)]
    if family in (1, 2, 3):
        first[7:7] = ["", " ", "", "ROW_A_BREAK\fROW_A_AFTER", "", ""]
    elif redirected:
        # The nonterminal observations exercise streams below the point where
        # stock MORE can try to read a key, including after a form feed.
        first[4:4] = ["", " ", "", ""]
    options = [["/E"], *choose(rng, "/S", "/P", "/C")]
    if family in (1, 2, 5):
        options.append([rng.choice(("/T2", "/T4", "/T8"))])
    if family in (2, 4, 6):
        offsets = (1, 4, 8) if redirected else (1, 22, 23, 24, 45)
        options.append([f"+{rng.choice(offsets)}"])
    first_data = "\r\n".join(first) + rng.choice(("", "\r\n"))
    second_data = "\r\n".join(second) + "\r\n"
    files = {"first page.txt": first_data, "second.txt": second_data}
    if redirected:
        return scenario("more", options, files=files,
                        redirect_input="first page.txt" if family == 6 else None,
                        stdin=first_data.encode() if family == 7 else b"",
                        env={"MORE": rng.choice(("", "/S", "/T4"))})
    keys = ([" ", "q"], ["\r", " ", "q"], ["s2\r", " ", "q"],
            ["p3\r", "q"], ["f", " ", "q"], ["=", " ", "q"])[family]
    return scenario(
        "more", options, [] if family == 3 else ["first page.txt", "second.txt"],
        files=files, redirect_input="first page.txt" if family == 3 else None,
        terminal_keys=keys, env={"MORE": rng.choice(("", "/E", "/T4"))},
    )


EXTENDED_GENERATORS = {
    "where": where_cases, "move": move_cases, "ren": ren_cases, "del": del_cases,
    "rd": rd_cases, "start": start_cases, "more": more_cases,
}
