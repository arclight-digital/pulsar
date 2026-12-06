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
//! Every function returns io::Result: the system call's own error (ELOOP
//! for a link, ENOTDIR for a folder that is one), or one of this module's
//! refusals ("not a plain file", "larger than N bytes"). A caller that
//! gets an error has read, copied or deleted nothing.

use sha2::{Digest, Sha256};
use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

/// A refusal of this module's own (no errno): what it says is the message.
fn refuse(msg: String) -> io::Error {
    io::Error::other(msg)
}

/// A path that isn't one inside the folder: InvalidInput.
fn not_inside(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

fn cpath(p: &[u8]) -> io::Result<CString> {
    CString::new(p).map_err(|e| not_inside(e.to_string()))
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

/// The parts of a relative path; InvalidInput for one with none, or with
/// a `.` or `..` among them.
fn parts(rel: &[u8]) -> io::Result<Vec<&[u8]>> {
    let p: Vec<&[u8]> = rel.split(|&c| c == b'/').filter(|c| !c.is_empty()).collect();
    if p.is_empty() || p.iter().any(|c| *c == b"." || *c == b"..") {
        return Err(not_inside(format!("{:?} is not a path inside the folder", String::from_utf8_lossy(rel))));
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
pub fn read_under(root: impl AsRef<OsStr>, rel: impl AsRef<OsStr>, limit: u64) -> io::Result<Vec<u8>> {
    let parts = parts(rel.as_ref().as_bytes())?;
    let fd = {
        let fds = walk(root.as_ref().as_bytes(), &parts, false)?;
        openat(Some(fds.last().unwrap().as_raw_fd()), parts[parts.len() - 1], OPEN_FILE)?
        // the folders close here
    };
    let mut f = File::from(regular_fd(fd)?);
    let too_big = || refuse(format!("larger than {limit} bytes"));
    if f.metadata()?.size() > limit {
        return Err(too_big());
    }
    // one byte past the limit at most: a file that grew since is too big
    let mut data = Vec::new();
    (&mut f).take(limit.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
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

#[cfg(test)]
mod tests;
