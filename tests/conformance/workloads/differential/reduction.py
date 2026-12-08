"""Reduce a generated scenario while preserving its observed discrepancy."""

from base64 import b64decode, b64encode
from copy import deepcopy
import json
from pathlib import PurePosixPath


def without_chunks(items, minimum, accepts, budget):
    """Remove progressively smaller contiguous chunks, retaining original order."""
    granularity = 2
    while len(items) > minimum and budget():
        width = (len(items) + granularity - 1) // granularity
        for start in range(0, len(items), width):
            reduced = items[:start] + items[start + width :]
            if len(reduced) >= minimum and accepts(reduced):
                items = reduced
                granularity = max(2, granularity - 1)
                break
            if not budget():
                return
        else:
            if width == 1:
                return
            granularity = min(len(items), granularity * 2)


def signature(reference, candidate):
    if reference.get("timeout") or candidate.get("timeout"):
        return None
    fields = tuple(
        key
        for key in sorted(reference.keys() | candidate.keys())
        if reference.get(key) != candidate.get(key)
    )
    if fields:
        return reference["exit"], candidate["exit"], fields
    return None


def prune_metadata(fixture):
    paths = set(fixture.get("directories", ())) | set(fixture.get("files", ()))
    paths.update(fixture.get("files_base64", ()))
    created = paths | {str(parent) for name in paths for parent in PurePosixPath(name).parents}
    if "mtimes" in fixture:
        fixture["mtimes"] = {path: stamp for path, stamp in fixture["mtimes"].items() if path in created}
    for field in ("readonly", "hidden"):
        if field in fixture:
            fixture[field] = [path for path in fixture[field] if path in created]


def reduce_scenario(spec, reproduces, max_trials):
    """Return the smallest accepted scenario found within the replay budget."""
    best = deepcopy(spec)
    visited = {json.dumps(best, sort_keys=True)}
    trials = 0

    def budget():
        return trials < max_trials

    def attempt(change):
        nonlocal best, trials
        if not budget():
            return False
        candidate = deepcopy(best)
        change(candidate)
        key = json.dumps(candidate, sort_keys=True)
        if key in visited:
            return False
        visited.add(key)
        trials += 1
        if reproduces(candidate):
            best = candidate
            return True
        return False

    def shrink_field(field, minimum):
        without_chunks(
            best[field], minimum, lambda kept: attempt(lambda spec: spec.update({field: kept})), budget
        )

    def shrink_fixture(field):
        original = best["fixture"].get(field)
        if not original:
            return

        def remove(spec, kept):
            fixture = spec["fixture"]
            if isinstance(original, dict):
                fixture[field] = {item: original[item] for item in kept}
            else:
                fixture[field] = kept
            if field in {"files", "files_base64", "directories"}:
                prune_metadata(fixture)

        without_chunks(list(original), 0, lambda kept: attempt(lambda spec: remove(spec, kept)), budget)

    def shrink_contents(field, name=None):
        def get(fixture):
            value = fixture[field] if name is None else fixture[field][name]
            return value if field == "files" else b64decode(value)

        def set_value(spec, value):
            fixture = spec["fixture"]
            encoded = value if field == "files" else b64encode(value).decode("ascii")
            if name is None:
                fixture[field] = encoded
            else:
                fixture[field][name] = encoded

        def keep_lines(lines):
            empty = "" if field == "files" else b""
            return attempt(lambda spec: set_value(spec, empty.join(lines)))

        data = get(best["fixture"])
        without_chunks(data.splitlines(keepends=True), 0, keep_lines, budget)
        data = get(best["fixture"])
        # Drop records first and bound byte-level work on memory-test corpora.
        if len(data) <= 4096:
            without_chunks(data, 0, lambda kept: attempt(lambda spec: set_value(spec, kept)), budget)

    while budget():
        starting = best
        shrink_field("options", 0)
        shrink_field("source_parts", 1)
        if best["command"] in {"where", "del", "rd"}:
            shrink_field("operands", 1)
        for field in ("files", "files_base64", "directories", "env", "readonly", "hidden", "mtimes"):
            shrink_fixture(field)
        shrink_fixture("terminal_keys")
        for field in ("files", "files_base64"):
            for name in best["fixture"].get(field, {}):
                shrink_contents(field, name)
        if "stdin_base64" in best["fixture"]:
            shrink_contents("stdin_base64")
        if starting is best:
            break
    return best, trials
