"""Stock ROBOCOPY selection, status, and directory effects."""

from .fixtures import _case, batch, utility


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
    # A destination-only subtree and its paired parent have different purge rules.
    for name, args in (("mirror", []), ("report-extras", ["/X"])):
        yield utility("robocopy", f"review.purge-{name}", "src", "dst", "/MIR", *args,
                      "/XF", "protected.txt", "/XD", "keep", *quiet,
                      files={"dst/protected.txt": "root", "dst/only/keep/item": "nested",
                             "dst/only/protected.txt": "nested"},
                      directories=["src"], watch=["src", "dst"])
    for name, mask in (("empty", "/NOCOPY"), ("streams-only", "/COPY:X")):
        yield utility("robocopy", f"review.move-{name}", "src", "dst", "/MOV", mask, *quiet,
                      files={"src/a": "source", "dst/a": "old"},
                      mtimes={"src/a": 1704153600, "dst/a": 1704067200}, watch=["src", "dst"])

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

    for name, args, initial, folders in (
        ("extra-beyond-depth", ["/E", "/LEV:2", "/XX"],
         {"dst/paired/extra/keep.txt": "below the boundary"}, ["src/paired"]),
        ("mirror-beyond-depth", ["/MIR", "/LEV:1"],
         {"dst/extra/keep.txt": "below the boundary"}, ["src"]),
        ("top-level-masked-extra", ["*.txt", "/L"],
         {"dst/deep/extra.txt": "outside the file mask"}, ["src"]),
    ):
        yield utility("robocopy", f"depth.{name}", "src", "dst", *args, *quiet,
                      files=initial, directories=folders, watch=["src", "dst"])

    for name, args in (
        ("top-level", []),
        ("file-mask", ["*.txt"]),
        ("depth-limit", ["/E", "/LEV:1"]),
        ("exclude-extras", ["/E", "/XX"]),
        ("mirror", ["/MIR"]),
        ("mirror-dry-run", ["/MIR", "/L"]),
        ("purge", ["/PURGE"]),
        ("verbose-exclude-extras", ["/E", "/V", "/XX"]),
        ("verbose-no-directory-list", ["/MIR", "/V", "/NDL"]),
    ):
        yield utility("robocopy", f"excluded-extra.{name}", "src", "dst", *args,
                      "/XD", "keep", "/NJH", "/NFL", "/NP", "/R:0", "/W:0",
                      files={"dst/keep/local.txt": "preserved"}, directories=["src"],
                      watch=["src", "dst"], comparison="robocopy-report")

    for name, folders in (("paired-parent", ["src/shared"]), ("paired-directory", ["src/shared/keep"])):
        yield utility("robocopy", f"excluded-extra.{name}", "src", "dst", "/MIR", "/XD", "keep",
                      *quiet, files={"dst/shared/keep/local.txt": "preserved"}, directories=folders,
                      watch=["src", "dst"])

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

    for kind, initial in (
        ("file-blocker", {"src/block/child.txt": "source", "dst/block": "file blocker"}),
        ("directory-blocker", {"src/block": "source", "dst/block/child.txt": "directory blocker"}),
    ):
        for operation, args in (
            ("mirror", ["/MIR"]),
            ("mirror-dry-run", ["/MIR", "/L"]),
            ("replace-with-xx", ["/MIR", "/XX"]),
            ("purge-with-xl", ["/MIR", "/XL"]),
            ("masked-mirror", ["*.txt", "/MIR", "/L"]),
        ):
            yield utility("robocopy", f"blockers.{kind}.{operation}", "src", "dst", *args, *quiet,
                          files=initial, watch=["src", "dst"])

        for operation, args in (("mirror-summary", ["/MIR"]), ("mismatch-summary", ["/E"])):
            yield utility("robocopy", f"blockers.{kind}.{operation}", "src", "dst", *args,
                          *(arg for arg in quiet if arg != "/NJS"),
                          files=initial, watch=["src", "dst"], comparison="robocopy-report")

    yield utility("robocopy", "blockers.depth-excluded-source-directory", "src", "dst",
                  "/MIR", "/LEV:1", *quiet,
                  files={"src/block/child": "below the depth limit", "dst/block": "extra file"},
                  watch=["src", "dst"])
    for operation, flags in (("depth-blocked-file", []), ("depth-blocked-file-dry-run", ["/L"])):
        yield utility("robocopy", f"blockers.{operation}", "src", "dst", "/MIR", "/LEV:1",
                      *flags, *quiet, files={"src/block": "source", "dst/block/child": "preserved"},
                      watch=["src", "dst"], comparison="robocopy-report", requires_windows=not flags)

    yield utility("robocopy", "blockers.mirror-with-move", "src", "dst", "/MIR", "/MOVE", *quiet,
                  files={"src/block": "replacement", "dst/block/child.txt": "old directory"},
                  watch=["src", "dst"])
    yield utility("robocopy", "blockers.move-empty-branches", "src", "dst", "/S", "/MOVE", *quiet,
                  files={"src/copy.txt": "moved"}, directories=["src/empty/deep"],
                  watch=["src", "dst"])

    for name, options in (("default", []), ("sizes", ["/BYTES", "/NC"]), ("full", ["/FP", "/V"])):
        yield utility("robocopy", f"report.{name}", "src", "dst", *options, "/NP", "/R:0", "/W:0",
                      files={"src/a.txt": "data"}, watch=["dst"], comparison="robocopy-report")

    yield batch("robocopy", "batch.status", " & ".join([
        'robocopy "source tree" "backup tree" ' + " ".join(quiet) + " && echo zero || echo nonzero",
        "if errorlevel 8 echo failed",
    ]), files={"source tree/a": "file"}, watch=["backup tree"])

    yield _case("robocopy", "batch.stress", invocation="batch", script_file="robostress.cmd",
                watch=[f"robo-work/{tree}" for tree in ("source tree", "backup tree", "moved tree")])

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

    yield _case("robocopy", "review.active-mirror-log", invocation="batch", script=[
        r"robocopy src dst /MIR /LOG:dst\run.log /TEE " + " ".join(quiet),
        'set "copy_status=%errorlevel%"',
        r"if not exist dst\run.log exit /b 9",
        "exit /b %copy_status%",
    ], files={"src/a.txt": "data", "dst/extra.txt": "remove"},
        watch=["dst/a.txt", "dst/extra.txt"], comparison="robocopy-report")

    for name, switch in (("timestamps", "/COPY:T"), ("attributes", "/COPY:A"), ("nocopy", "/NOCOPY")):
        yield utility("robocopy", f"review.metadata-new-{name}", "src", "dst", switch, *quiet,
                      files={"src/a.txt": "source"}, directories=["dst"], watch=["src", "dst"])
    yield utility("robocopy", "review.metadata-move-existing", "src", "dst", "/MOV", "/COPY:T", *quiet,
                  files={"src/a.txt": "source", "dst/a.txt": "destination"},
                  mtimes={"src/a.txt": 1704153600, "dst/a.txt": 1704067200},
                  watch=["src", "dst"], watch_mtime=["dst/a.txt"])

    for name, flags, hidden, readonly in (
        ("hidden", [], ["src/a.txt"], []),
        ("readonly", [], [], ["src/a.txt"]),
        ("add-hidden", ["/A+:H"], [], []),
    ):
        yield utility("robocopy", f"review.attribute-{name}", "src", "dst", *flags, *quiet,
                      files={"src/a.txt": "data"}, hidden=hidden, readonly=readonly,
                      watch=["src", "dst"], watch_attributes=True, requires_windows=True)
    yield utility("robocopy", "review.tweaked", "src", "dst", "/IT", *quiet,
                  files={"src/a.txt": "new", "dst/a.txt": "old"}, hidden=["src/a.txt"],
                  watch=["src", "dst"], watch_attributes=True, requires_windows=True)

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
        yield batch("robocopy", f"review.job-oem-{name}",
                    f'{save} src dst "%ROBO_MASK%" /R:0 /W:0 /SAVE:demo /QUIT >nul'
                    f' & {load} /JOB:demo {" ".join(quiet)}',
                    files={"src/café.txt": "selected", "src/other.txt": "unselected"},
                    env={"ROBO_MASK": "café.txt"}, watch=["dst"],
                    comparison="robocopy-job", requires_windows=True)
    yield utility("robocopy", "review.job-overrides", "/JOB:demo", "src", "dst", *quiet,
                  files={"demo.rcj": "/NOSD\r\n/NODD\r\n", "src/a.txt": "source"},
                  watch=["dst"], comparison="robocopy-job")

    for name, options in (
        ("completed", []),
        ("oem", ["/NP"]),
    ):
        yield utility("robocopy", f"report.{name}", "src", "dst", *options,
                      "/NDL", "/NJH", "/NJS", "/R:0", "/W:0",
                      files={"src/résumé€.txt": "source"}, watch=["dst"])

    # The hosted Windows console can use a different code page from the reference VM.
    # Suppress the file rows so the marker and LF can be compared as exact bytes.
    yield utility("robocopy", "report.unicode-redirected", "src", "dst", "/UNICODE", *quiet,
                  files={"src/résumé€.txt": "source"}, watch=["dst"], raw_bytes=True)
