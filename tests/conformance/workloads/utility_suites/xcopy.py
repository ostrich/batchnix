"""XCOPY selection and destination state after success or failure."""

from itertools import product

from .fixtures import batch

OLD = 1704067200
MID = 1704153600
NEW = 1704240000


def cases():
    # Check the error stream, ERRORLEVEL and both trees. In particular
    # a bad group must not turn /L into an operand and start a real copy.
    for label, command in {
        "duplicate": r"xcopy/l/zz src\a.txt dst",
        "inside-word": r"xcopy/l/foo src\a.txt dst",
        "multiple-errors": r"xcopy/l/unknown src\a.txt dst",
        "case": r"xcopy src\a.txt dst /l/zZ",
        "standalone": r"xcopy /bogus src\a.txt dst",
        "mixed": r"xcopy /l /q/foo src\a.txt dst",
        "separate": r"xcopy /l /y src\a.txt dst /Y",
        "parameter": r"xcopy/l/sS src\a.txt dst",
        "repeat-long": r"xcopy/l/sparse/SPARSE src\a.txt dst",
        "repeat-negative": r"xcopy/l/-i/-I src\a.txt dst",
        "repeat-date": r"xcopy/l/d/d src\a.txt dst",
        "invalid-date": r"xcopy/l/D:99-99-2020 src\a.txt dst",
        "empty-date": r"xcopy/l/d: src\a.txt dst",
        "date-slashes": r"xcopy/d:1/1/20/l/q src\a.txt dst",
        "early-date": r"xcopy/l/d:1-1-1600 src\a.txt dst",
        "empty-duplicate": r"xcopy/l/q//q src\a.txt dst",
        "error-before-help": r"xcopy/l/zz/? src\a.txt dst",
        "help-group": r"xcopy/l/?qq src\a.txt dst",
        "empty": r"xcopy/l//q src\a.txt dst",
        "trailing": r"xcopy/l/ src\a.txt dst",
        "numeric": r"xcopy/l/99 src\a.txt dst",
        "conflict": r"xcopy/l/xyz src\a.txt dst",
        "two-invalid": r"xcopy/l/zz/bogus src\a.txt dst",
        "extra-operand": r"xcopy/l src\a.txt dst extra",
        "no-source": r"xcopy/l/zz",
        "valid-list": r"xcopy/lqy src\a.txt dst",
        "valid-copy": r"xcopy /qy src\a.txt dst",
        "valid-recursion": r"xcopy /sey src dst",
    }.items():
        yield batch(
            "xcopy", f"switches.{label}", command,
            files={"src/a.txt": "data", "src/sub/b.txt": "nested", "dst/keep.txt": "keep"},
            watch=["src", "dst"],
        )

    files = {
        "src/a.txt": "new A\r\n",
        "src/b.txt": "old B\r\n",
        "src/new.txt": "new addition\r\n",
        "src/deep/a.txt": "new nested A\r\n",
        "src/deep/skip.tmp": "excluded\r\n",
        "src/deep/toomit.txt": "excluded by relative fragment\r\n",
        "dst/a.txt": "old A\r\n",
        "dst/b.txt": "newer B\r\n",
        "dst/deep/a.txt": "old nested A\r\n",
        "dst/keep.dat": "user data",
        "ext.lst": ".tmp\r\n",
        "path.lst": "\\deep\\toomit\r\n",
        "space list.lst": ".txt\r\n",
    }
    mtimes = {name: NEW for name in files if name.startswith("src/")}
    mtimes.update({"src/b.txt": OLD, "dst/a.txt": MID, "dst/b.txt": NEW, "dst/deep/a.txt": MID})
    for recurse, select, report in product(
        ("S", "E"), ("date", "update", "both", "explicit-date"), ("list", "copy")
    ):
        selection = {"date": "/D", "update": "/U", "both": "/D /U", "explicit-date": "/D:01-03-2024 /U"}[
            select
        ]
        listing = "/L /F" if report == "list" else "/F"
        yield batch(
            "xcopy",
            f"selection.{recurse.lower()}-{select}-{report}",
            f"xcopy src\\* dst\\ /Y /I /{recurse} {listing} {selection} /EXCLUDE:ext.lst+path.lst",
            files=files,
            mtimes=mtimes,
            directories=["src/empty", "src/deep/empty"],
            watch=["dst", "src"],
        )
    for label, options in {
        "no-exclusion": "/S",
        "two-files": "/S /EXCLUDE:ext.lst+path.lst",
        "quoted-list": '/S /EXCLUDE:"space list.lst"',
        "missing-list": "/S /EXCLUDE:missing.lst",
        "later-list-missing": "/S /EXCLUDE:ext.lst+missing.lst",
        "trees-without-files": "/T /E",
        "trees-with-files": "/T /S /D",
        "same-date": "/D:01-02-2024 /S",
        "only-existing-list": "/U /L /Q",
    }.items():
        yield batch(
            "xcopy",
            f"filters.{label}",
            f"xcopy src\\* dst\\ /Y /I {options}",
            files=files,
            mtimes=mtimes,
            directories=["src/empty"],
            watch=["dst"],
        )
    for label, source in (("mask", r"src\*.txt"), ("literal", r"src\b.txt")):
        yield batch(
            "xcopy",
            f"filters.excluded-{label}-dry-run",
            f"xcopy /Y /I /C /L /EXCLUDE:ext.lst {source} dst\\",
            files={"src/b.txt": "excluded\r\n", "ext.lst": "b.txt\r\n"},
            directories=["dst"],
            watch=["dst"],
        )
    yield batch(
        "xcopy",
        "filters.excluded-subtree",
        "xcopy /Y /I /T /E /EXCLUDE:path.lst src\\*.txt dst\\",
        files={"path.lst": "inner\\\r\n", "src/deep/inner/a.txt": "excluded\r\n"},
        directories=["dst", "src/deep/inner/nested", "src/deep/innerly"],
        watch=["dst"],
    )
    for label, path, flags in (
        ("filtered-nested-match", "src/deep/a.txt", ""),
        ("filtered-root-match", "src/a.txt", ""),
        ("missing-mask-dry-run", "src/deep/a.dat", "/L"),
    ):
        yield batch(
            "xcopy",
            f"filters.{label}",
            f"xcopy /Y /I /U /C /S /D:01-02-2024 {flags} src\\*.txt dst\\",
            files={path: "source\r\n", "dst/a.txt": "unchanged\r\n"},
            mtimes={path: OLD, "dst/a.txt": OLD},
            watch=["dst"],
        )
    for label, pattern, folder, flags in (
        ("dot-directory-match", "*", "src/empty", "/D"),
        ("named-directory-match", "*.txt", "src/folder.txt", "/S"),
    ):
        yield batch(
            "xcopy",
            f"filters.{label}",
            f"xcopy /Y /I /U {flags} src\\{pattern} dst\\",
            directories=[folder, "dst"],
            watch=["dst"],
        )
    for label, directories in (
        ("existing-directory", ["src/deep", "dst/deep"]),
        ("missing-directory", ["src/deep", "dst"]),
    ):
        yield batch(
            "xcopy",
            f"filters.tree-update-{label}",
            "xcopy /Y /I /U /E /D:01-02-2024 src\\*.txt dst\\",
            directories=directories,
            files={"src/deep/a.txt": "source"},
            mtimes={"src/deep/a.txt": OLD},
            watch=["dst"],
        )
    for label, descendant in (
        ("filtered", {"src/deep/inner/c.txt": "excluded"}),
        ("empty", {}),
    ):
        yield batch(
            "xcopy",
            f"failures.unused-blocker-{label}",
            "xcopy /Y /I /C /S /D /EXCLUDE:path.lst src\\*.txt dst\\",
            directories=["src/deep", "dst"],
            files={"src/a.txt": "copied", "dst/deep": "blocker", "path.lst": "inner\\\r\n",
                   **descendant},
            watch=["dst", "src"],
        )
    for label, options, readonly in (
        ("stop", "/S", False),
        ("continue", "/S /C", False),
        ("would-copy", "/S /L", False),
        ("readonly-stop", "/S", True),
        ("readonly-continue", "/S /C", True),
        ("readonly-overwrite", "/S /R /K", True),
    ):
        # A writable blocking file and a read-only destination exercise different recovery rules.
        data = {name: value for name, value in files.items() if not name.startswith("dst/deep/")}
        if not readonly:
            data["dst/deep"] = "directory blocker\r\n"
        yield batch(
            "xcopy",
            f"failures.{label}",
            f"xcopy src\\* dst\\ /I /Y {options}",
            files=data,
            readonly=["dst/a.txt"] if readonly else [],
            watch=["dst"],
        )
    for label, option in (("stop", ""), ("continue", "/C")):
        yield batch(
            "xcopy",
            f"failures.readonly-directory-blocker-{label}",
            f"xcopy /Y /I /S {option} src\\*.txt dst\\",
            files={
                "src/a.txt": "first",
                "src/deep/inner/b.txt": "blocked",
                "src/later/c.txt": "after blocker",
                "dst/deep/inner": "read-only directory blocker",
            },
            readonly=["dst/deep/inner"],
            watch=["dst"],
        )
    dated = {"src/mid/old.txt": "too old"}
    siblings = {"src/a.txt": "first", "src/z/a.txt": "last"}
    date_filter = "/D:01-02-2024"
    for label, options, blocked_files, sibling_files in (
        ("date-filtered-only", f"/S {date_filter}", dated, {}),
        ("date-filtered-stop", f"/S {date_filter}", dated, siblings),
        ("date-filtered-continue", f"/S /C {date_filter}", dated, siblings),
        ("date-filtered-list", f"/S /L {date_filter}", dated, {}),
        ("blocked-only-continue", "/S /C", dated, {}),
        ("empty-source", "/S", {}, {}),
        ("create-empty-directory", "/E", {}, siblings),
    ):
        yield batch(
            "xcopy",
            f"failures.directory-visit-{label}",
            f"xcopy /Y /I {options} src\\*.txt dst\\",
            files={**blocked_files, **sibling_files, "dst/mid": "read-only directory blocker"},
            directories=["src/mid"],
            mtimes={**dict.fromkeys(blocked_files, OLD), **dict.fromkeys(sibling_files, NEW)},
            readonly=["dst/mid"],
            watch=["dst"],
        )
    for label, options in (
        ("preserve", ""),
        ("no-sparse", "/-SPARSE"),
        ("no-clone", "/NOCLONE"),
        ("dry-run", "/L"),
    ):
        yield batch(
            "xcopy",
            f"allocation.{label}",
            f"xcopy src\\large.dat dst\\ /Y /I {options}",
            directories=["src", "dst"],
            sparse_files={"src/large.dat": 1048577},
            watch_sha256=["dst/large.dat"],
            watch_sparse=["dst/large.dat"],
        )
