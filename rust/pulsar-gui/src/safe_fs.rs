//! What the apps took from the bash CLI's safe_fs.py (the CLI's own port is
//! pulsar_core::safe_fs): opening a file an agent can
//! write without being led elsewhere. A path checked and then opened can
//! be swapped in between (a file for a FIFO: an open that never returns, a
//! hung window), so the file is opened O_NOFOLLOW | O_NONBLOCK and then
//! fstat'ed: what is checked is what was opened, and a FIFO's open returns
//! at once.

use std::fs::File;
use std::io;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// A file for path, read-only, when path is a plain file and not a link to
/// one; an error otherwise, at once (a FIFO does not hang it).
pub fn open_regular(path: &Path) -> io::Result<File> {
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let f = unsafe { File::from_raw_fd(fd) };
    let st = f.metadata()?;
    if !st.file_type().is_file() {
        return Err(io::Error::other("not a plain file"));
    }
    // blocks again, as a plain read expects
    unsafe {
        let fl = libc::fcntl(fd, libc::F_GETFL);
        if fl < 0 || libc::fcntl(fd, libc::F_SETFL, fl & !libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(f)
}

/// Whether path is a plain file now (not a link, a FIFO or a device). Only
/// for a decision that opens nothing after it; to read, open_regular.
pub fn regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}
