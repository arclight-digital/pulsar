# A stand-in for cli/lib/safe_fs.py, for the crate's tests (the build sees
# only rust/): its copy and unlink, done the same way (a file opened
# O_NOFOLLOW and checked as opened; a path walked a folder at a time, never
# through a link), and every run logged to $SAFE_FS_LOG (one JSON line: the
# arguments).
import json, os, stat, sys

if os.environ.get("SAFE_FS_LOG"):
    with open(os.environ["SAFE_FS_LOG"], "a") as f:
        f.write(json.dumps(sys.argv[1:]) + "\n")


def unlink_under(root, rel):
    parts = [c for c in rel.split("/") if c]
    if not parts or any(c in (".", "..") for c in parts):
        raise ValueError(f"{rel!r} is not a path inside the folder")
    fds = [os.open(root, os.O_RDONLY | os.O_DIRECTORY)]
    try:
        for c in parts[:-1]:
            fds.append(os.open(c, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fds[-1]))
    except FileNotFoundError:
        for fd in fds:
            os.close(fd)
        return
    except OSError:
        for fd in fds:
            os.close(fd)
        raise
    try:
        try:
            os.unlink(parts[-1], dir_fd=fds[-1])
        except FileNotFoundError:
            pass
        for i in range(len(parts) - 1, 0, -1):
            try:
                os.rmdir(parts[i - 1], dir_fd=fds[i - 1])
            except OSError:
                break
    finally:
        for fd in fds:
            os.close(fd)


a = sys.argv[1:]
if len(a) == 3 and a[0] == "copy":
    try:
        fd = os.open(a[1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            os.close(fd)
            raise OSError("not a plain file")
        os.set_blocking(fd, True)
        with os.fdopen(fd, "rb") as f, open(a[2], "wb") as o:
            o.write(f.read())
    except OSError as e:
        print(f"safe_fs: {a[1]}: {e.strerror or e}", file=sys.stderr)
        sys.exit(1)
    sys.exit(0)
if len(a) >= 2 and a[0] == "unlink":
    bad = 0
    for p in a[2:]:
        try:
            unlink_under(a[1], p)
        except (OSError, ValueError) as e:
            print(f"could not delete {p}: {getattr(e, 'strerror', None) or e}", file=sys.stderr)
            bad = 1
    sys.exit(bad)
print("safe_fs stand-in: unknown call", file=sys.stderr)
sys.exit(2)
