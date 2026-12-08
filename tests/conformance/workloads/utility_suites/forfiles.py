"""FORFILES recursion, date selection, placeholders, and child command parsing."""

from itertools import product

from .fixtures import utility


def cases():
    files = {
        "src/older.txt": "old\r\n",
        "src/one space.txt": "mid\r\n",
        "src/q & carets^.txt": "new\r\n",
        "src/percent%bang!.txt": "new\r\n",
        "src/readme": "extensionless\r\n",
        "src/sub/older.txt": "old recursive\r\n",
        "src/sub/newer.txt": "new recursive\r\n",
        "src/sub/leaf.dat": "other extension\r\n",
    }
    old, boundary, newer = 1704153599, 1704153600, 1704240000
    mtimes = {name: old if "older" in name else boundary if "space" in name else newer for name in files}
    for recursive, mask, date in product(
        (False, True), ("*.txt", "*.*", "*"), ("none", "since", "through")
    ):
        options = ["/P", "src", "/M", mask]
        if recursive:
            options.append("/S")
        if date != "none":
            options += ["/D", "+01/02/2024" if date == "since" else "-01/02/2024"]
        label = {"*.txt": "txt", "*.*": "dot-star", "*": "star"}[mask]
        yield utility(
            "forfiles",
            f"selection.{'recursive' if recursive else 'local'}-{label}-{date}",
            *options,
            "/C",
            "cmd /d /c echo @relpath @isdir @fsize",
            files=files,
            mtimes=mtimes,
            directories=["src/sub/empty"],
        )
    for label, command in {
        "names": "cmd /d /c echo @file @fname @ext",
        "paths": "cmd /d /c echo @path @relpath",
        "timestamp": "cmd /d /c echo @file @fdate @ftime",
        "directory-branch": "cmd /d /c if @isdir==TRUE (echo DIR @relpath) else echo FILE @relpath",
        "placeholder-prefixes": "cmd /d /c echo @filename @FILE_ @isdirX @unknown",
        "hex-escapes": "cmd /d /c echo 0x5B@fsize0x5D 0x22literal0x22",
        "literal-metacharacters": "cmd /d /v:off /c echo @file @fname",
        "child-failure": "cmd /d /c exit /b 7",
    }.items():
        yield utility(
            "forfiles",
            f"substitute.{label}",
            "/P",
            "src",
            "/S",
            "/M",
            "*",
            "/C",
            command,
            files=files,
            mtimes={**mtimes, "src/sub": newer, "src/sub/empty": newer},
            directories=["src/sub/empty"],
        )
    for label, options in (
        ("absent-root", ["/P", "missing"]),
        ("zero-matches", ["/P", "src", "/M", "*.zzz"]),
        ("invalid-date", ["/P", "src", "/D", "02/30/2024"]),
        ("old-relative", ["/P", "src", "/D", "-0", "/M", "*.txt"]),
        ("future-date", ["/P", "src", "/D", "+01/01/2090"]),
        ("missing-command", ["/P", "src", "/C", ""]),
    ):
        yield utility("forfiles", f"boundary.{label}", *options, files=files, mtimes=mtimes)

    boundary_times = {
        "two seconds before.txt": boundary - 2,
        "half second closer.txt": boundary - 1.5,
        "midnight.txt": boundary,
        "noon.txt": boundary + 43200,
        "two seconds before next day.txt": newer - 2,
        "half second closer to next day.txt": newer - 1.5,
        "next midnight.txt": newer,
    }
    for label, sign in (("since", "+"), ("through", "-")):
        yield utility(
            "forfiles",
            f"boundary.midnight-{label}",
            "/M",
            "*.txt",
            "/D",
            f"{sign}01/02/2024",
            "/C",
            "cmd /d /c echo @file",
            files=dict.fromkeys(boundary_times, ""),
            mtimes=boundary_times,
        )
