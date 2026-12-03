"""safe_fs -- files an agent can write, read and removed without being led
elsewhere.

An agent writes its project and its sandbox's home while Pulsar reads and
deletes things there. A path checked and then opened can be swapped in
between: a folder for a symbolic link (to the user's ~/.ssh, so a delete or
a copy lands there), a file for a FIFO (an open that never returns, a hung
window). So nothing here checks first and opens after:

  - a path under a root is walked one folder at a time, each opened with
    O_NOFOLLOW relative to the last (dir_fd), so no link anywhere in it is
    followed, however late it appears;
  - a file is opened O_NOFOLLOW | O_NONBLOCK and then fstat'ed: what is
    checked is what was opened, and a FIFO's open returns at once;
  - reads stop at a limit.

The CLI runs it as a program (python3 -I safe_fs.py ...); the Agents app has
its own port (rust/pulsar-gui/src/safe_fs.rs, open_regular and regular). Code
that opens a file an agent can write uses one of these instead of its own
O_NOFOLLOW; tests/pulsar.bats holds the CLI and the apps to that.

  safe_fs.py read <root> <relative path> <max bytes>   the file, to stdout
  safe_fs.py unlink <root> <relative path>...           each deleted, then
                                                        the folders that leaves
                                                        empty
  safe_fs.py cat [--max N] [--skip] <file>...           each plain file, to
                                                        stdout (--skip: pass
                                                        over one that isn't)
  safe_fs.py copy <file> <dest>                         a plain file to dest
  safe_fs.py ident <file>                               sha256 of a plain file,
                                                        else "id <dev>:<inode>"
"""
import hashlib
import os
import stat
import sys


def _parts(rel):
    parts = [c for c in rel.split("/") if c]
    if not parts or any(c in (".", "..") for c in parts):
        raise ValueError(f"{rel!r} is not a path inside the folder")
    return parts


def _walk(root, parts, root_link=True):
    """The open folders from root down to the one holding parts[-1], root
    first; the caller closes them. Nothing under root is reached through a
    link. root itself may be one (a project in a linked folder) unless
    root_link is False."""
    nofollow = 0 if root_link else os.O_NOFOLLOW
    fds = [os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC | nofollow)]
    try:
        for c in parts[:-1]:
            fds.append(os.open(c, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=fds[-1]))
    except OSError:
        for fd in fds:
            os.close(fd)
        raise
    return fds


def _regular_fd(fd):
    """fd itself, once it is a plain file and blocks again; closed and an
    OSError otherwise."""
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise OSError("not a plain file")
        os.set_blocking(fd, True)
    except OSError:
        os.close(fd)
        raise
    return fd


def open_regular(path):
    """A file object for path, read-only, when path is a plain file and not
    a link to one. OSError otherwise, at once (a FIFO does not hang it)."""
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    return os.fdopen(_regular_fd(fd), "rb")


def regular(path):
    """Whether path is a plain file now (not a link, a FIFO or a device).
    Only for a decision that opens nothing after it (an sqlite database's
    side files, which sqlite opens itself): to read, open_regular."""
    try:
        return stat.S_ISREG(os.lstat(path).st_mode)
    except OSError:
        return False


def read_under(root, rel, limit):
    """rel's bytes, a path under root reached through no link (root's own
    last part included: a sandbox's home swapped for a link reads nothing),
    when it is a plain file of at most limit bytes."""
    parts = _parts(rel)
    fds = _walk(root, parts, root_link=False)
    try:
        fd = os.open(parts[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC,
                     dir_fd=fds[-1])
    finally:
        for d in fds:
            os.close(d)
    with os.fdopen(_regular_fd(fd), "rb") as f:
        if os.fstat(f.fileno()).st_size > limit:
            raise OSError(f"larger than {limit} bytes")
        data = f.read(limit + 1)
    if len(data) > limit:
        raise OSError(f"larger than {limit} bytes")
    return data


def unlink_under(root, rel):
    """rel deleted (a link as a link) and then each folder above it that
    this leaves empty, up to root; a folder swapped for a link meanwhile
    takes nothing outside root. Missing is not an error."""
    parts = _parts(rel)
    try:
        fds = _walk(root, parts)
    except FileNotFoundError:
        return  # a folder above it is gone, and so is it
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


def ident(path):
    """What a path is now, to compare later: "<sha256>" for a plain file,
    "id <dev>:<inode>" for anything else (a link, a FIFO, a folder), never
    opening a FIFO or following a link to do it."""
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    except OSError:
        st = os.lstat(path)  # a link (ELOOP), or unreadable: its identity
        return f"id {st.st_dev}:{st.st_ino}"
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            return f"id {st.st_dev}:{st.st_ino}"
        os.set_blocking(fd, True)
        h = hashlib.sha256()
        while chunk := os.read(fd, 1 << 20):
            h.update(chunk)
        return h.hexdigest()
    finally:
        os.close(fd)


def _cat(argv):
    limit, skip = None, False
    while argv and argv[0].startswith("--"):
        a = argv.pop(0)
        if a == "--max" and argv:
            limit = int(argv.pop(0))
        elif a == "--skip":
            skip = True
        elif a == "--":
            break
        else:
            raise ValueError(f"cat: {a}?")
    bad = 0
    out = sys.stdout.buffer
    for p in argv:
        try:
            with open_regular(p) as f:
                left = limit
                while left is None or left > 0:
                    chunk = f.read(1 << 20 if left is None else min(1 << 20, left))
                    if not chunk:
                        break
                    out.write(chunk)
                    if left is not None:
                        left -= len(chunk)
        except OSError as e:
            if not skip:
                print(f"safe_fs: {p}: {e.strerror or e}", file=sys.stderr)
                bad = 1
    out.flush()
    return bad


def main(argv):
    if argv and argv[0] == "cat":
        try:
            return _cat(argv[1:])
        except ValueError as e:
            print(f"safe_fs: {e}", file=sys.stderr)
            return 2
    if len(argv) == 3 and argv[0] == "copy":
        try:
            with open_regular(argv[1]) as f, open(argv[2], "wb") as o:
                while chunk := f.read(1 << 20):
                    o.write(chunk)
        except OSError as e:
            print(f"safe_fs: {argv[1]}: {e.strerror or e}", file=sys.stderr)
            return 1
        return 0
    if len(argv) == 2 and argv[0] == "ident":
        try:
            print(ident(argv[1]))
        except OSError as e:
            print(f"safe_fs: {argv[1]}: {e.strerror or e}", file=sys.stderr)
            return 1
        return 0
    if len(argv) == 4 and argv[0] == "read":
        try:
            sys.stdout.buffer.write(read_under(argv[1], argv[2], int(argv[3])))
        except (OSError, ValueError) as e:
            print(f"safe_fs: {argv[2]}: {getattr(e, 'strerror', None) or e}", file=sys.stderr)
            return 1
        return 0
    if len(argv) >= 2 and argv[0] == "unlink":
        bad = 0
        for p in argv[2:]:
            try:
                unlink_under(argv[1], p)
            except (OSError, ValueError) as e:
                print(f"could not delete {p}: {getattr(e, 'strerror', None) or e}", file=sys.stderr)
                bad = 1
        return bad
    print(__doc__.split("\n\n")[-1], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
