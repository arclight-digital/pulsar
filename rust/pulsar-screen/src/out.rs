//! The original's print()s, and how Python ends when one fails. Python's
//! stderr is line-buffered: a print to it that can't be written raises
//! OSError there and then, and the line stays in the buffer, so the flush at
//! exit fails too and the status is 120. Its stdout (not a terminal) is
//! block-buffered: a print to it fails only at that flush, which says
//! "Exception ignored while flushing sys.stdout:" and the error on stderr,
//! and the status is 120 there too, whatever the program returned.

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};

static STDERR_FAILED: AtomicBool = AtomicBool::new(false);
static STDOUT_FAILED: AtomicBool = AtomicBool::new(false);
/// The errno of a print to stdout that failed and isn't reported yet.
static STDOUT_ERRNO: AtomicI32 = AtomicI32::new(0);

/// str() of the OSError a failed write raised.
fn os_text(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => crate::run::errno_text(n),
        None => e.to_string(),
    }
}

/// stderr, for a writer: a failed write is remembered for the exit status.
pub struct Stderr;

impl Write for Stderr {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        std::io::stderr().write(buf).inspect_err(|_| STDERR_FAILED.store(true, SeqCst))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stderr().flush().inspect_err(|_| STDERR_FAILED.store(true, SeqCst))
    }
}

/// print(text, file=sys.stderr): Err is str() of the OSError it raised.
pub fn eprint(text: &str) -> Result<(), String> {
    let line = format!("{text}\n");
    Stderr.write_all(line.as_bytes()).and_then(|()| Stderr.flush()).map_err(|e| os_text(&e))
}

/// print(text): a failure shows at exit (finish).
pub fn print(text: &str) {
    let line = format!("{text}\n");
    let mut out = std::io::stdout().lock();
    if let Err(e) = out.write_all(line.as_bytes()).and_then(|()| out.flush()) {
        STDOUT_ERRNO.store(e.raw_os_error().unwrap_or(libc::EIO), SeqCst);
    }
}

/// Python's flush of stdout at exit: a print that failed is said on stderr.
pub fn flush_at_exit() {
    let n = STDOUT_ERRNO.swap(0, SeqCst);
    if n != 0 {
        STDOUT_FAILED.store(true, SeqCst);
        let class = crate::run::os_error_class(n);
        let _ = eprint(&format!("Exception ignored while flushing sys.stdout:\n{class}: {}", crate::run::errno_text(n)));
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
