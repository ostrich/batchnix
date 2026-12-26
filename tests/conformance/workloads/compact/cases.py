"""A finite grammar. Only switch tokens vary, never paths or shell syntax."""

from dataclasses import dataclass, replace
from itertools import combinations, product
import random

# The operand strings and fixed switches are part of the safety boundary.
# In particular, never put a generated token in either ROBOCOPY root slot.
COMMANDS = {
    "dir": (r"src /b", "a a:d a:-d o:n o:-n s l w x zz"),
    "copy": (r"src\a.txt dst\out.txt", "y -y a b v z d l n zz"),
    "xcopy": (r"src\a.txt dst", "l q y e s d:1/1/20 d:bad zz foo unknown"),
    "del": (r"src\*.txt", "q f s p a a:r a:-r x z zz"),
    "erase": (r"src\a.txt", "q f s p a a:r a:-r x z zz"),
    "rd": ("src", "q s f p a y b x z zz"),
    "rmdir": ("src", "q s f p a y b x z zz"),
    "move": (r"src\a.txt dst\out.txt", "y -y q s f v a x z zz"),
    "attrib": (r"+h src\*.txt", "s d l q a r h x z zz"),
    "robocopy": ("src dst /r:0 /w:0 /njh /njs /np /ndl /nfl", "l s e mir purge mov move xx xo zz"),
}
FORMAT = "compact-switches-v1"
PROFILES = {"quick": 500, "standard": 10000, "extended": 100000}
FORMS = ("attached", "prefix", "suffix", "separate", "letters", "double")
GROUPS = tuple(ids for length in (1, 2, 3) for ids in product(range(10), repeat=length))
SIZE = len(COMMANDS) * len(FORMS) * 2 * len(GROUPS)


@dataclass(frozen=True)
class Case:
    name: str
    form: str
    flags: tuple

    def line(self):
        operands = COMMANDS[self.name][0]
        separator = {"separate": " /", "letters": "", "double": "//"}.get(self.form, "/")
        group = "/" + separator.join(self.flags)
        if self.name == "robocopy" or self.form == "suffix":
            return f"{self.name} {operands} {group}"
        space = "" if self.form == "attached" else " "
        return f"{self.name}{space}{group} {operands}"

    def reductions(self):
        # At most six proper nonempty subsequences. Recording them with the
        # original enables offline reduction without another visit to Windows.
        for size in range(1, len(self.flags)):
            for flags in combinations(self.flags, size):
                yield replace(self, flags=flags)


def generate(seed, start, count):
    if start < 0 or count <= 0 or start + count > SIZE:
        raise ValueError(f"Choose a nonempty range within 0..{SIZE - 1}")
    indices = list(range(SIZE))
    random.Random(seed).shuffle(indices)
    for index in range(start, start + count):
        group, key = divmod(indices[index], len(COMMANDS))
        group, form = divmod(group, len(FORMS))
        group, upper = divmod(group, 2)
        name = tuple(COMMANDS)[key]
        tokens = COMMANDS[name][1].split()
        flags = tuple(tokens[i].upper() if upper else tokens[i] for i in GROUPS[group])
        yield index, Case(name, FORMS[form], flags)


PROFILES["exhaustive"] = SIZE


def normalize(line, result):
    if line.startswith("robocopy "):
        from observations import normalize_observation
        return normalize_observation({"comparison": "robocopy-report"}, result)
    return result
