//! Unix sockets as Python's socket module makes them: a path may fill all
//! 108 bytes of sun_path (std's own wants room for a NUL), and the
//! listening socket's backlog is the original's 8.

use std::ffi::OsStr;
use std::io;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{UnixListener, UnixStream};

fn addr(path: &OsStr) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    let mut a: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    a.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let b = path.as_bytes();
    if b.len() > a.sun_path.len() {
        return Err(io::Error::other("AF_UNIX path too long"));
    }
    for (d, s) in a.sun_path.iter_mut().zip(b) {
        *d = *s as libc::c_char;
    }
    let len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + b.len();
    Ok((a, len as libc::socklen_t))
}

fn socket() -> io::Result<i32> {
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(fd)
    }
}

/// socket(); umask 077 around bind(); listen(8).
pub fn listen(path: &OsStr) -> io::Result<UnixListener> {
    let (a, len) = addr(path)?;
    let fd = socket()?;
    let l = unsafe { UnixListener::from_raw_fd(fd) };
    let old = unsafe { libc::umask(0o077) };
    let r = unsafe { libc::bind(fd, &a as *const _ as *const libc::sockaddr, len) };
    let err = io::Error::last_os_error();
    if r != 0 {
        return Err(err);
    }
    unsafe { libc::umask(old) };
    if unsafe { libc::listen(fd, 8) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(l)
}

pub fn connect(path: &OsStr) -> io::Result<UnixStream> {
    let (a, len) = addr(path)?;
    let fd = socket()?;
    let s = unsafe { UnixStream::from_raw_fd(fd) };
    loop {
        if unsafe { libc::connect(fd, &a as *const _ as *const libc::sockaddr, len) } == 0 {
            return Ok(s);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}
