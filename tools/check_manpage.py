"""Render batchnix(1) and compare its option headings with the built CLI."""

import argparse
from pathlib import Path
import re
import subprocess

PAGE = Path(__file__).resolve().parents[1] / "docs" / "batchnix.1"
OPTION = re.compile(r"(?<!\S)(?:--?[a-z-]+|/[A-Z?](?::[A-Za-z]+)?)(?=[,\s]|$)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    result = subprocess.run(
        ["groff", "-Tascii", "-mdoc", "-ww", PAGE],
        capture_output=True, text=True, check=True,
    )
    if result.stderr:
        raise SystemExit(result.stderr)
    help_text = subprocess.check_output([args.binary.resolve(), "--help"], text=True)
    expected = set(OPTION.findall(help_text))
    # Check mdoc list tags directly. A wrapped paragraph can also start
    # with an option, even if the option's own entry has been removed.
    options = PAGE.read_text().split(".Sh OPTIONS\n", 1)[1].split("\n.Sh ", 1)[0]
    documented = set()
    for tag in re.findall(r"^\.It (.+)$", options, re.MULTILINE):
        heading = tag.replace("Fl Fl ", "--").replace("Fl ", "-")
        documented.update(OPTION.findall(heading))
    if not expected or expected != documented:
        raise SystemExit(f"Missing from manual: {sorted(expected - documented)}\n"
                         f"Missing from help: {sorted(documented - expected)}")
    print(f"batchnix(1) covers all {len(expected)} option spellings")


if __name__ == "__main__":
    main()
