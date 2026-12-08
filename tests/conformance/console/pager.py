"""Drive MORE one prompt at a time and capture visible paging events."""

import re
import subprocess

from . import CONSOLE_LINE, CSI, OSC, Console, Transcript


PAGER_PROMPT = b"-- More"
PAGER_DONE = b"BN_PAGER_DONE"
EVENTS = re.compile(
    rb"ROW_[AB]_(?:[0-9]{3}|BREAK|AFTER)[ \t]*[^\r\n\x08]*?"
    rb"(?=\r|\n|\x08|ROW_|-- More|$)"
    rb"|-- More (?:\([0-9]+%\))?(?:\[Line: [0-9]+\])? --(?: Lines:)?"
    rb"|BN_CLEAR_SCREEN"
)


def run_pager(invocation, root, env, keys):
    transcript = Transcript(timeout=3)
    session = Console(invocation, root, env, transcript.append)
    actions = iter(keys)
    complete = False
    sent = []
    try:
        # The final quit handles a generated script that reaches more pages
        # than it requests. Wait for completion after that single fallback.
        while transcript.expect_any(PAGER_PROMPT, PAGER_DONE) == PAGER_PROMPT:
            action = next(actions, None)
            if action is None:
                session.send(b"q")
                sent.append("q")
                transcript.expect(PAGER_DONE)
                break
            if len(action) > 1 and action[:1].lower() in {"p", "s"}:
                session.send(action[:1].encode("ascii"))
                transcript.expect(b"Lines:")
                session.send(action[1:].encode("ascii"))
            else:
                session.send(action.encode("ascii"))
            sent.append(action)
        status = session.wait(3)
        complete = True
    except (AssertionError, TimeoutError, subprocess.TimeoutExpired):
        status = None
    finally:
        session.close()

    # Cursor updates vary in transport. Preserve record text and displayed
    # prompts, in order, with spaces, duplicates, and percentages intact.
    stream = bytes(transcript.data).replace(b"\x1b[2J", b"\nBN_CLEAR_SCREEN\n")
    screen = CSI.sub(b"", CONSOLE_LINE.sub(b"\n", OSC.sub(b"", stream)))
    events = [event.decode("ascii") for event in EVENTS.findall(screen)]
    observation = {"exit": status, "terminal_events": events, "keys_sent": sent}
    if not complete:
        observation["timeout"] = True
        observation["terminal_tail"] = screen[-500:].decode("utf-8", errors="replace")
    return observation
