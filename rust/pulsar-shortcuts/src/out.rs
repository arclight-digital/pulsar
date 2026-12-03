//! The original's print()s, and how Python ends when one fails. Its stdout,
//! when not a terminal, is block-buffered: what it prints comes out at exit
//! (or just before a traceback), after anything on stderr and after what
//! the commands it runs (sharing that stdout) wrote; so here it is held
//! until then. A print to it fails
//! only at that flush, which says "Exception ignored while flushing
//! sys.stdout:" and the error on stderr, and the status is 120, whatever
//! the program returned. On a terminal it is line-buffered: each line goes
//! out as printed. Its stderr is line-buffered: a print to it that can't be
//! written raises OSError there and then, and the line stays in the buffer,
//! so the flush at exit fails too and the status is 120.
//! (From rust/pulsar-screen/src/out.rs, with stdout held to the exit.)

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};
use std::sync::Mutex;

static STDERR_FAILED: AtomicBool = AtomicBool::new(false);
static STDOUT_FAILED: AtomicBool = AtomicBool::new(false);
/// The errno of a line to a terminal that failed and isn't reported yet.
static STDOUT_ERRNO: AtomicI32 = AtomicI32::new(0);
/// What was printed and not yet written.
static HELD: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// str() of the OSError a failed write raised.
fn os_text(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => crate::run::errno_text(n),
        None => e.to_string(),
    }
}

/// print(text, file=sys.stderr): Err is the OSError it raised.
pub fn eprint(text: &str) -> Result<(), crate::run::Raised> {
    let line = format!("{text}\n");
    let mut err = std::io::stderr();
    err.write_all(line.as_bytes()).and_then(|()| err.flush()).map_err(|e| {
        STDERR_FAILED.store(true, SeqCst);
        let n = e.raw_os_error().unwrap_or(libc::EIO);
        crate::run::Raised::new(crate::run::os_error_class(n), os_text(&e))
    })
}

fn stdout_is_terminal() -> bool {
    unsafe { libc::isatty(1) == 1 }
}

/// print(text): held for the exit, or written now to a terminal.
pub fn print(text: &str) {
    let line = format!("{text}\n");
    if stdout_is_terminal() {
        let mut out = std::io::stdout().lock();
        if let Err(e) = out.write_all(line.as_bytes()).and_then(|()| out.flush()) {
            let _ = STDOUT_ERRNO.compare_exchange(0, e.raw_os_error().unwrap_or(libc::EIO), SeqCst, SeqCst);
        }
        return;
    }
    HELD.lock().unwrap_or_else(|p| p.into_inner()).extend_from_slice(line.as_bytes());
}

/// What was printed, written out now, as Python flushes stdout before it
/// prints a traceback; a failure is said only at exit (that flush ignored
/// it, and the one at exit fails again).
pub fn flush_held() {
    let held = std::mem::take(&mut *HELD.lock().unwrap_or_else(|p| p.into_inner()));
    if !held.is_empty() {
        let mut out = std::io::stdout().lock();
        if let Err(e) = out.write_all(&held).and_then(|()| out.flush()) {
            let _ = STDOUT_ERRNO.compare_exchange(0, e.raw_os_error().unwrap_or(libc::EIO), SeqCst, SeqCst);
        }
    }
}

/// Python's flush of stdout at exit: a write that failed is said on stderr.
pub fn flush_at_exit() {
    flush_held();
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
