"""Standalone Windows comparisons for commands with interacting options."""

from . import attrib, comp, copy, dir, fc, forfiles, robocopy, sort, xcopy

SUITES = {
    "attrib": attrib.cases,
    "comp": comp.cases,
    "copy": copy.cases,
    "xcopy": xcopy.cases,
    "fc": fc.cases,
    "robocopy": robocopy.cases,
    "sort": sort.cases,
    "forfiles": forfiles.cases,
    "dir": dir.cases,
}
