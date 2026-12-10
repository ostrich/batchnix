"""ATTRIB listings, flag interactions, traversal, and native link metadata."""

from .fixtures import batch, utility


def cases():
    for name, lines in (
        ("flags", [
            "attrib +A +R +I +O +X example.txt",
            "attrib example.txt",
            "attrib +P example.txt",
            "attrib example.txt",
            "attrib +U example.txt",
            "attrib example.txt",
            "attrib -A -R -I -O -X -U example.txt",
            "attrib example.txt",
        ]),
        ("hidden-system", [
            "attrib +S +H +A example.txt",
            "attrib +R example.txt",
            "attrib -H example.txt",
            "attrib +H +S +R example.txt",
            "attrib example.txt",
            "attrib -S -H -R -A example.txt",
            "attrib example.txt",
        ]),
        ("interoperation", [
            "attrib +H +A example.txt",
            "for %%F in (example.txt) do echo %%~aF",
            "dir /b /a:h",
            "attrib -H -A example.txt",
            "dir /b /a:-d",
        ]),
        ("recursive", [
            "attrib -A *.txt /S",
            "attrib +R *.txt /S",
            "attrib *.txt /S",
            "attrib -R *.txt /S",
            "attrib +H sub /D",
            "attrib sub",
            "attrib -H sub /D",
            "attrib * /D",
        ]),
        ("directory", [
            "attrib +R sub",
            "attrib sub",
            "attrib -R sub",
            "attrib sub /S",
            "attrib sub /S /D",
        ]),
    ):
        case = batch("attrib", name, lines[0], files={
            "example.txt": "top",
            "sub/example.txt": "inner",
            "sub/deep/example.txt": "deep",
        }, watch=["example.txt", "sub"])
        case["script"] = ["attrib -A * /S", *lines, "exit /b %errorlevel%"]
        yield case

    yield utility("attrib", "help", "/?", comparison="help-options",
                  help_command="ATTRIB", help_options=["/S", "/D", "/L"])

    for name, args in (
        ("missing", ("missing",)), ("missing-parent", (r"missing\*.txt",)),
        ("invalid-switch", ("/WAT",)), ("two-operands", ("example", "elsewhere")),
        ("duplicate-flag", ("+R", "-R", "example")), ("duplicate-switch", ("/S", "/S")),
        ("combined-flags", ("+HA", "example")), ("integrity-option", ("+V", "example")),
        ("smr-option", ("+B", "example")),
    ):
        yield utility("attrib", name, *args)

    # Exercise native link metadata separately from traversal. On Unix /J is
    # a symlink approximation and writable link attributes are host-dependent.
    case = batch("attrib", "junction-link-attributes", "mklink /J alias sub",
                 requires_windows=True, files={"sub/file.txt": "contents"}, watch=["sub"])
    case["script"][1:] = [
        "attrib +H alias /L", "attrib alias /L", "attrib alias",
        "attrib -H alias /L", "attrib alias /L", "rd alias", "exit /b %errorlevel%",
    ]
    yield case


    # Clear the host's initial archive flag before comparing both paths to the
    # same descendant through the junction and its target.
    case = batch("attrib", "junction-recursion-link-mode", "attrib -A sub\\file.txt",
                 files={"sub/file.txt": "contents"}, watch=["sub"], covers=["ATTRIB", "MKLINK"])
    case["script"][1:] = [
        "mklink /J alias sub",
        "attrib /S /L *.txt",
        "rd alias",
        "exit /b %errorlevel%",
    ]
    yield case
