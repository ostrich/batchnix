"""Run editor integrations without changing the user's editor profiles."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def smoke(args, editor):
    with tempfile.TemporaryDirectory() as temp:
        cwd = Path(temp)
        (cwd / "probe.cmd").write_bytes(b"@echo off\r\necho done>result.txt\r\n")
        env = dict(os.environ, BATCHNIX_ROOT=str(ROOT),
                   PATH=str(args.binary.resolve().parent) + os.pathsep + os.environ["PATH"])
        if editor == "nvim":
            env.update(NVIM_DAP=str(args.nvim_dap.resolve()), XDG_STATE_HOME=temp, XDG_CACHE_HOME=temp)
            cmd = ["nvim", "--headless", "-u", "NONE", "-i", "NONE", "-l", ROOT / "tests/editors/neovim.lua"]
        else:
            cmd = ["code", "--user-data-dir", cwd / "profile", "--extensions-dir", cwd / "extensions",
                   "--disable-workspace-trust", "--disable-gpu", "--skip-welcome",
                   f"--extensionDevelopmentPath={ROOT / 'editors/vscode'}",
                   f"--extensionTestsPath={ROOT / 'tests/editors/vscode.js'}", "--wait", cwd]
        subprocess.run(cmd, cwd=cwd, env=env, timeout=70, check=True)
        assert (cwd / "result.txt").read_text().strip() == "done"
        if editor == "code":
            assert (cwd / "verified.txt").read_text() == "1,2"
            print("PASS VS Code debugger")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--nvim-dap", type=Path, required=True)
    args = parser.parse_args()
    for editor in ("nvim", "code"):
        smoke(args, editor)
