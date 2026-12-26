"""Reference recording is restricted to a disposable VirtualBox guest."""

import ctypes
import os
from pathlib import Path
import re
import subprocess
import tempfile

from .worker import observe


def require_no_shares(output, returncode=0):
    # Absence of a drive letter does not rule out a UNC-accessible share.
    # VBoxControl 7.2 returns 1 even on a successful, empty listing.
    # Accept that status only with the explicit empty-list response.
    empty = output.rstrip().endswith("No Shared Folders available.")
    if (returncode != 0 and not (returncode == 1 and empty)
            or re.findall(r"(?m)^Shared Folder mappings \(([0-9]+)\):\s*$", output) != ["0"]):
        raise RuntimeError("Cannot verify zero VirtualBox shared folders")


def check_session(system, *, elevated, allow_elevated, allow_network):
    if elevated and not allow_elevated:
        raise RuntimeError("Elevated recording requires --allow-elevated")
    # SSH needs a live adapter. It never needs a mapped drive or SMB share.
    shell = system / "WindowsPowerShell/v1.0/powershell.exe"
    check = ("$ErrorActionPreference='Stop'; "
             "if ((Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=4') -or "
             "(Get-SmbMapping)) {Write-Output mapped; exit 0}; ")
    if not allow_network:
        check += "if (Get-NetAdapter | Where-Object Status -eq Up) {Write-Output online; exit 0}; "
    state = subprocess.check_output([shell, "-NoProfile", "-NonInteractive", "-Command",
                                     check + "Write-Output clear"], text=True, timeout=30).strip()
    if state == "online":
        raise RuntimeError("Active networking requires --allow-network")
    if state != "clear":
        raise RuntimeError("Cannot verify absence of mapped drives and SMB shares")


def preflight(*, allow_elevated=False, allow_network=False):
    if os.name != "nt":
        raise RuntimeError("Reference recording requires a disposable Windows VM")
    system = Path(os.environ["SystemRoot"]) / "System32"
    control = system / "VBoxControl.exe"
    listing = subprocess.run([control, "sharedfolder", "list"], capture_output=True,
                             text=True, timeout=10)
    require_no_shares(listing.stdout, listing.returncode)
    check_session(system, elevated=ctypes.windll.shell32.IsUserAnAdmin(),
                  allow_elevated=allow_elevated, allow_network=allow_network)
    temp = Path(tempfile.gettempdir()).resolve(strict=True)
    if ctypes.windll.kernel32.GetDriveTypeW(temp.anchor) != 3:
        raise RuntimeError("Reference workspace must be on a fixed local disk")
    return system, temp


class Reference:
    def __init__(self, *, allow_elevated=False, allow_network=False):
        self.system, self.temp = preflight(allow_elevated=allow_elevated, allow_network=allow_network)

    def observe(self, line):
        with tempfile.TemporaryDirectory(dir=self.temp) as directory:
            env = {"SystemRoot": str(self.system.parent), "PATH": str(self.system),
                   "TEMP": directory, "TMP": directory, "PATHEXT": ".COM;.EXE;.BAT;.CMD",
                   "ComSpec": str(self.system / "cmd.exe")}
            return observe(Path(directory), line, [env["ComSpec"], "/d", "/q", "/c"], env)
