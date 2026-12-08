"""Deterministic inputs for the compound stress workflow."""
import hashlib


def manifest(parameters):
    count = parameters["records"]
    mode = parameters["mode"]
    seed = parameters["seed"]
    rows = ["skipped:header", "#ignored:comment", ""]
    for index in range(count):
        block = hashlib.sha256(f"{seed}:{index}".encode("ascii")).hexdigest()
        if mode == "meta" or count >= 4096:
            payload = f"spaces & pipe| caret^ percent% bang! (group) <in> - {block}"
        else:
            payload = f"ordinary payload {block}"
        if count >= 4096:
            payload += " " + block * 3
        rows.append(f"row{index:04d}:{payload}")
        if index == 0 and mode == "malformed":
            rows.append("invalid row")
    return ("\r\n".join(rows) + "\r\n").encode("ascii")
