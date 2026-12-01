"""containerfile -- a Containerfile read the way the build reads it.

Shared by scripts/run-step and scripts/changed-steps.
"""
import re


def instructions(path):
    """(first line number, text) per instruction, continuations joined."""
    out, cur, start = [], [], None
    with open(path) as f:
        for n, raw in enumerate(f, 1):
            line = raw.rstrip("\n")
            if not cur and (not line.strip() or line.lstrip().startswith("#")):
                continue
            if cur and line.lstrip().startswith("#"):
                continue  # a comment inside a continued instruction
            if not cur:
                start = n
            if line.endswith("\\"):
                cur.append(line[:-1])
                continue
            cur.append(line)
            # the build removes the backslash and the newline and joins the
            # lines as they are (a newline there would split a command)
            out.append((start, "".join(cur)))
            cur = []
    return out


def split_flags(rest):
    """--flags at the front of an instruction, and what follows them."""
    flags = []
    s = rest.lstrip()
    while s.startswith("--"):
        m = re.match(r"(--\S+)\s*", s)
        flags.append(m.group(1))
        s = s[m.end():]
    return flags, s
