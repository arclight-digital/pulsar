# A stand-in for cli/lib/safe_fs.py, for agent notify's tests (the build
# sees only rust/): its cat and copy, done the same way (a file opened
# O_NOFOLLOW|O_NONBLOCK and checked as opened, so a link or a FIFO is
# refused at once), and every run logged to $SAFE_FS_LOG (one JSON line:
# the arguments).
import json, os, stat, sys

if os.environ.get("SAFE_FS_LOG"):
    with open(os.environ["SAFE_FS_LOG"], "a") as f:
        f.write(json.dumps(sys.argv[1:]) + "\n")


def open_regular(p):
    fd = os.open(p, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    if not stat.S_ISREG(os.fstat(fd).st_mode):
        os.close(fd)
        raise OSError("not a plain file")
    os.set_blocking(fd, True)
    return os.fdopen(fd, "rb")


a = sys.argv[1:]
if a and a[0] == "cat":
    a = a[1:]
    limit = None
    while a and a[0].startswith("--"):
        o = a.pop(0)
        if o == "--max":
            limit = int(a.pop(0))
        elif o == "--":
            break
    bad = 0
    for p in a:
        try:
            with open_regular(p) as f:
                sys.stdout.buffer.write(f.read() if limit is None else f.read(limit))
        except OSError as e:
            print(f"safe_fs: {p}: {e.strerror or e}", file=sys.stderr)
            bad = 1
    sys.exit(bad)
if len(a) == 3 and a[0] == "copy":
    try:
        with open_regular(a[1]) as f, open(a[2], "wb") as o:
            o.write(f.read())
    except OSError as e:
        print(f"safe_fs: {a[1]}: {e.strerror or e}", file=sys.stderr)
        sys.exit(1)
    sys.exit(0)
print("safe_fs stand-in: unknown call", file=sys.stderr)
sys.exit(2)
