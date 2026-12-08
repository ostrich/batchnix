"""DIR wildcard translation, ordering, attributes, and DIRCMD precedence."""

from itertools import product

from .fixtures import batch


def cases():
    files = {
        "tree/Z.log": "1",
        "tree/alpha.txt": "size four",
        "tree/ALPHA.dat": "six",
        "tree/alpha": "",
        "tree/archive.tar.gz": "1234",
        "tree/two spaces.txt": "size two",
        "tree/read only.txt": "readonly",
        "tree/.dot": "dot",
        "tree/deep/a.txt": "nested\r\n",
        "tree/deep/.secret": "dot file",
        "tree/deep/child/test.log": "more",
        "tree/empty/match.txt": "",
    }
    mtimes = {name: 1704067200 + (index % 3) * 86400 for index, name in enumerate(files)}
    attrs = {
        "files": files,
        "mtimes": mtimes,
        "directories": ["tree/deep/empty"],
        "readonly": ["tree/read only.txt"],
    }
    for (label, mask), (filter_name, only) in product(
        (
            ("dot-star", "*.*"),
            ("star-dot", "*."),
            ("123", "?.*"),
            ("prefix", "a*.?xt"),
            ("suffix", "*.txt"),
            ("long-suffix", "*.tar.gz"),
            ("literal-dot", ".dot"),
            ("no-match", "*.zzz"),
        ),
        (("all", "/A"), ("files", "/A:-D"), ("dirs", "/A:D")),
    ):
        yield batch(
            "dir", f"wildcard.{label}-{filter_name}", f'dir /B /O:N {only} "tree\\{mask}"', **attrs
        )
    for label, order in (
        ("name", "N"),
        ("name-reversed", "-N"),
        ("group-name", "GN"),
        ("group-last", "-GN"),
        ("date-name", "DN"),
        ("size-name", "SN"),
        ("extension-name", "EN"),
        ("group-size", "GSN"),
        ("reverse-extension", "-EN"),
        ("reverse-date", "-DN"),
    ):
        fields = attrs
        if order.endswith("DN"):
            fields = {**attrs, "mtimes": {**mtimes, "tree/deep": 1704326400, "tree/empty": 1704412800}}
        yield batch("dir", f"ordering.{label}", f"dir /A /B /O:{order} tree\\*", **fields)
    for label, option, env in (
        ("readonly", "/A:R", ""),
        ("without-readonly", "/A:-R", ""),
        ("without-hidden-dirs", "/A:D-H", ""),
        ("with-hidden", "/A:H", ""),
        ("without-hidden", "/A:-H", ""),
        ("recursive-files", "/S /A:-D", ""),
        ("recursive-dirs", "/S /A:D", ""),
        ("recursive-overrides", "/-S /O:-N", "/S /B /O:N"),
        ("default-overrides", "/-B /O:N", "/B /O:-N"),
        ("attribute-overrides", "/A:-D", "/A:D /B"),
    ):
        fields = dict(attrs, env={"DIRCMD": env})
        if label == "default-overrides":
            fields["comparison"] = "dir-listing"
        yield batch("dir", f"attributes.{label}", f"dir /B {option} tree\\*", **fields)
    for label, option in (
        ("wide", "/A /W"),
        ("wide-vertical", "/A /D"),
        ("long-lower", "/A /N /L /4"),
        ("mtime", "/A:-D /T:W /O:DN"),
        ("no-thousands", "/A /-C /O:SN"),
    ):
        yield batch(
            "dir", f"display.{label}", f"dir {option} tree\\*", comparison="dir-listing", **attrs
        )
    for label, options, operand in (
        ("recursive-totals", "/S /A:-D /O:N", r"tree\*.txt"),
        ("recursive-directories", "/S /A:D /D /-C", r"tree\*"),
        ("empty", "/W", r"tree\*.zzz"),
        ("empty-recursive", "/S /D", r"tree\*.zzz"),
    ):
        yield batch(
            "dir", f"display.results-{label}", f"dir {options} {operand}",
            comparison="dir-listing", **attrs,
        )
    for option, count in product(("W", "D"), (9, 10, 11)):
        # An eight-character stride fills an 80-column row with ten entries.
        names = [f"{i:02}" for i in range(count - 1)] + ["xxxxx"]
        yield batch(
            "dir",
            f"display.wide-boundary-{option.lower()}-{count}",
            f"dir /{option} /A:-D /O:N tree",
            files={f"tree/{name}": "x" for name in names},
            comparison="dir-listing",
        )
