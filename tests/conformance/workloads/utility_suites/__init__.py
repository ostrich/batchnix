"""Standalone Windows comparisons for commands with interacting options."""

from . import copy, dir, fc, forfiles, robocopy, sort, xcopy

SUITES = {
    "copy": copy.cases,
    "xcopy": xcopy.cases,
    "fc": fc.cases,
    "robocopy": robocopy.cases,
    "sort": sort.cases,
    "forfiles": forfiles.cases,
    "dir": dir.cases,
}
