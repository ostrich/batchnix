"""Shared fixtures for cross-command filename matching and substitution."""

from itertools import chain

from workloads.utility_suites.fixtures import batch, utility


FILES = {
    f"tree/{name}": f"marker {name}\r\n"
    for name in ("a", "a.txt", "ab.txt", "abc.txt", "a.long.txt", "a.txt1",
                 ".dot", ".txt", "no extension", "upper.TXT", "two words.txt",
                 "Long wildcard matrix name.txt")
}
DIRECTORIES = ["tree/folder", "tree/folder.txt"]
LONG_NAME = "Long wildcard matrix name.txt"
MASKS = {
    "all": "*", "star-dot-star": "*.*", "trailing-dot": "*.",
    "question-before-dot": "a?.txt", "single-question": "?.txt",
    "optional-extension": "a.*", "extension": "*.txt", "extension-case": "*.TXT",
    "leading-dot": ".*", "double-dot": "*..txt", "multiple-dots": "a.*.txt",
    "spaces": "two*.txt", "missing": "missing*",
}


def selection_cases(label, mask):
    path = f'tree\\{mask}'
    peers = {f"peer/{name.removeprefix('tree/')}": contents for name, contents in FILES.items()}
    shared = {"files": FILES, "directories": DIRECTORIES}
    transferred = {**shared, "directories": [*DIRECTORIES, "out"], "watch": ["tree", "out"]}
    yield batch("dir", label, f'dir /A /B /O:N "{path}"', **shared)
    yield utility("where", label, "/F", f"tree:{mask}", **shared)
    yield utility("forfiles", label, "/P", "tree", "/M", mask,
                  "/C", "cmd /d /v:off /c echo @isdir @file", **shared)
    yield batch("for", label, f'for %%I in ("{path}") do @echo FILE=[%%~nxI]', **shared)
    yield batch("for", label + "-directories", f'for /D %%I in ("{path}") do @echo DIR=[%%~nxI]',
                **shared)
    yield batch("if", label, f'if exist "{path}" echo exists', **shared)
    yield batch("copy", label, f'copy /Y /B "{path}" out\\', **transferred)
    yield batch("xcopy", label, f'xcopy /Y /I "{path}" out\\', **transferred)
    yield batch("move", label, f'move /Y "{path}" out\\', **transferred)
    yield batch("ren", label, f'ren "{path}" pre*.bak', **shared, watch=["tree"])
    yield batch("del", label, f'del /Q /A "{path}"', **shared, watch=["tree"])
    yield batch("rd", label, f'rd /S /Q "{path}"', **shared, watch=["tree"])
    yield batch("type", label, f'type "{path}"', **shared)
    yield batch("find", label, f'find /C "marker" "{path}"', **shared)
    yield utility("findstr", label, "/L", "/M", "/C:marker", path, **shared)
    yield utility("fc", label, "/L", path, r"peer\*.*", files={**FILES, **peers}, directories=DIRECTORIES)


def template_cases():
    files = {path: FILES[path] for path in ("tree/a.txt", "tree/ab.txt", "tree/a.long.txt")}
    for label, template in (
        ("extension", "*.bak"), ("prefix", "pre*.bak"),
        ("question", "?.bak"), ("multiple-dots", "pre.x*.bak"),
        ("no-extension", "pre*"), ("literal-collision", "fixed.bak"),
    ):
        name = f"template-{label}"
        yield batch("copy", name, f'copy /Y /B tree\\*.txt out\\{template}',
                    files=files, directories=["out"], watch=["tree", "out"])
        yield batch("ren", name, f'ren tree\\*.txt {template}', files=files, watch=["tree"])
        # Include plausible counterpart names. FC's headings identify the
        # substitution even when two counterparts contain identical bytes.
        peers = {
            "peer/a.bak": files["tree/a.txt"],
            "peer/ab.bak": files["tree/ab.txt"],
            "peer/a.long.bak": files["tree/a.long.txt"],
            "peer/pre.bak": files["tree/a.txt"],
            "peer/pre.long.bak": files["tree/a.long.txt"],
            "peer/fixed.bak": "fixed comparison\r\n",
        }
        if "*" in template or "?" in template:
            yield utility("fc", name, "/L", r"tree\*.txt", f"peer\\{template}",
                          files={**files, **peers})

    # One source avoids destination collisions that could hide a substitution.
    for label, original, template in (
        ("dot-after-star", "ab.xy.zz.txt", "a*.?.*"),
        ("dot-without-star", "ab.xy.zz.txt", "a.?.*"),
        ("literal-after-star", "ab.xy.zz.txt", "a*x.*"),
        ("consumed-extension", "a.txt", "pre.x*.?ar"),
        ("extensionless", "abcdef", "a.?.*"),
    ):
        path = f"tree\\{original}"
        files = {f"tree/{original}": "source\r\n"}
        name = f"template-{label}"
        yield batch("copy", name, f'copy /Y /B "{path}" "out\\{template}"',
                    files=files, directories=["out"], watch=["tree", "out"])
        yield batch("ren", name, f'ren "{path}" "{template}"', files=files, watch=["tree"])


def cases(short_name=None):
    masks = MASKS.copy()
    if short_name:
        masks["short-alias-literal"] = short_name
        stem, extension = short_name.rsplit(".", 1)
        masks["short-alias-pattern"] = f"{stem.rsplit('~', 1)[0]}~?.{extension}"
    selections = chain.from_iterable(selection_cases(label, mask) for label, mask in masks.items())
    for case in chain(selections, template_cases()):
        command = case.pop("suite")
        label = case["id"].split(".", 1)[1]
        case["id"] = f"wildcard.{command}.{label}"
        yield case
