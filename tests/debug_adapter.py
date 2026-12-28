"""Drive the real stdio adapter in a disposable directory, with and without a terminal."""
import argparse
import json
import os
from pathlib import Path
from queue import Queue, Empty
import subprocess
import tempfile
import threading


class Client:
    def __init__(self, binary, directory):
        self.process = subprocess.Popen([binary, "--dap"], cwd=directory, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.worker = None
        self.sequence = 0
        self.messages = Queue()
        self.pending = []
        self.output = ""
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        stream = self.process.stdout
        while header := stream.readline():
            size = int(header.split(b":")[1])
            assert stream.readline() == b"\r\n"
            self.messages.put(json.loads(stream.read(size)))
        self.messages.put(None)

    def send(self, **message):
        self.sequence += 1
        data = json.dumps(dict(seq=self.sequence, **message), ensure_ascii=False).encode()
        self.process.stdin.write(f"Content-Length: {len(data)}\r\n\r\n".encode() + data)
        self.process.stdin.flush()
        return self.sequence

    def wait(self, **fields):
        while True:
            for i, message in enumerate(self.pending):
                if all(message.get(k) == v for k, v in fields.items()):
                    return self.pending.pop(i)
            try:
                message = self.messages.get(timeout=10)
            except Empty:
                raise AssertionError((fields, self.pending)) from None
            assert message, (fields, self.pending)
            if message.get("event") == "output":
                self.output += message["body"]["output"]
            else:
                self.pending.append(message)

    def request(self, command, success=True, **arguments):
        seq = self.send(type="request", command=command, arguments=arguments)
        response = self.wait(request_seq=seq)
        assert response["success"] is success, response
        return response.get("body")

    def close(self):
        self.process.stdin.close()
        for process in [self.process, self.worker]:
            if process:
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise


def exercise(binary, root, terminal):
    script = root / "debug case.cmd"
    script.write_bytes(b"@echo off\r\nset name=original\r\ncall :step\r\necho %name%\r\nexit /b 7\r\n:step\r\nset name=changed\r\nexit /b 0\r\n")
    client = Client(binary, root)
    try:
        client.request("initialize", adapterID="batchnix", supportsRunInTerminalRequest=True)
        launch = client.send(type="request", command="launch", arguments=dict(
            program=str(script), noConfig=True, cwd=str(root), args=["a & b"], stopOnEntry=True,
            console="integratedTerminal" if terminal else "internalConsole"))
        if terminal:
            reverse = client.wait(command="runInTerminal")
            args = reverse["arguments"]
            assert Path(args["args"][0]).samefile(binary)
            assert args["args"][1] == "--debug-worker" and len(args["args"]) == 3
            client.worker = subprocess.Popen(args["args"], env={**os.environ, **args["env"]}, cwd=root,
                                             stdout=subprocess.PIPE, stdin=subprocess.DEVNULL)
            client.send(type="response", request_seq=reverse["seq"], command="runInTerminal", success=True)
        client.wait(event="initialized")
        client.request("setBreakpoints", source=dict(path=str(script)), breakpoints=[dict(line=3)])
        client.request("configurationDone")
        assert client.wait(request_seq=launch)["success"]
        assert client.wait(event="stopped")["body"]["reason"] == "entry"
        client.request("continue", threadId=1)
        assert client.wait(event="stopped")["body"]["reason"] == "breakpoint"
        client.request("stepIn", threadId=1)
        client.wait(event="stopped")
        frames = client.request("stackTrace", threadId=1)["stackFrames"]
        assert [frame["line"] for frame in frames] == [7, 3], frames
        frame = frames[0]["id"]
        scopes = client.request("scopes", frameId=frame)["scopes"]
        ref = next(s["variablesReference"] for s in scopes if s["name"] == "Environment")
        env = client.request("variables", variablesReference=ref)["variables"]
        assert not any(v["name"] == "BATCHNIX_DAP_SESSION" for v in env)
        client.request("evaluate", False, expression="exec echo bad >leak", frameId=frame, context="hover")
        assert not (root / "leak").exists()
        client.request("setVariable", variablesReference=ref, name="name", value="edited")
        assert client.request("evaluate", expression="%name%", frameId=frame, context="watch")["result"] == "edited"
        client.request("evaluate", expression="exec! set name=live", frameId=frame, context="repl")
        assert client.request("evaluate", expression="name", frameId=frame, context="hover")["result"] == "live"
        data = client.request("dataBreakpointInfo", variablesReference=ref, name="name")
        client.request("setDataBreakpoints", breakpoints=[dict(dataId=data["dataId"])])
        client.request("continue", threadId=1)
        assert client.wait(event="stopped")["body"]["reason"] == "data breakpoint"
        client.request("variables", False, variablesReference=ref)
        frame = client.request("stackTrace", threadId=1)["stackFrames"][0]["id"]
        scopes = client.request("scopes", frameId=frame)["scopes"]
        expansion = next(s["variablesReference"] for s in scopes if s["name"] == "Expansion")
        values = client.request("variables", variablesReference=expansion)["variables"]
        assert {v["name"]: v["value"] for v in values}.get("Ready") == "set name=changed", values
        client.request("continue", threadId=1)
        assert client.wait(event="exited")["body"]["exitCode"] == 7
        client.wait(event="terminated")
        output = client.worker.stdout.read().decode() if terminal else client.output
        assert output.strip() == "changed", output
    finally:
        client.close()


def console_controls(binary, root):
    """Logpoints are printable, editor variables and script output stay literal."""
    script = root / "controls.cmd"
    script.write_bytes(b'@echo off\r\nset "wipe=\x1b[2J"\r\necho %wipe%board\r\n')
    client = Client(binary, root)
    try:
        client.request("initialize", adapterID="batchnix")
        launch = client.send(type="request", command="launch",
                             arguments=dict(program=str(script), noConfig=True))
        client.wait(event="initialized")
        client.request("setBreakpoints", source=dict(path=str(script)),
                       breakpoints=[dict(line=3, logMessage="value={wipe}"), dict(line=3)])
        client.request("configurationDone")
        assert client.wait(request_seq=launch)["success"]
        client.wait(event="stopped")
        assert r"value=\x1b[2J" in client.output and "\x1b" not in client.output, repr(client.output)
        result = client.request("evaluate", expression="wipe", context="watch")
        assert result["result"] == "\x1b[2J", result
        client.request("continue", threadId=1)
        client.wait(event="terminated")
        assert "\x1b[2Jboard" in client.output, repr(client.output)
    finally:
        client.close()


def reloaded_breakpoints(binary, root, *, via_symlink=False):
    """Repeated CALLs should only notify the editor when verification changes."""
    parent = root / "parent.cmd"
    child = root / "child.cmd"
    editor_path = child
    if via_symlink:
        # The editor opened the directory through a link. CALL uses the
        # working directory, and child.cmd doesn't exist at setup time.
        alias = root / "link"
        alias.symlink_to(".", target_is_directory=True)
        editor_path = alias / child.name
    versions = ["echo first", "echo first", "echo second", "rem skipped", "echo first", "echo first"]
    parent.write_text("@echo off\n" + "call child.cmd\n" * len(versions) + "exit /b 0\n")
    client = Client(binary, root)
    try:
        client.request("initialize", adapterID="batchnix")
        launch = client.send(type="request", command="launch",
                             arguments=dict(program=str(parent), noConfig=True))
        client.wait(event="initialized")
        # Stop in the caller so each rewrite happens between invocations.
        client.request("setFunctionBreakpoints", breakpoints=[dict(name="call")])
        source = dict(path=str(editor_path))
        points = [dict(line=2, logMessage="entered child"), dict(line=99)]
        line, missing = client.request("setBreakpoints", source=source, breakpoints=points)["breakpoints"]
        assert not line["verified"] and not missing["verified"]
        client.request("configurationDone")
        assert client.wait(request_seq=launch)["success"]
        for i, version in enumerate(versions):
            client.wait(event="stopped")
            if i == len(versions) - 1:
                # Replacing the list after reverting the file must use its
                # current contents. The reply already verifies both points.
                reply = client.request("setBreakpoints", source=source, breakpoints=points)
                assert [p["verified"] for p in reply["breakpoints"]] == [True, False], reply
                if via_symlink:
                    # Switching to the host path must replace the logpoint,
                    # or the final CALL will log twice.
                    client.request("setBreakpoints", source=dict(path=str(child.resolve())), breakpoints=points)
            child.write_text("@echo off\n" + version + "\n")
            client.request("continue", threadId=1)
        client.wait(event="terminated")
        changes = [m["body"]["breakpoint"] for m in client.pending if m.get("event") == "breakpoint"]
        assert [(p["id"], p["verified"]) for p in changes] == [
            (line["id"], True), (missing["id"], False), (line["id"], False), (line["id"], True)
        ], changes
        assert client.output.count("entered child") == 5, client.output
    finally:
        client.close()


def command_locations(binary, root):
    """Only verify positions that can stop, including commands inside loops."""
    script = root / "locations.cmd"
    script.write_text(
        "@echo off\n"
        "for %%p in (\n"
        "    one\n"
        "    two\n"
        ") do (\n"
        "    for /f %%a in (\"%%p\") do (\n"
        "        echo %%a\n"
        "    )\n"
        ")\n"
        "echo end\n"
    )
    client = Client(binary, root)
    try:
        client.request("initialize", adapterID="batchnix")
        launch = client.send(type="request", command="launch",
                             arguments=dict(program=str(script), noConfig=True, stopOnEntry=True))
        client.wait(event="initialized")
        source = dict(path=str(script))
        points = [dict(line=line, logMessage=f"hit-{line}") for line in range(1, 11)]
        points += [dict(line=7, column=1), dict(line=7, column=9)]
        pending = client.request("setBreakpoints", source=source, breakpoints=points)["breakpoints"]
        client.request("configurationDone")
        assert client.wait(request_seq=launch)["success"]
        client.wait(event="stopped")
        changes = [m["body"]["breakpoint"] for m in client.pending if m.get("event") == "breakpoint"]
        verified = {p["id"]: p["verified"] for p in changes}
        expected = [True, True, False, False, False, True, True, False, False, True, False, True]
        assert [verified[p["id"]] for p in pending] == expected, changes
        bound = client.request("setBreakpoints", source=source, breakpoints=points)["breakpoints"]
        assert [p["verified"] for p in bound] == expected, bound
        for _ in range(2):
            client.request("continue", threadId=1)
            assert client.wait(event="stopped")["body"]["hitBreakpointIds"] == [bound[-1]["id"]]
            frame = client.request("stackTrace", threadId=1)["stackFrames"][0]
            assert (frame["line"], frame["column"]) == (7, 9), frame
        client.request("continue", threadId=1)
        client.wait(event="terminated")
        assert client.output.count("hit-7") == 2, client.output
    finally:
        client.close()


def interrupt(binary, root):
    """Pause a running interpreter, then disconnect with work still pending."""
    client = Client(binary, root)
    try:
        client.request("initialize", adapterID="batchnix", linesStartAt1=False, columnsStartAt1=False)
        command = "(for /l %i in (1,1,10000000) do echo %i>nul) & echo bad>unexpected"
        launch = client.send(type="request", command="launch",
                             arguments=dict(command=command, noConfig=True, stopOnEntry=True))
        client.wait(event="initialized")
        client.request("configurationDone")
        assert client.wait(request_seq=launch)["success"]
        client.wait(event="stopped")
        frame = client.request("stackTrace", threadId=1)["stackFrames"][0]
        assert (frame["line"], frame["column"]) == (0, command.index("for")), frame
        source = client.request("source", sourceReference=frame["source"]["sourceReference"])
        assert source["content"] == command
        client.request("continue", threadId=1)
        client.request("pause", threadId=1)
        assert client.wait(event="stopped")["body"]["reason"] == "pause"
        client.request("disconnect", terminateDebuggee=True)
        assert client.wait(event="exited")["body"]["exitCode"] == 130
        client.wait(event="terminated")
        assert not (root / "unexpected").exists()
    finally:
        client.close()


def pipeline(binary, root):
    """Both halves of a pipe can be inspected and resumed separately."""
    client = Client(binary, root)
    try:
        client.request("initialize", adapterID="batchnix")
        launch = client.send(type="request", command="launch", arguments=dict(
            command='echo hello|find "hello"&echo end', noConfig=True, stopOnEntry=True))
        client.wait(event="initialized")
        client.request("configurationDone")
        assert client.wait(request_seq=launch)["success"]
        client.wait(event="stopped")
        client.request("stepIn", threadId=1)
        workers = [client.wait(event="stopped")["body"]["threadId"] for _ in range(2)]
        assert sorted(workers) == [2, 3]
        threads = client.request("threads")["threads"]
        assert {t["name"] for t in threads} == {"main", "pipeline 1", "pipeline 2"}
        client.request("continue", threadId=2, singleThread=True)
        assert client.request("stackTrace", threadId=3)["stackFrames"][0]["column"] == 12
        client.request("continue", threadId=3)
        client.wait(event="terminated")
        assert client.output.splitlines() == ["hello", "end"], client.output
    finally:
        client.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    for terminal in [False, True]:
        with tempfile.TemporaryDirectory() as directory:
            exercise(args.binary.resolve(), Path(directory), terminal)
    with tempfile.TemporaryDirectory() as directory:
        console_controls(args.binary.resolve(), Path(directory))
        command_locations(args.binary.resolve(), Path(directory))
        reloaded_breakpoints(args.binary.resolve(), Path(directory))
        pipeline(args.binary.resolve(), Path(directory))
        interrupt(args.binary.resolve(), Path(directory))
    if os.name == "posix":
        with tempfile.TemporaryDirectory() as directory:
            reloaded_breakpoints(args.binary.resolve(), Path(directory), via_symlink=True)
    print("PASS debugger DAP consoles, worker stepping, pause and disconnect")
