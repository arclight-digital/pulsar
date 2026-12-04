//! stderr as the original's sys.stderr behaved, because the log is the
//! record of every signature: a line that can't be written stops what
//! wanted to write it.
//!
//!   - fd 2 closed when the program started: Python has no sys.stderr
//!     (None), so every write is an AttributeError, and sys.exit()'s
//!     message and a traceback go nowhere.
//!   - A write that fails (the reader of a pipe gone, a journald stream
//!     lost, a full disk): sys.stderr is line-buffered, the failed flush
//!     raises (BrokenPipeError and the like) and leaves the line in its
//!     buffer. Each later write tries the whole buffer again. At exit the
//!     interpreter flushes it once more, and if that fails too the exit
//!     status is 120, whatever it was going to be.
//!
//! So a request whose log line can't be written gets no reply and runs no
//! sign-file: the request line is logged before any reply, and
//! "sign-module ..." before the signing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::py;

/// fd 2 was closed at the start. Looked at before Rust's runtime starts,
/// because that opens /dev/null on any of fds 0-2 that it finds closed.
static NONE: AtomicBool = AtomicBool::new(false);

extern "C" fn probe_fd2() {
    if unsafe { libc::fcntl(2, libc::F_GETFD) } == -1 {
        NONE.store(true, Ordering::SeqCst);
    }
}

#[used]
#[link_section = ".init_array"]
static PROBE_FD2: extern "C" fn() = probe_fd2;

/// BufferedWriter's buffer size: what doesn't fit beside a line that
/// couldn't be written is dropped.
const BUFFER: usize = 8192;

/// What a failed write left behind, written first next time.
static PENDING: Mutex<Vec<u8>> = Mutex::new(Vec::new());
/// PENDING is not empty: the exit flush has something to write.
static DIRTY: AtomicBool = AtomicBool::new(false);

/// sys.stderr.write(text) and its line flush. Err is the exception's line,
/// as a traceback would end.
pub fn write(text: &str) -> Result<(), String> {
    if NONE.load(Ordering::SeqCst) {
        return Err("AttributeError: 'NoneType' object has no attribute 'write'".into());
    }
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    // a line that doesn't fit beside what is waiting: the buffer is
    // flushed first, and on failure the line is lost
    let mut result = Ok(());
    if !pending.is_empty() && pending.len() + text.len() > BUFFER {
        result = flush(&mut pending);
    }
    if result.is_ok() {
        pending.extend_from_slice(text.as_bytes());
        result = flush(&mut pending);
    }
    DIRTY.store(!pending.is_empty(), Ordering::SeqCst);
    result
}

fn flush(pending: &mut Vec<u8>) -> Result<(), String> {
    while !pending.is_empty() {
        let n = unsafe { libc::write(2, pending.as_ptr().cast(), pending.len()) };
        if n < 0 {
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if errno == libc::EINTR {
                continue;
            }
            return Err(py::os_line(errno, None));
        }
        pending.drain(..n as usize);
    }
    Ok(())
}

/// The process's exit status once the interpreter has flushed stderr at
/// the end: 120 when there was a line left to write and it still can't be.
pub fn exit_status(code: i32) -> i32 {
    if NONE.load(Ordering::SeqCst) || !DIRTY.load(Ordering::SeqCst) {
        return code;
    }
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if flush(&mut pending).is_err() {
        120
    } else {
        code
    }
}

/// Ctrl-C's status, from the signal handler, where nothing may be locked:
/// 120 if a line is still waiting (it is not tried again; the writes that
/// failed before it fail the same way), else 0.
pub fn interrupted_status() -> i32 {
    if !NONE.load(Ordering::SeqCst) && DIRTY.load(Ordering::SeqCst) {
        120
    } else {
        0
    }
}

pub fn exit(code: i32) -> ! {
    std::process::exit(exit_status(code))
}
