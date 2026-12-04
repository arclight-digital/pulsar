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


def named_stages(path):
    """{name: (first line, last line)} for every `FROM ... AS name` stage.

    A named stage is built on its own (podman build --target name) and only
    its output reaches the image, through COPY --from or a RUN's
    --mount=...,from=name. The last line is the one before the next FROM,
    or the file's last line."""
    with open(path) as f:
        lines = f.read().split("\n")
    froms = [n for n, l in enumerate(lines, 1) if re.match(r"FROM\s", l)]
    out = {}
    for k, n in enumerate(froms):
        m = re.match(r"FROM\s+\S+\s+AS\s+(\S+)\s*$", lines[n - 1], re.IGNORECASE)
        if m:
            out[m.group(1)] = (n, froms[k + 1] - 1 if k + 1 < len(froms) else len(lines))
    return out


def in_image_chain(stages, line):
    """whether a step at line is built into the image: in the final stage
    (no name) or in the base stage it is built FROM (${BASE}, BASE=base);
    a build tool's named stage (flatpak-fix, pulsar-build) is not"""
    return stage_at(stages, line) in (None, "base")


def stage_at(stages, line):
    """the named stage line is in, or None (the final image's stage)"""
    return next((name for name, (a, b) in stages.items() if a <= line <= b), None)


def split_flags(rest):
    """--flags at the front of an instruction, and what follows them."""
    flags = []
    s = rest.lstrip()
    while s.startswith("--"):
        m = re.match(r"(--\S+)\s*", s)
        flags.append(m.group(1))
        s = s[m.end():]
    return flags, s
