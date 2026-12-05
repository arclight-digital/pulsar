//! The text filters (awk, sed, grep, sort, tr, cut, head, tail, wc, uniq,
//! tac, paste, od), run by this program (rust/pulsar-filters) where the
//! CLI used to start the commands: this program run again as the tool,
//! so a pipeline's pipes, statuses and SIGPIPE are a process's, as they
//! were. What the crate's tool doesn't do, the real tool is started for.

use std::ffi::OsString;
use std::process::Command;

/// This program's first argument when it is to be a filter; the tool's
/// name and its own arguments follow.
pub const ARG: &str = "__filter";

/// Whether `prog` is a tool this program is.
pub fn is(prog: &std::ffi::OsStr) -> bool {
    prog.to_str().is_some_and(|p| pulsar_filters::TOOLS.contains(&p))
}

/// This program, however it was started: the kernel's link to the running
/// binary, which outlives an update that replaces the file.
pub const SELF: &str = "/proc/self/exe";

/// `prog`, as a command to add arguments to: this program as that tool
/// when it is one, the command of that name otherwise. Only for a program
/// this one starts itself, never a word handed to sudo, sh or ssh.
pub fn program<S: AsRef<std::ffi::OsStr>>(prog: S) -> Command {
    let prog = prog.as_ref();
    // (a unit test's own program is the test harness, not this one)
    if !cfg!(test) && is(prog) {
        let mut c = Command::new(SELF);
        c.arg(ARG).arg(prog);
        c
    } else {
        Command::new(prog)
    }
}

/// What main does for ARG: the tool on this process's stdin, stdout and
/// stderr.
pub fn main(args: &[OsString]) -> ! {
    use std::os::unix::ffi::OsStrExt;
    let Some(tool) = args.first().and_then(|t| t.to_str()) else {
        eprintln!("pulsar: {ARG} wants a tool's name");
        std::process::exit(2)
    };
    let rest: Vec<Vec<u8>> = args[1..].iter().map(|a| a.as_bytes().to_vec()).collect();
    std::process::exit(pulsar_filters::run_std(tool, &rest))
}
