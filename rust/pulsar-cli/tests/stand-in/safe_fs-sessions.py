"""A stand-in for cli/lib/safe_fs.py's cat, for the crate's tests (the
crate's tests see only rust/): each plain file, opened O_NOFOLLOW |
O_NONBLOCK and checked as opened, to stdout, at most --max bytes; one that
isn't plain (a link, a FIFO, gone) is an error, or passed over with --skip.
"""
import os, stat, sys

argv = sys.argv[1:]
if not argv or argv[0] != "cat":
    sys.stderr.write("safe_fs stand-in: only cat\n"); sys.exit(2)
argv = argv[1:]
limit, skip = None, False
while argv and argv[0].startswith("--"):
    a = argv.pop(0)
    if a == "--max":
        limit = int(argv.pop(0))
    elif a == "--skip":
        skip = True
    elif a == "--":
        break
bad = 0
out = sys.stdout.buffer
for p in argv:
    try:
        fd = os.open(p, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
        try:
            if not stat.S_ISREG(os.fstat(fd).st_mode):
                raise OSError("not a plain file")
            os.set_blocking(fd, True)
            data = os.read(fd, 1 << 30) if limit is None else os.read(fd, limit)
        finally:
            os.close(fd)
        out.write(data)
    except OSError as e:
        if not skip:
            print(f"safe_fs: {p}: {e.strerror or e}", file=sys.stderr)
            bad = 1
out.flush()
sys.exit(bad)
