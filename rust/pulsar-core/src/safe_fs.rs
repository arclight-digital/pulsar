//! safe_fs: files an agent can write, read and removed without being led
//! elsewhere.
//!
//! An agent writes its project and its sandbox's home while Pulsar reads and
//! deletes things there. A path checked and then opened can be swapped in
//! between: a folder for a symbolic link (to the user's ~/.ssh, so a delete
//! or a copy lands there), a file for a FIFO (an open that never returns, a
//! hung window). So nothing here checks first and opens after:
//!
//!   - a path under a root is walked one folder at a time, each opened with
//!     O_NOFOLLOW relative to the last (openat), so no link anywhere in it
//!     is followed, however late it appears;
//!   - a file is opened O_NOFOLLOW | O_NONBLOCK and then fstat'ed: what is
//!     checked is what was opened, and a FIFO's open returns at once;
//!   - reads stop at a limit.
//!
//! The same system calls with the same flags as the original, so the same
//! refusals with the same errno; the errors read as Python's OSError and
//! ValueError read (`e.strerror or e`), and `main` is the program, its
//! output, messages and exit codes word for word.
//!
//! (Port of cli/lib/safe_fs.py: open_regular, regular, read_under,
//! unlink_under, ident, and the program's read, unlink, cat, copy and
//! ident.)

use sha2::{Digest, Sha256};
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

/// The usage the program prints: the last paragraph of the original's
/// docstring, as `print(__doc__.split("\n\n")[-1])` writes it.
pub const USAGE: &str = "  safe_fs.py read <root> <relative path> <max bytes>   the file, to stdout
  safe_fs.py unlink <root> <relative path>...           each deleted, then
                                                        the folders that leaves
                                                        empty
  safe_fs.py cat [--max N] [--skip] <file>...           each plain file, to
                                                        stdout (--skip: pass
                                                        over one that isn't)
  safe_fs.py copy <file> <dest>                         a plain file to dest
  safe_fs.py ident <file>                               sha256 of a plain file,
                                                        else \"id <dev>:<inode>\"

";

/// A refusal of this module's own (Python's `OSError("...")` with no
/// errno): what it says is the message.
fn refuse(msg: String) -> io::Error {
    io::Error::other(msg)
}

/// Python's ValueError (a path that isn't one inside the folder, a number
/// that isn't one): InvalidInput, the message as Python words it.
fn value_error(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// An error's text for a message: std's words for it.
pub fn error_text(e: &io::Error) -> String {
    e.to_string()
}

fn cpath(p: &[u8]) -> io::Result<CString> {
    CString::new(p).map_err(|_| value_error("embedded null byte".into()))
}

fn openat(dir: Option<RawFd>, p: &[u8], flags: i32) -> io::Result<OwnedFd> {
    let c = cpath(p)?;
    let fd = unsafe { libc::openat(dir.unwrap_or(libc::AT_FDCWD), c.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn fstat(fd: RawFd) -> io::Result<libc::stat> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

fn is_reg(mode: libc::mode_t) -> bool {
    mode & libc::S_IFMT == libc::S_IFREG
}

/// The parts of a relative path; a ValueError for one with none, or with a
/// `.` or `..` among them.
fn parts(rel: &[u8]) -> io::Result<Vec<&[u8]>> {
    let p: Vec<&[u8]> = rel.split(|&c| c == b'/').filter(|c| !c.is_empty()).collect();
    if p.is_empty() || p.iter().any(|c| *c == b"." || *c == b"..") {
        return Err(value_error(format!("{} is not a path inside the folder", py_repr(rel))));
    }
    Ok(p)
}

/// The open folders from root down to the one holding the last part, root
/// first; dropping them closes them. Nothing under root is reached through
/// a link. root itself may be one (a project in a linked folder) unless
/// root_link is false.
fn walk(root: &[u8], parts: &[&[u8]], root_link: bool) -> io::Result<Vec<OwnedFd>> {
    let nofollow = if root_link { 0 } else { libc::O_NOFOLLOW };
    let mut fds = vec![openat(None, root, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | nofollow)?];
    for c in &parts[..parts.len() - 1] {
        let last = fds.last().unwrap().as_raw_fd();
        fds.push(openat(Some(last), c, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)?);
    }
    Ok(fds)
}

/// fd itself, once it is a plain file and blocks again; closed and an
/// error otherwise.
fn regular_fd(fd: OwnedFd) -> io::Result<OwnedFd> {
    let st = fstat(fd.as_raw_fd())?;
    if !is_reg(st.st_mode) {
        return Err(refuse("not a plain file".into()));
    }
    let raw = fd.as_raw_fd();
    let fl = unsafe { libc::fcntl(raw, libc::F_GETFL) };
    if fl < 0 || unsafe { libc::fcntl(raw, libc::F_SETFL, fl & !libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

const OPEN_FILE: i32 = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;

/// A file for path, read-only, when path is a plain file and not a link to
/// one. An error otherwise, at once (a FIFO does not hang it).
pub fn open_regular(path: impl AsRef<OsStr>) -> io::Result<File> {
    let fd = openat(None, path.as_ref().as_bytes(), OPEN_FILE)?;
    Ok(File::from(regular_fd(fd)?))
}

/// Whether path is a plain file now (not a link, a FIFO or a device). Only
/// for a decision that opens nothing after it (an sqlite database's side
/// files, which sqlite opens itself): to read, open_regular.
pub fn regular(path: impl AsRef<OsStr>) -> bool {
    std::fs::symlink_metadata(path.as_ref()).map_or(false, |m| m.file_type().is_file())
}

/// rel's bytes, a path under root reached through no link (root's own last
/// part included: a sandbox's home swapped for a link reads nothing), when
/// it is a plain file of at most limit bytes.
pub fn read_under(root: impl AsRef<OsStr>, rel: impl AsRef<OsStr>, limit: i128) -> io::Result<Vec<u8>> {
    let parts = parts(rel.as_ref().as_bytes())?;
    let fd = {
        let fds = walk(root.as_ref().as_bytes(), &parts, false)?;
        openat(Some(fds.last().unwrap().as_raw_fd()), parts[parts.len() - 1], OPEN_FILE)?
        // the folders close here, as the original's finally closes them
    };
    let mut f = File::from(regular_fd(fd)?);
    let too_big = || refuse(format!("larger than {limit} bytes"));
    if i128::from(f.metadata()?.size()) > limit {
        return Err(too_big());
    }
    // f.read(limit + 1): at most that many bytes, to the end of the file
    let want = u64::try_from(limit.saturating_add(1)).unwrap_or(0);
    let mut data = Vec::new();
    (&mut f).take(want).read_to_end(&mut data)?;
    if data.len() as i128 > limit {
        return Err(too_big());
    }
    Ok(data)
}

/// rel deleted (a link as a link) and then each folder above it that this
/// leaves empty, up to root; a folder swapped for a link meanwhile takes
/// nothing outside root. Missing is not an error.
pub fn unlink_under(root: impl AsRef<OsStr>, rel: impl AsRef<OsStr>) -> io::Result<()> {
    let parts = parts(rel.as_ref().as_bytes())?;
    let fds = match walk(root.as_ref().as_bytes(), &parts, true) {
        Ok(f) => f,
        // a folder above it is gone, and so is it
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(()),
        Err(e) => return Err(e),
    };
    let unlinkat = |dir: &OwnedFd, name: &[u8], flags: i32| -> io::Result<()> {
        let c = cpath(name)?;
        if unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), flags) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    };
    match unlinkat(&fds[fds.len() - 1], parts[parts.len() - 1], 0) {
        Err(e) if e.raw_os_error() != Some(libc::ENOENT) => return Err(e),
        _ => {}
    }
    for i in (1..parts.len()).rev() {
        if unlinkat(&fds[i - 1], parts[i - 1], libc::AT_REMOVEDIR).is_err() {
            break;
        }
    }
    Ok(())
}

/// What a path is now, to compare later: "<sha256>" for a plain file,
/// "id <dev>:<inode>" for anything else (a link, a FIFO, a folder), never
/// opening a FIFO or following a link to do it.
pub fn ident(path: impl AsRef<OsStr>) -> io::Result<String> {
    let p = path.as_ref();
    let fd = match openat(None, p.as_bytes(), OPEN_FILE) {
        Ok(fd) => fd,
        Err(_) => {
            // a link (ELOOP), or unreadable: its identity
            let m = std::fs::symlink_metadata(p)?;
            return Ok(format!("id {}:{}", m.dev(), m.ino()));
        }
    };
    let st = fstat(fd.as_raw_fd())?;
    if !is_reg(st.st_mode) {
        return Ok(format!("id {}:{}", st.st_dev, st.st_ino));
    }
    let raw = fd.as_raw_fd();
    let fl = unsafe { libc::fcntl(raw, libc::F_GETFL) };
    if fl < 0 || unsafe { libc::fcntl(raw, libc::F_SETFL, fl & !libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut f = File::from(fd);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Python's int() of a word, base 10: blanks around it, a sign, digits with
/// single underscores between them. The ValueError's message otherwise.
pub fn py_int(s: &OsStr) -> io::Result<i128> {
    let bad = || value_error(format!("invalid literal for int() with base 10: {}", py_repr(s.as_bytes())));
    let t = std::str::from_utf8(s.as_bytes()).map_err(|_| bad())?.trim();
    let (neg, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let b = digits.as_bytes();
    if b.is_empty() || b[0] == b'_' || b[b.len() - 1] == b'_' || digits.contains("__") {
        return Err(bad());
    }
    let mut n: i128 = 0;
    for &c in b {
        match c {
            b'_' => {}
            b'0'..=b'9' => n = n.saturating_mul(10).saturating_add(i128::from(c - b'0')),
            _ => return Err(bad()),
        }
    }
    Ok(if neg { -n } else { n })
}

/// How Python shows text it took from the command line: valid UTF-8 as it
/// is, a byte that isn't as the surrogate escape stderr writes (\udcXX).
pub fn py_str(b: &[u8]) -> String {
    let mut s = String::new();
    for ch in decode(b) {
        match ch {
            Ch::C(c) => s.push(c),
            Ch::Byte(x) => s.push_str(&format!("\\udc{x:02x}")),
        }
    }
    s
}

enum Ch {
    C(char),
    Byte(u8),
}

/// UTF-8 with Python's surrogateescape: a byte that isn't part of a valid
/// character stands for itself.
fn decode(mut b: &[u8]) -> Vec<Ch> {
    let mut v = Vec::new();
    while !b.is_empty() {
        match std::str::from_utf8(b) {
            Ok(s) => {
                v.extend(s.chars().map(Ch::C));
                break;
            }
            Err(e) => {
                let good = e.valid_up_to();
                v.extend(std::str::from_utf8(&b[..good]).unwrap().chars().map(Ch::C));
                let bad = e.error_len().unwrap_or(b.len() - good);
                v.extend(b[good..good + bad].iter().map(|&x| Ch::Byte(x)));
                b = &b[good + bad..];
            }
        }
    }
    v
}

/// Whether Python's str.isprintable() says no: the categories Cc, Cf, Co,
/// Zl, Zp and Zs but the space. (Unassigned code points, Cn, are taken as
/// printable: the standard library carries no table of them.)
fn unprintable(c: char) -> bool {
    let u = c as u32;
    matches!(u,
        0..=0x1f | 0x7f..=0xa0 | 0xad
        | 0x600..=0x605 | 0x61c | 0x6dd | 0x70f | 0x890..=0x891 | 0x8e2 | 0x1680 | 0x180e
        | 0x2000..=0x200f | 0x2028..=0x202f | 0x205f..=0x2064 | 0x2066..=0x206f | 0x3000
        | 0xe000..=0xf8ff | 0xfeff | 0xfff9..=0xfffb | 0x110bd | 0x110cd | 0x13430..=0x1343f
        | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0001 | 0xe0020..=0xe007f
        | 0xf0000..=0xffffd | 0x100000..=0x10fffd)
}

/// Python's repr() of a str taken from the command line.
pub fn py_repr(b: &[u8]) -> String {
    let chars = decode(b);
    let has = |q: char| chars.iter().any(|c| matches!(c, Ch::C(x) if *x == q));
    let quote = if has('\'') && !has('"') { '"' } else { '\'' };
    let mut s = String::new();
    s.push(quote);
    for ch in chars {
        match ch {
            Ch::Byte(x) => s.push_str(&format!("\\udc{x:02x}")),
            Ch::C(c) => match c {
                '\\' => s.push_str("\\\\"),
                '\t' => s.push_str("\\t"),
                '\n' => s.push_str("\\n"),
                '\r' => s.push_str("\\r"),
                c if c == quote => {
                    s.push('\\');
                    s.push(c);
                }
                c if unprintable(c) => {
                    let u = c as u32;
                    if u <= 0xff {
                        s.push_str(&format!("\\x{u:02x}"));
                    } else if u <= 0xffff {
                        s.push_str(&format!("\\u{u:04x}"));
                    } else {
                        s.push_str(&format!("\\U{u:08x}"));
                    }
                }
                c => s.push(c),
            },
        }
    }
    s.push(quote);
    s
}

/// cat [--max N] [--skip] [--] <file>...: each plain file to out; the
/// options' ValueError as Err.
fn cat(argv: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> Result<i32, io::Error> {
    let mut limit: Option<i128> = None;
    let mut skip = false;
    let mut i = 0;
    while i < argv.len() && argv[i].as_bytes().starts_with(b"--") {
        let a = argv[i].as_bytes();
        i += 1;
        if a == b"--max" && i < argv.len() {
            limit = Some(py_int(&argv[i])?);
            i += 1;
        } else if a == b"--skip" {
            skip = true;
        } else if a == b"--" {
            break;
        } else {
            return Err(value_error(format!("cat: {}?", py_str(a))));
        }
    }
    let mut bad = 0;
    for p in &argv[i..] {
        let r = (|| -> io::Result<()> {
            let mut f = open_regular(p)?;
            let mut left = limit;
            let mut buf = vec![0u8; 1 << 20];
            while left.map_or(true, |l| l > 0) {
                let want = match left {
                    None => buf.len(),
                    Some(l) => (l.min(buf.len() as i128)) as usize,
                };
                let n = match f.read(&mut buf[..want]) {
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
                if let Some(l) = left.as_mut() {
                    *l -= n as i128;
                }
            }
            Ok(())
        })();
        if let Err(e) = r {
            if !skip {
                let _ = writeln!(err, "safe_fs: {}: {}", py_str(p.as_bytes()), error_text(&e));
                bad = 1;
            }
        }
    }
    let _ = out.flush();
    Ok(bad)
}

/// A plain file copied to dest (made 0666 less the umask, or truncated).
pub fn copy(src: impl AsRef<OsStr>, dest: impl AsRef<OsStr>) -> io::Result<()> {
    let mut f = open_regular(src)?;
    let mut o = File::create(dest.as_ref())?;
    io::copy(&mut f, &mut o)?;
    Ok(())
}

/// A plain file's bytes, at most `max` of them when one is given (the
/// rest is left unread).
pub fn read_regular(path: impl AsRef<OsStr>, max: Option<u64>) -> io::Result<Vec<u8>> {
    let f = open_regular(path)?;
    let mut data = Vec::new();
    match max {
        Some(n) => f.take(n).read_to_end(&mut data)?,
        None => { let mut f = f; f.read_to_end(&mut data)? }
    };
    Ok(data)
}

/// The program: `safe_fs.py <op> ...` with its output on out, its messages
/// on err, and its exit status returned.
pub fn main(argv: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let op = argv.first().map(|a| a.as_bytes()).unwrap_or(b"");
    let n = argv.len();
    if n >= 1 && op == b"cat" {
        return match cat(&argv[1..], out, err) {
            Ok(c) => c,
            Err(e) => {
                let _ = writeln!(err, "safe_fs: {e}");
                2
            }
        };
    }
    if n == 3 && op == b"copy" {
        return match copy(&argv[1], &argv[2]) {
            Ok(()) => 0,
            Err(e) => {
                let _ = writeln!(err, "safe_fs: {}: {}", py_str(argv[1].as_bytes()), error_text(&e));
                1
            }
        };
    }
    if n == 2 && op == b"ident" {
        return match ident(&argv[1]) {
            Ok(s) => {
                let _ = writeln!(out, "{s}");
                let _ = out.flush();
                0
            }
            Err(e) => {
                let _ = writeln!(err, "safe_fs: {}: {}", py_str(argv[1].as_bytes()), error_text(&e));
                1
            }
        };
    }
    if n == 4 && op == b"read" {
        // int(argv[3]) is worked out before read_under looks at the path
        let r = py_int(&argv[3]).and_then(|limit| read_under(&argv[1], &argv[2], limit));
        return match r.and_then(|data| out.write_all(&data).and_then(|_| out.flush())) {
            Ok(()) => 0,
            Err(e) => {
                let _ = writeln!(err, "safe_fs: {}: {}", py_str(argv[2].as_bytes()), error_text(&e));
                1
            }
        };
    }
    if n >= 2 && op == b"unlink" {
        let mut bad = 0;
        for p in &argv[2..] {
            if let Err(e) = unlink_under(&argv[1], p) {
                let _ = writeln!(err, "could not delete {}: {}", py_str(p.as_bytes()), error_text(&e));
                bad = 1;
            }
        }
        return bad;
    }
    let _ = err.write_all(USAGE.as_bytes());
    2
}

#[cfg(test)]
mod tests;
