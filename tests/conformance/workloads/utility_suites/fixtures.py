"""Case builders shared by the standalone utility suites."""

from base64 import b64encode


def _case(command, name, *, files=None, binary=None, stdin=None, **fields):
    case = {
        "id": f"{command}-torture.{name}",
        "suite": command,
        "covers": [command.upper()],
        **({"windows_bytes": True} if command in ("comp", "fc", "sort") else {}),
        **fields,
    }
    if files:
        case["files"] = files
    if binary:
        case["files_base64"] = {name: b64encode(data).decode("ascii") for name, data in binary.items()}
    if stdin is not None:
        case["stdin_base64"] = b64encode(stdin).decode("ascii")
    return case


def batch(command, name, line, **fields):
    return _case(command, name, invocation="batch", script=[line, "exit /b %errorlevel%"], **fields)


def utility(command, name, *args, **fields):
    return _case(command, name, invocation="utility", direct=[command, *args], **fields)
