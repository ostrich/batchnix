"""Standalone Windows comparisons for commands with interacting options."""

from . import copy, dir, fc, forfiles, sort, xcopy

SUITES = {
    "copy": copy.cases,
    "xcopy": xcopy.cases,
    "fc": fc.cases,
    "sort": sort.cases,
    "forfiles": forfiles.cases,
    "dir": dir.cases,
}
