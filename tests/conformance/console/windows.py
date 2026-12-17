"""Windows console transport for the utility smoke tests."""
import ctypes as c
from ctypes import wintypes as w
import msvcrt
import os
import subprocess
import sys
import threading

k = c.WinDLL("kernel32", use_last_error=True)
P = c.c_void_p
SIZE = c.c_size_t


class Coord(c.Structure):
    _fields_ = [("x", c.c_short), ("y", c.c_short)]


class Startup(c.Structure):
    _fields_ = [
        ("cb", w.DWORD), ("reserved", w.LPWSTR), ("desktop", w.LPWSTR), ("title", w.LPWSTR),
        ("x", w.DWORD), ("y", w.DWORD), ("x_size", w.DWORD), ("y_size", w.DWORD),
        ("x_count", w.DWORD), ("y_count", w.DWORD), ("fill", w.DWORD), ("flags", w.DWORD),
        ("show", w.WORD), ("reserved_count", w.WORD), ("reserved_bytes", P),
        ("stdin", w.HANDLE), ("stdout", w.HANDLE), ("stderr", w.HANDLE),
    ]


class StartupEx(c.Structure):
    _fields_ = [("startup", Startup), ("attributes", P)]


class ProcessInfo(c.Structure):
    _fields_ = [("process", w.HANDLE), ("thread", w.HANDLE), ("pid", w.DWORD), ("tid", w.DWORD)]


def bind(name, args, result=w.BOOL):
    function = getattr(k, name)
    function.argtypes = args
    function.restype = result
    return function


create_console = bind("CreatePseudoConsole", [Coord, w.HANDLE, w.HANDLE, w.DWORD, c.POINTER(P)], c.c_long)
close_console = bind("ClosePseudoConsole", [P], None)
init_attributes = bind("InitializeProcThreadAttributeList", [P, w.DWORD, w.DWORD, c.POINTER(SIZE)])
update_attribute = bind("UpdateProcThreadAttribute", [P, w.DWORD, SIZE, P, SIZE, P, P])
delete_attributes = bind("DeleteProcThreadAttributeList", [P], None)
create_process = bind("CreateProcessW", [w.LPCWSTR, w.LPWSTR, P, P, w.BOOL, w.DWORD, P, w.LPCWSTR, c.POINTER(StartupEx), c.POINTER(ProcessInfo)])
wait_process = bind("WaitForSingleObject", [w.HANDLE, w.DWORD], w.DWORD)
exit_code = bind("GetExitCodeProcess", [w.HANDLE, c.POINTER(w.DWORD)])
terminate = bind("TerminateProcess", [w.HANDLE, w.UINT])
close_handle = bind("CloseHandle", [w.HANDLE])
set_ctrl_handler = bind("SetConsoleCtrlHandler", [P, w.BOOL])


def required(result):
    if not result:
        raise c.WinError(c.get_last_error())


class Console:
    def __init__(self, argv, cwd, env, on_output, *, interactive=False, size=None):
        input_read, self.writer = os.pipe()
        self.reader, output_write = os.pipe()
        self.pc = P()
        self.process = None
        self.thread = None
        try:
            if interactive:
                # An SSH process group can inherit Ctrl+C disabled. Children
                # in the owned test console must inherit it enabled.
                required(set_ctrl_handler(None, False))
            rows, columns = size or (24, 120 if interactive else 80)
            result = create_console(Coord(columns, rows), msvcrt.get_osfhandle(input_read),
                                    msvcrt.get_osfhandle(output_write), 0, c.byref(self.pc))
            if result < 0:
                raise OSError(f"CreatePseudoConsole failed: HRESULT 0x{result & 0xffffffff:08x}")
            self._launch(argv, cwd, env)
        except BaseException:
            self.close()
            raise
        finally:
            os.close(input_read)
            os.close(output_write)
        self.thread = threading.Thread(target=self._read, args=(on_output,), daemon=True)
        self.thread.start()

    def _launch(self, argv, cwd, env):
        size = SIZE()
        init_attributes(None, 1, 0, c.byref(size))
        storage = c.create_string_buffer(size.value)
        startup = StartupEx()
        startup.startup.cb = c.sizeof(StartupEx)
        # Null standard handles with STARTF_USESTDHANDLES prevent an SSH
        # parent's redirected stdin/stdout from leaking into the child.
        startup.startup.flags = 0x00000100
        startup.attributes = c.cast(storage, P)
        required(init_attributes(startup.attributes, 1, 0, c.byref(size)))
        try:
            required(update_attribute(startup.attributes, 0, 0x00020016, self.pc, c.sizeof(P), None, None))
            command = c.create_unicode_buffer(subprocess.list2cmdline(argv))
            environment = c.create_unicode_buffer("\0".join(
                f"{key}={value}" for key, value in sorted(env.items(), key=lambda item: item[0].upper())
            ) + "\0\0")
            process = ProcessInfo()
            required(create_process(argv[0], command, None, None, False, 0x00080000 | 0x00000400,
                                    c.cast(environment, P), str(cwd), c.byref(startup), c.byref(process)))
            self.process = process.process
            self.pid = process.pid
            close_handle(process.thread)
        finally:
            delete_attributes(startup.attributes)

    def _read(self, on_output):
        try:
            while chunk := os.read(self.reader, 65536):
                on_output(chunk)
        except OSError:
            pass

    def send(self, keys):
        # ConPTY enables Win32 input mode. Use key records so utilities
        # reading console events receive the virtual key as well as text.
        for key in keys:
            upper = ord(chr(key).upper())
            shift = 16 if chr(key).isupper() else 0
            stroke = f"\x1b[{upper};0;{key};1;{shift};1_\x1b[{upper};0;{key};0;{shift};1_"
            os.write(self.writer, stroke.encode("ascii"))

    def type(self, keys):
        os.write(self.writer, keys)

    def interrupt(self):
        # Attach a helper to this test's console only. A raw Ctrl+C chord
        # over the pseudoconsole pipe is delivered as input on some builds.
        subprocess.run(
            [sys.executable, "-c", """
import ctypes as c
import sys
import time
k = c.WinDLL("kernel32", use_last_error=True)
k.FreeConsole()
if not k.AttachConsole(int(sys.argv[1])):
    raise c.WinError(c.get_last_error())
try:
    if not k.SetConsoleCtrlHandler(None, True) or not k.GenerateConsoleCtrlEvent(0, 0):
        raise c.WinError(c.get_last_error())
    time.sleep(0.1)
finally:
    k.FreeConsole()
""", str(self.pid)], capture_output=True, check=True, timeout=5,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )

    def wait(self, seconds):
        if wait_process(self.process, int(seconds * 1000)) != 0:
            raise TimeoutError("Console process did not exit")
        status = w.DWORD()
        required(exit_code(self.process, c.byref(status)))
        return status.value

    def close(self):
        if self.process:
            if wait_process(self.process, 0) != 0:
                terminate(self.process, 1)
                wait_process(self.process, 2000)
            close_handle(self.process)
        # Close input first. The reader drains any remaining console output.
        os.close(self.writer)
        if self.pc:
            close_console(self.pc)
        if self.thread:
            self.thread.join(timeout=2)
        os.close(self.reader)
