"""Install project-owned scripts and native fixture programs."""

import os
import shutil
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Optional

from workspace import fixture_path
from .stress.fixture import manifest
from .torture import fixture as torture

WORKLOAD_ROOT = Path(__file__).resolve().parent


def install(root, source, name, *, executable=False):
    destination = fixture_path(root, name)
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)
    if executable:
        destination.chmod(0o700)


@dataclass(frozen=True)
class Program:
    source: str
    override: str
    destinations: tuple[str, ...]


@dataclass(frozen=True)
class Workload:
    scripts: tuple[tuple[str, str], ...] = ()
    program: Optional[Program] = None
    input_sources: tuple[str, ...] = ()
    prepare: Optional[Callable] = None
    configure: Optional[Callable] = None

    @property
    def sources(self):
        return (tuple(source for source, _ in self.scripts)
                + ((self.program.source,) if self.program else ())
                + self.input_sources)


def prepare_stress(root, case, _program):
    folder = root / "input data"
    folder.mkdir()
    (folder / "manifest.txt").write_bytes(manifest(case["stress"]))


def configure_tools(root, env, _case):
    env["PATH"] = str(root / "fixture tools") + os.pathsep + env["PATH"]


def configure_stress(root, env, case):
    configure_tools(root, env, case)
    stress = case["stress"]
    env.update(
        STRESS_PIPE="early" if stress["mode"] == "early" else "all",
        STRESS_FAIL="1" if stress["mode"] == "fail" else "0",
        STRESS_DEPTH=str(stress["depth"]),
    )


START = Program("start/start_probe.rs", "BATCHNIX_START_FIXTURE",
                ("tool files/start probe.exe", "start-probe.exe"))

WORKLOADS = {
    "start": Workload(program=START),
    "stress": Workload(
        (("stress/stage.cmd", "script files/stage.cmd"),
         ("stress/bridge.cmd", "script files/bridge.cmd")),
        Program("stress/probe.rs", "BATCHNIX_STRESS_FIXTURE", ("fixture tools/probe tool.exe",)),
        input_sources=("stress/fixture.py",), prepare=prepare_stress, configure=configure_stress,
    ),
    "torture": Workload(
        (("torture/release.cmd", "release.cmd"),
         ("torture/audit.cmd", "batch tools/audit.cmd"),
         ("torture/audit.bat", "batch tools/audit.bat")),
        Program("torture/audit.rs", "BATCHNIX_TORTURE_FIXTURE", ("native tools/audit.exe",)),
        input_sources=("torture/fixture.py",), prepare=torture.prepare, configure=torture.configure,
    ),
}
