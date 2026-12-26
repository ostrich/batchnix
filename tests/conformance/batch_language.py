#!/usr/bin/env python3
"""Compare finite batch programs with stock CMD in isolated workspaces."""

from workloads import language
from workloads.isolated.runner import main

if __name__ == "__main__":
    raise SystemExit(main(language, __doc__))
