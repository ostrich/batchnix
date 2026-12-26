#!/usr/bin/env python3
"""Record compact switches in a disposable Windows VM and replay offline on Linux."""

from workloads.compact import cases
from workloads.compact.baseline import verify
from workloads.isolated.runner import main

if __name__ == "__main__":
    raise SystemExit(main(cases, __doc__, baseline=verify))
