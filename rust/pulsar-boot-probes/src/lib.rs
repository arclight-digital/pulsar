//! pulsar-boot-probes -- what the boot report doesn't look at, looked at on
//! the booted machine.
//!
//! Each probe is its own program (src/bin): it prints what it saw and exits 0
//! for pass, 1 for fail. The gate (pulsar-gate boot-check --probe, through
//! assemble) puts them in a thin layer on the image under test, without
//! their probe- prefix, and a unit runs them once the boot has reached
//! multi-user.target; the runner prints "== NAME", the probe's output, and
//! "PASS NAME" or "FAIL NAME". They are never in a shipped image.
//!
//! What they share: the commands they run, with their output passed
//! through, and the files they read, under $PULSAR_PROBE_ROOT when it is set
//! (the crate's tests; unset on the booted machine).

use std::io::Write;
use std::process::{Command, Stdio};

/// A path on the machine, under $PULSAR_PROBE_ROOT when the tests set it.
pub fn path(p: &str) -> String {
    format!("{}{p}", std::env::var("PULSAR_PROBE_ROOT").unwrap_or_default())
}

/// A line to stdout, flushed before the next command writes its own.
pub fn say(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{s}");
    let _ = o.flush();
}

fn command(argv: &[&str]) -> Command {
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]);
    c
}

/// A command's exit status: its code, 128 + the signal that ended it, 127
/// when it can't be started (said on stderr).
fn status(r: std::io::Result<std::process::ExitStatus>, name: &str) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    match r {
        Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        Err(e) => {
            eprintln!("{name}: {}", if e.kind() == std::io::ErrorKind::NotFound { "command not found".into() } else { e.to_string() });
            127
        }
    }
}

/// Runs a command with stdout and stderr passed through.
pub fn run(argv: &[&str]) -> i32 {
    status(command(argv).status(), argv[0])
}

/// Runs a command with stderr thrown away.
pub fn run_quiet(argv: &[&str]) -> i32 {
    status(command(argv).stderr(Stdio::null()).status(), argv[0])
}

/// A command's stdout (trailing newlines gone), and its
/// status; stderr passed through, or thrown away with `quiet`.
pub fn capture(argv: &[&str], quiet: bool) -> (i32, String) {
    let mut c = command(argv);
    c.stdin(Stdio::inherit()).stderr(if quiet { Stdio::null() } else { Stdio::inherit() });
    match c.output() {
        Ok(o) => (status(Ok(o.status), argv[0]), String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string()),
        Err(e) => (status(Err(e), argv[0]), String::new()),
    }
}

/// The lines of a command's stdout, less the empty ones.
pub fn lines(argv: &[&str]) -> Vec<String> {
    capture(argv, false).1.split('\n').map(str::to_string).filter(|l| !l.is_empty()).collect()
}

/// The process is there and may be signalled.
pub fn alive(pid: &str) -> bool {
    match pid.parse::<libc::pid_t>() {
        // SAFETY: signal 0 sends nothing; it only checks
        Ok(p) if p > 0 => unsafe { libc::kill(p, 0) == 0 },
        _ => false,
    }
}

/// The wall clock, in whole seconds.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Whether a line of the text is exactly `line`.
pub fn has_line(text: &str, line: &str) -> bool {
    text.split('\n').any(|l| l == line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alive_is_a_process_that_is_there() {
        assert!(alive(&std::process::id().to_string()));
        assert!(!alive("0") && !alive("") && !alive("x") && !alive("-1"));
    }

    #[test]
    fn a_line_is_matched_whole() {
        assert!(has_line("a\ngroup::---\nb", "group::---"));
        assert!(!has_line("a\ngroup::--- \nb", "group::---"));
    }
}
