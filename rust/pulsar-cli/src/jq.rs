//! jq's programs, run by this program (rust/pulsar-jq) where the CLI used
//! to start the jq command: the same arguments, the same stdout, stderr
//! and status. Two ways:
//!
//! - capture, subst, status: in this process, for a jq whose output the
//!   CLI takes or passes on.
//! - command(), or SELF with ARG as the first argument: this program run
//!   again as that jq, for a jq that is a stage of a pipeline or has its
//!   stdin, stdout or stderr sent somewhere. The pipes, the statuses and
//!   SIGPIPE are then a process's, as they were.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::process::Command;

/// This program, however it was started: the kernel's link to the running
/// binary, which outlives an update that replaces the file.
pub const SELF: &str = "/proc/self/exe";

/// Its first argument when it is to be jq; the rest are jq's own.
pub const ARG: &str = "__jq";

/// `jq`, as a command to add arguments to.
pub fn command() -> Command {
    let mut c = Command::new(SELF);
    c.arg(ARG);
    c
}

/// What main does for ARG: jq on this process's stdin, stdout and stderr.
pub fn main(args: &[OsString]) -> ! {
    let r = pulsar_jq::run_os(args, &mut || {
        let mut b = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut b);
        b
    });
    let _ = std::io::stderr().write_all(&r.err);
    let mut so = std::io::stdout().lock();
    let _ = so.write_all(&r.out);
    let _ = so.flush();
    std::process::exit(r.status)
}

/// `jq ARGS`, as run::capture has a command: its status and what it
/// printed. `input` is its stdin (None: this program's own, read only if
/// jq would read it); `quiet`, its stderr thrown away, else written to
/// this program's.
pub fn capture(args: &[&str], input: Option<&[u8]>, quiet: bool) -> (i32, Vec<u8>) {
    crate::common::flush();
    let r = match input {
        Some(b) => pulsar_jq::run(args, b),
        None => pulsar_jq::run_with(args, &mut || {
            let mut b = Vec::new();
            let _ = std::io::stdin().read_to_end(&mut b);
            b
        }),
    };
    if !quiet && !r.err.is_empty() {
        let _ = std::io::stderr().write_all(&r.err);
    }
    (r.status, r.out)
}

/// `$(jq ARGS)`: capture, its output as a command substitution keeps it.
pub fn subst(args: &[&str], input: Option<&[u8]>, quiet: bool) -> (i32, String) {
    let (st, out) = capture(args, input, quiet);
    (st, crate::run::subst_text(&out))
}

/// subst, with bash's warning for a NUL in the output.
pub fn subst_warn(args: &[&str], input: Option<&[u8]>, quiet: bool) -> (i32, String) {
    let (st, out) = capture(args, input, quiet);
    crate::run::warn_nul(&out);
    (st, crate::run::subst_text(&out))
}
