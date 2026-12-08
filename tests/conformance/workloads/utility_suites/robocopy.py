"""Stock ROBOCOPY selection, status, and directory effects."""

from .fixtures import batch, utility


def cases():
    files = {
        "src/bare": "no extension",
        "src/a.txt": "new",
        "src/deep/b.txt": "nested",
        "src/deep/skip.tmp": "excluded",
        "dst/a.txt": "old",
        "dst/extra.txt": "extra",
        "dst/deep/extra.txt": "extra nested",
        "dst/obsolete/old.txt": "old tree",
    }
    directories = ["src/empty"]
    mtimes = {name: 1704153600 if name.startswith("src/") else 1704067200 for name in files}
    quiet = ["/NJH", "/NJS", "/NFL", "/NDL", "/NP", "/R:0", "/W:0"]
    for name, arguments in (
        ("default", []),
        ("recursive", ["/S"]),
        ("empty-dirs", ["/E"]),
        ("depth", ["/E", "/LEV:2"]),
        ("mask", ["*.txt", "/E", "/XF", "b.*"]),
        ("exclude-dir", ["/E", "/XD", "deep"]),
        ("copy-older", ["/E", "/XN"]),
        ("exclude-lonely", ["/E", "/XL"]),
        ("exclude-extra", ["/E", "/XX"]),
        ("new-files", ["/E", "/MAX:6"]),
        ("mirror", ["/MIR"]),
        ("purge-nonrecursive", ["/PURGE"]),
        ("mirror-exclude-dir", ["/MIR", "/XD", "obsolete"]),
        ("mirror-exclude-file", ["*.txt", "/MIR", "/XF", "extra.txt"]),
        ("mirror-ignore-extra", ["/MIR", "/XX"]),
        ("list-mirror", ["/MIR", "/L"]),
        ("list-move", ["/MOVE", "/E", "/L"]),
        ("move-files", ["/E", "/MOV"]),
        ("move-dirs", ["/E", "/MOVE"]),
        ("create", ["/E", "/CREATE"]),
        ("no-copy-purge", ["/NOCOPY", "/MIR"]),
    ):
        yield utility("robocopy", name, "src", "dst", *arguments, *quiet,
                      files=files, directories=directories, mtimes=mtimes, watch=["src", "dst"])

    for name, arguments, initial in (
        ("same", [], {"src/a": "same", "dst/a": "same"}),
        ("same-content-not-compared", [], {"src/a": "aaaa", "dst/a": "bbbb"}),
        ("extra-only", [], {"dst/a": "extra"}),
        ("copied-only", [], {"src/a": "new"}),
        ("file-directory-conflict", [], {"src/a": "source", "dst/a/item": "destination"}),
        ("directory-file-conflict", ["/E"], {"src/a/item": "source", "dst/a": "destination"}),
        ("list-only-new", ["/L"], {"src/a": "source"}),
    ):
        yield utility("robocopy", f"status.{name}", "src", "dst", *arguments, *quiet,
                      files=initial, directories=["src"], watch=["src", "dst"],
                      mtimes={path: 1704067200 for path in initial})

    for name, options in (("default", []), ("sizes", ["/BYTES", "/NC"]), ("full", ["/FP", "/V"])):
        yield utility("robocopy", f"report.{name}", "src", "dst", *options, "/NP", "/R:0", "/W:0",
                      files={"src/a.txt": "data"}, watch=["dst"], comparison="robocopy-report")

    yield batch("robocopy", "batch.status", " & ".join([
        'robocopy "source tree" "backup tree" ' + " ".join(quiet) + " && echo zero || echo nonzero",
        "if errorlevel 8 echo failed",
    ]), files={"source tree/a": "file"}, watch=["backup tree"])

    for name, log, tail in (
        ("ansi", "/LOG:log.txt", []),
        ("ansi-tee", "/LOG:log.txt", ["/TEE"]),
        ("ansi-append", "/LOG+:log.txt", ["/TEE"]),
        ("unicode", "/UNILOG:log.txt", []),
        ("unicode-tee", "/UNILOG:log.txt", ["/TEE"]),
        ("unicode-append", "/UNILOG+:log.txt", []),
    ):
        initial = {"src/a.txt": "data"}
        if name == "ansi-append":
            initial["log.txt"] = "prior\r\n"
        binary = {"log.txt": b"\xff\xfep\x00\r\x00\n\x00"} if name == "unicode-append" else None
        yield utility("robocopy", f"logging.{name}", "src", "dst", log, *tail, *quiet,
                      files=initial, binary=binary, watch=["dst", "log.txt"],
                      comparison="robocopy-report")

    for name, flags in (
        ("filter-newer", ["/XN"]),
        ("filter-older", ["/XO"]),
        ("filter-size-changed", ["/XC"]),
        ("copy-data-only", ["/COPY:D"]),
        ("copy-time-only", ["/COPY:T"]),
        ("fat-time", ["/FFT"]),
        ("dst-time", ["/DST"]),
        ("move-same", ["/MOVE"]),
        ("move-files-same", ["/MOV"]),
    ):
        old = 1704067200
        initial = {"src/early": "source", "src/late": "source", "src/changed": "different",
                   "src/same": "source", "src/fat": "source", "src/dst": "source", "src/new": "source",
                   "dst/early": "target", "dst/late": "target", "dst/changed": "target",
                   "dst/same": "target", "dst/fat": "target", "dst/dst": "target"}
        mtimes = dict.fromkeys(initial, old)
        mtimes.update({"dst/early": old + 10, "src/late": old + 10,
                       "src/fat": old + 1, "src/dst": old + 3600})
        yield utility("robocopy", f"selection.{name}", "src", "dst", *flags, *quiet,
                      files=initial, mtimes=mtimes, watch=["src", "dst"])

    for mode in ("/MT", "/MT:1", "/MT:4"):
        yield utility("robocopy", "parallel." + mode[1:].replace(":", "-").lower(), "src", "dst",
                      "/E", mode, *quiet, files=files, directories=directories,
                      watch=["src", "dst"])

    yield batch("robocopy", "job.round-trip",
                'robocopy src dst *.txt /XF ignore.txt /R:0 /W:0 /NJH /NJS /NDL /NFL /NP /SAVE:demo /QUIT '
                ' & robocopy /JOB:demo /NJH /NJS /NDL /NFL /NP',
                files={"src/a.txt": "included", "src/ignore.txt": "excluded", "src/b.dat": "unselected"},
                watch=["dst"], comparison="robocopy-job")

    yield utility("robocopy", "metadata.timestamps", "src", "dst", "/E", "/DCOPY:DAT", *quiet,
                  files={"src/deep/a.txt": "timestamped"}, directories=["src/deep"],
                  mtimes={"src/deep/a.txt": 1704153600, "src/deep": 1704067200},
                  watch=["dst"], watch_mtime=["dst/deep/a.txt", "dst/deep"])

    for name, flags in (("copy", []), ("skip", ["/COPY:DATX"])):
        yield utility("robocopy", f"metadata.ads-{name}", "src", "dst", *flags, *quiet,
                      files={"src/a.txt": "file"}, streams={"src/a.txt:note": "stream"},
                      watch_streams=["src/a.txt:note", "dst/a.txt:note"],
                      watch=["dst"], requires_windows=True)
    yield utility("robocopy", "metadata.archive-reset", "src", "dst", "/M", *quiet,
                  files={"src/a.txt": "file"}, archive_flags=["src/a.txt", "dst/a.txt"],
                  watch=["dst"], requires_windows=True)

    for name, flags in (("replace-readonly", []), ("move-over-readonly", ["/MOV"])):
        yield utility("robocopy", f"metadata.{name}", "src", "dst", *flags, *quiet,
                      files={"src/a.txt": "source", "dst/a.txt": "target"},
                      mtimes={"src/a.txt": 1704153600, "dst/a.txt": 1704067200},
                      readonly=["dst/a.txt"], watch=["src", "dst"])

    for case, command, granted in (
        ("copy", ["/SEC"], ["src/a.txt"]),
        ("preserve-destination", [], ["dst/a.txt"]),
    ):
        yield utility("robocopy", f"security.{case}", "src", "dst", *command, *quiet,
                      files={"src/a.txt": "source", "dst/a.txt": "target"},
                      mtimes={"src/a.txt": 1704153600, "dst/a.txt": 1704067200},
                      grant_builtin_users_read=granted, watch_builtin_users_read=["src/a.txt", "dst/a.txt"],
                      watch=["dst"], requires_windows=True)

    stock = '"%SystemRoot%\\System32\\robocopy.exe"'
    for name, save, load in (("stock-loads", "robocopy", stock), ("stock-saves", stock, "robocopy")):
        yield batch("robocopy", f"job.{name}",
                    f'{save} "source tree" "dest tree" "file name.txt" /R:0 /W:0 /SAVE:demo /QUIT >nul'
                    f' & {load} /JOB:demo {" ".join(quiet)}',
                    files={"source tree/file name.txt": "selected", "source tree/other.txt": "unselected"},
                    watch=["dest tree"], comparison="robocopy-job", requires_windows=True)

    for name, options in (
        ("completed", []),
        ("oem", ["/NP"]),
        ("unicode-redirected", ["/UNICODE"]),
    ):
        yield utility("robocopy", f"report.{name}", "src", "dst", *options,
                      "/NDL", "/NJH", "/NJS", "/R:0", "/W:0",
                      files={"src/résumé€.txt": "source"}, watch=["dst"])
