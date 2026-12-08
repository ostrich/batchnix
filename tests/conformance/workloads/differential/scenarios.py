"""The input shared by generators, replay, and reduction."""

MIDNIGHT = 1704153600


def choose(rng, *switches):
    return [[switch] for switch in switches if rng.choice((False, True))]


def scenario(command, options, operands=(), *, source_parts=(), **fixture):
    return {
        "command": command,
        "options": options,
        "operands": list(operands),
        "source_parts": list(source_parts),
        "fixture": fixture,
    }
