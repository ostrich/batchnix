"""Platform console transport and incremental transcript assertions."""

import os
import re
import threading

if os.name == "nt":
    from .windows import Console
else:
    from .posix import Console

CSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
OSC = re.compile(rb"\x1b\][^\x07]*\x07")
CONSOLE_LINE = re.compile(rb"\x1b\[\d+;1H")


class Transcript:
    def __init__(self, *, screen_text=True, timeout=8):
        self.condition = threading.Condition()
        self.data = bytearray()
        self.position = 0
        self.screen_text = screen_text
        self.timeout = timeout

    def append(self, data):
        with self.condition:
            self.data.extend(data)
            self.condition.notify_all()

    def expect(self, token):
        self.expect_any(token)

    def expect_any(self, *tokens):
        def match():
            output = self.data
            if self.screen_text:
                output = CSI.sub(b"", CONSOLE_LINE.sub(b"\n", OSC.sub(b"", output)))
            results = [(offset, token) for token in tokens
                       if (offset := output.find(token, self.position)) >= 0]
            return min(results, default=None)

        with self.condition:
            result = self.condition.wait_for(match, timeout=self.timeout)
            if not result:
                raise AssertionError(f"Expected {tokens!r} in {bytes(self.data)[-1600:]!r}")
            offset, token = result
            self.position = offset + len(token)
            return token
