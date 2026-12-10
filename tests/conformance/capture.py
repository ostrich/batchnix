"""Invoke candidate and reference processes and retain failed workload fixtures."""

import base64
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time
from contextlib import contextmanager

from fixtures import HERE, environment, prepare
from observations import collect_observation, encoded, normalize_observation
from workloads.torture.fixture import reference_satisfies_contract
from workspace import NATIVE, fixture_path, workspace


def prepare_invocation(workspace_root, case, candidate, use_reference):
    system = Path(os.environ["SystemRoot"]) / "System32" if use_reference else None
    # Run stock utilities by absolute path to keep the reference independent of
    # PATH, bundled command discovery, and CMD's builtin resolution.
    if case["invocation"] == "utility" and use_reference:
        name, *args = case["direct"]
        program = next((path for extension in (".exe", ".com")
                        if (path := system / (name + extension)).is_file()), None)
        if not program:
            raise FileNotFoundError(f"Windows reference utility {name!r} is missing")
        image = str(program)
        if case.get("batch_quote"):
            return subprocess.list2cmdline([image, *args[:-1]]) + f' "{args[-1]}"'
        return [image, *args]
    if case["invocation"] == "utility":
        name, *args = case["direct"]
        line = case.get("candidate_line") or name + "".join(f' "{arg}"' for arg in args)
        return [str(candidate), "/C", line]
    if "script_file" in case:
        source = fixture_path(HERE / "scripts", case["script_file"])
        script = workspace_root / source.name
        script.write_bytes(source.read_bytes().replace(b"\r\n", b"\n").replace(b"\n", b"\r\n"))
    else:
        script = workspace_root / "probe.cmd"
        script.write_bytes(("@echo off\r\n" + "\r\n".join(case["script"]) + "\r\n").encode())
    args = case.get("args", [])
    if use_reference:
        return [str(system / "cmd.exe"), "/D", "/E:ON", "/V:OFF", "/C", script.name, *args]
    return [str(candidate), script.name, *args]


def retain_failed_workspace(workspace_root, case, observation, invocation):
    directory = os.environ.get("BATCHNIX_STRESS_FAILURES")
    if directory:
        Path(directory).mkdir(parents=True, exist_ok=True)
    saved = Path(tempfile.mkdtemp(prefix=case["id"] + "-", dir=directory))
    shutil.copytree(workspace_root, saved / "fixture")
    (saved / "observation.json").write_text(json.dumps(observation, indent=2) + "\n", encoding="utf-8")
    (saved / "invocation.json").write_text(json.dumps(invocation, indent=2) + "\n", encoding="utf-8")
    (saved / "case.json").write_text(json.dumps(case, indent=2) + "\n", encoding="utf-8")
    print(f"Retained {case['id']} at {saved}", flush=True)


def matches_workload_expectation(case, result):
    if case.get("contract") == "release":
        return reference_satisfies_contract(case, result)
    if "stress" not in case:
        return True
    spec = case["stress"]
    status = spec["status"]
    stops = [line for line in result.get("stdout", "").splitlines() if line.startswith("CHECKPOINT 9")]
    expected_stop = f"CHECKPOINT {spec['checkpoint']} "
    effects = result.get("artifacts", {})
    work = (effects.get("work") or {}).get("tree", {})
    nested = {"bytes": encoded(b"nested=[row0000]\r\n")} if spec["records"] else None
    return (result.get("exit") == status and len(stops) == 1 and stops[0].startswith(expected_stop)
            and (effects.get("published") is not None) == (status == 0)
            and "stage" not in work and work.get("nested result.txt") == nested)


@contextmanager
def console_output_page(page):
    if not NATIVE or page is None:
        yield
        return

    import ctypes

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    previous = kernel.GetConsoleOutputCP()
    allocated = previous == 0
    if allocated and not kernel.AllocConsole():
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        if not kernel.SetConsoleOutputCP(page):
            raise ctypes.WinError(ctypes.get_last_error())
        yield
    finally:
        if allocated:
            restored = kernel.FreeConsole()
        else:
            restored = kernel.SetConsoleOutputCP(previous)
        if not restored:
            raise ctypes.WinError(ctypes.get_last_error())


def run_process(invocation, workspace_root, env, timeout, stdin=b""):
    # A blocked pipeline can outlive its launching shell. Own the test
    # process group so a deadline also releases descendants and their pipes.
    group = {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if NATIVE else {"start_new_session": True}
    with subprocess.Popen(invocation, cwd=workspace_root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, **group) as child:
        try:
            stdout, stderr = child.communicate(input=stdin, timeout=timeout)
        except subprocess.TimeoutExpired:
            if NATIVE:
                taskkill = Path(os.environ["SystemRoot"]) / "System32/taskkill.exe"
                try:
                    subprocess.run([str(taskkill), "/F", "/T", "/PID", str(child.pid)],
                                   stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL, timeout=5)
                except subprocess.TimeoutExpired:
                    pass
                child.kill()
            else:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            raise
    return subprocess.CompletedProcess(invocation, child.returncode, stdout, stderr)


def observe(case, candidate=None, *, programs, use_reference=False, expected=None, recording=False):
    with workspace() as workspace_root:
        retain = "stress" in case or case.get("suite", "standard") != "standard"
        prepare(workspace_root, case, programs)
        invocation = prepare_invocation(workspace_root, case, candidate, use_reference)
        started_at = time.monotonic()
        try:
            env = environment(workspace_root, case)
            if "terminal_keys" in case:
                from console.pager import run_pager

                return run_pager(invocation, workspace_root, env, case["terminal_keys"]), invocation
            stdin = (base64.b64decode(case["stdin_base64"]) if "stdin_base64" in case
                     else case.get("stdin", "").encode())
            with console_output_page(case.get("console_output_page")):
                result = run_process(invocation, workspace_root, env, case.get("timeout", 8), stdin)
        except subprocess.TimeoutExpired:
            if retain:
                retain_failed_workspace(workspace_root, case, {"timeout": True}, invocation)
            return {"timeout": True}, invocation
        elapsed_seconds = time.monotonic() - started_at
        observation = collect_observation(workspace_root, case, result)
        if retain:
            print(f"{case['id']} {elapsed_seconds:.3f}s, stdout {len(result.stdout)} B, "
                  f"stderr {len(result.stderr)} B", flush=True)
            if ((recording and not matches_workload_expectation(case, observation))
                    or (expected is not None
                        and normalize_observation(case, observation) != normalize_observation(case, expected))):
                retain_failed_workspace(workspace_root, case, observation, invocation)
        return observation, invocation
