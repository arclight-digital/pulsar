# A stand-in for cli/lib/safe_fs.py, for the crate's sandbox tests (the image
# build copies only rust/): the two operations the sandbox runs. ident: a
# plain file's sha256, else "id <dev>:<inode>" (a FIFO is never opened);
# read <root> <rel> <max>: a plain file under root, no link followed.
import hashlib, os, stat, sys

a = sys.argv[1:]
if len(a) == 2 and a[0] == "ident":
    st = os.lstat(a[1])
    if stat.S_ISREG(st.st_mode):
        with open(a[1], "rb") as f:
            print(hashlib.sha256(f.read()).hexdigest())
    else:
        print("id %d:%d" % (st.st_dev, st.st_ino))
    sys.exit(0)
if len(a) == 4 and a[0] == "read":
    fd = os.open(a[1], os.O_RDONLY | os.O_DIRECTORY)
    for c in [p for p in a[2].split("/") if p][:-1]:
        fd = os.open(c, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
    f = os.open(a[2].split("/")[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
    if not stat.S_ISREG(os.fstat(f).st_mode):
        sys.exit(1)
    sys.stdout.buffer.write(os.read(f, int(a[3])))
    sys.exit(0)
sys.exit(2)
