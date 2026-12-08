"""Own a POSIX pseudo-terminal and its child process group."""

import errno
import os
import signal
import subprocess
import sys
import threading
import time
import fcntl
import pty
import struct
import termios

class Console:
    def __init__(self, argv, cwd, env, on_output, *, interactive=False, size=None):
        self.interactive = interactive
        self.master, slave = pty.openpty()
        rows, columns = size or (24, 120 if interactive else 80)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
        if interactive:
            # Give the child a controlling terminal so the line discipline
            # can send SIGINT to its foreground process group.
            argv = [sys.executable, "-c",
                    "import fcntl, os, sys, termios; fcntl.ioctl(0, termios.TIOCSCTTY, 0); "
                    "os.execv(sys.argv[1], sys.argv[1:])", *argv]
        try:
            self.process = subprocess.Popen(argv, cwd=cwd, env=env,
                                            stdin=slave, stdout=slave, stderr=slave,
                                            start_new_session=True)
        finally:
            os.close(slave)
        self.thread = threading.Thread(target=self._read, args=(on_output,), daemon=True)
        self.thread.start()

    def _read(self, on_output):
        while True:
            try:
                chunk = os.read(self.master, 65536)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                return
            if not chunk:
                return
            on_output(chunk)

    def send(self, keys):
        until = time.monotonic() + 2
        while termios.tcgetattr(self.master)[3] & termios.ICANON:
            if time.monotonic() >= until:
                raise TimeoutError("Utility did not enter single-key input mode")
            time.sleep(0.01)
        os.write(self.master, keys)

    def type(self, keys):
        os.write(self.master, keys)

    def interrupt(self):
        self.type(b"\x03")

    def wait(self, seconds):
        return self.process.wait(timeout=seconds)

    def close(self):
        if self.process.poll() is None:
            if self.interactive:
                try:
                    os.killpg(self.process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            else:
                self.process.kill()
            self.process.wait(timeout=3)
        self.thread.join(timeout=2)
        os.close(self.master)
