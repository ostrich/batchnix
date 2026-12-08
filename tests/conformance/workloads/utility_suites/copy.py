"""COPY transfer bytes, wildcard routing, and overwrite/error effects."""

from itertools import product

from .fixtures import batch


def cases():
    binary = {
        "input/a.txt": b"A\r\n\x1atail-a\x00\r\n",
        "input/b.txt": b"B\n\x1atail-b\xff",
        "input/c": b"C\x00\r\n",
        "input/space name.txt": b"two words\r\n",
        "out/a.txt": b"saveme\r\n",
        "out/fixed.dat": b"pre-existing\x00",
        "keep/marker": b"untouched",
    }
    for left, right, destination in product(("A", "B"), repeat=3):
        yield batch(
            "copy",
            f"modes.concat-{left.lower()}{right.lower()}-{destination.lower()}",
            f"copy /Y input\\a.txt /{left}+input\\b.txt /{right} out\\fixed.dat /{destination}",
            binary=binary,
            watch=["out", "keep"],
        )
    for mode in ("A", "B"):
        for label, dest in (
            ("directory", "out\\"),
            ("extension", r"out\*.bin"),
            ("fixed", r"out\fixed.dat"),
            ("prefix", r"out\pre*.?xt"),
        ):
            yield batch(
                "copy",
                f"wildcards.{mode.lower()}-{label}",
                f'copy /Y /{mode} "input\\*.txt" "{dest}"',
                binary=binary,
                watch=["out", "keep"],
            )
    for label, pattern in (("one", "a*.txt"), ("many", "?.txt")):
        yield batch(
            "copy",
            f"wildcards.concat-{label}-then-literal",
            f"copy /Y input\\{pattern}+input\\a.txt+input\\b.txt /A out\\fixed.dat /B",
            binary=binary,
            watch=["out/fixed.dat"],
        )
    paired = {
        "input/a.txt": b"A\x1atail-A",
        "input/a space.txt": b"AA\x1atail-AA",
        "input/b.txt": b"B\x1atail-B",
        "input/b space.txt": b"BB\x1atail-BB",
        "other/a space.txt": b"other\x1atail-other",
        "out/a.bak": b"original",
        "out/fixed.dat": b"original",
    }
    for label, command in (
        ("derived-target", r"copy /-Y input\a*.txt /B+input\b*.txt /A out\*.bak"),
        ("missing-partner", r"copy /Y input\a*.txt+other\*.txt out\."),
        ("three-masks", r"copy /Y input\a*.txt+input\b*.txt+other\*.txt out\."),
        ("target-is-primary", r"copy /Y input\a*.txt+input\b*.txt input"),
        ("fixed-target-after-decline",
         r"copy /-Y input\a*.txt+input\b.txt /A+input\*.txt out\fixed.dat /A"),
    ):
        yield batch(
            "copy",
            f"wildcards.paired-{label}",
            command,
            binary=paired,
            stdin=b"N\r\nY\r\n",
            watch=["out", "input"],
        )
    for label, response in (
        ("first-wildcard-match", b"N\r\nY\r\n"),
        ("later-wildcard-match", b"N\r\nN\r\nY\r\n"),
    ):
        yield batch(
            "copy",
            f"prompt.wildcard-mode-{label}",
            r"copy /-Y input\lead.dat+input\*.txt+input\end.dat /A out\fixed.dat /B",
            binary={**paired, "input/lead.dat": b"L\x1atail-L", "input/end.dat": b"E\x1atail-E"},
            stdin=response,
            watch=["out/fixed.dat"],
        )
    for label, expression in {
        "leading-missing": r"input\missing+input\a.txt out\fixed.dat",
        "middle-missing": r"input\a.txt+input\missing+input\b.txt out\fixed.dat",
        "trailing-missing": r"input\a.txt+input\b.txt+input\missing out\fixed.dat",
        "empty-glob-part": r"input\a.txt+input\*.zzz+input\b.txt out\fixed.dat",
        "empty-glob": "input\\*.zzz out\\",
        "file-blocks-parent": r"input\a.txt out\fixed.dat\child",
        "destination-is-source": r"input\a.txt input\a.txt",
        "destination-is-concat-member": r"input\a.txt+input\b.txt input\b.txt",
        "extensionless": r"input\*. out\*.bak",
        "duplicate-source": r"input\a.txt+input\a.txt out\fixed.dat",
        "null-source": r"NUL+input\b.txt out\fixed.dat",
        "null-destination": r"input\a.txt+input\b.txt NUL",
        "null-output-skips-later-null-source": r"input\a.txt+NUL+input\b.txt NUL",
        "ascii-output-from-null": r"NUL out\fixed.dat /A",
        "implicit-destination": r"input\a.txt+input\b.txt",
        "dash-and-dot": r'"input\space name.txt" "out\space & dot.txt"',
    }.items():
        yield batch(
            "copy",
            f"effects.{label}",
            f"copy /Y /B {expression}",
            binary=binary,
            watch=["out", "input", "keep", "a.txt"],
        )
    for label, options, env, response in (
        ("env-yes", "", {"COPYCMD": "/Y"}, b""),
        ("env-no", "", {"COPYCMD": "/-Y"}, b"N\r\n"),
        ("explicit-no-wins", "/-Y", {"COPYCMD": "/Y"}, b"N\r\n"),
        ("explicit-yes-wins", "/Y", {"COPYCMD": "/-Y"}, b""),
        ("all-after-no", "/-Y", {}, b"N\r\nA\r\n"),
    ):
        data = {**binary, "out/b.txt": b"old B", "out/space name.txt": b"old spaced"}
        yield batch(
            "copy",
            f"prompt.{label}",
            f'copy {options} "input\\*.txt" out\\',
            binary=data,
            env=env,
            stdin=response,
            watch=["out", "keep"],
        )
    for label, source in (
        ("concat-continues-under-next-name", r"input\*.txt+input\a.txt"),
        ("concat-leaves-single-source", r"input\a.txt+input\b.txt"),
    ):
        yield batch(
            "copy",
            f"prompt.{label}",
            f"copy /-Y {source} out\\ /A",
            binary={name: binary[name] for name in ("input/a.txt", "input/b.txt", "out/a.txt")},
            stdin=b"N\r\n",
            watch=["out"],
        )
    for label, target in (("directory", "out\\"), ("mask", r"out\*.bak")):
        yield batch(
            "copy",
            f"prompt.concat-final-mask-{label}",
            f"copy /-Y input\\a.txt+input\\*.txt {target} /B",
            binary={**binary, "out/a.bak": b"existing"},
            stdin=b"N\r\nN\r\n",
            watch=["out"],
        )
    yield batch(
        "copy",
        "prompt.concat-restarts-at-literal",
        "copy /-Y input\\a.txt+input\\c+input\\*.txt out\\ /B",
        binary=binary,
        stdin=b"N\r\n",
        watch=["out"],
    )
