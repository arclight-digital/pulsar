//! The original's writes to stdout and stderr, and how Python ends when one
//! fails. Its stderr is line-buffered: a write to it that fails raises there
//! and then, and the flush at exit fails too, so the status is 120. Its
//! stdout (not a terminal) is block-buffered: a write to it fails only at
//! that flush, which says "Exception ignored while flushing sys.stdout:"
//! and the error on stderr, and the status is 120 there too, whatever the
//! program returned. (From pulsar-screen's.)

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};

static STDERR_FAILED: AtomicBool = AtomicBool::new(false);
static STDOUT_FAILED: AtomicBool = AtomicBool::new(false);
/// The errno of a write to stdout that failed and isn't reported yet.
static STDOUT_ERRNO: AtomicI32 = AtomicI32::new(0);

/// Bytes to stderr; a failure is remembered for the exit status.
pub fn eprint_bytes(b: &[u8]) -> Result<(), ()> {
    let mut err = std::io::stderr().lock();
    err.write_all(b).and_then(|()| err.flush()).map_err(|_| STDERR_FAILED.store(true, SeqCst))
}

/// print(text, file=sys.stderr)
pub fn eprint(text: &crate::pystr::PyStr) {
    let mut b = text.stderr_bytes();
    b.push(b'\n');
    let _ = eprint_bytes(&b);
}

/// Bytes to stdout: a failure shows at exit (finish).
pub fn print_bytes(b: &[u8]) {
    let mut out = std::io::stdout().lock();
    if let Err(e) = out.write_all(b).and_then(|()| out.flush()) {
        if STDOUT_ERRNO.load(SeqCst) == 0 {
            STDOUT_ERRNO.store(e.raw_os_error().unwrap_or(libc::EIO), SeqCst);
        }
    }
}

/// Python's flush of stdout at exit: a write that failed is said on stderr.
pub fn flush_at_exit() {
    let n = STDOUT_ERRNO.swap(0, SeqCst);
    if n != 0 {
        STDOUT_FAILED.store(true, SeqCst);
        let class = crate::run::os_error_class(n);
        let text = format!("Exception ignored while flushing sys.stdout:\n{class}: {}\n", crate::run::errno_text(n));
        let _ = eprint_bytes(text.as_bytes());
    }
}

/// The status Python exits with: `code`, or 120 when a flush at exit
/// failed.
pub fn finish(code: i32) -> i32 {
    flush_at_exit();
    if STDOUT_FAILED.load(SeqCst) || STDERR_FAILED.load(SeqCst) {
        120
    } else {
        code
    }
}
