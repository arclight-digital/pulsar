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
//! What they share: the commands they run, with their output passed through
//! as a shell probe's was, and the files they read, under $PULSAR_PROBE_ROOT
//! when it is set (the crate's tests; unset on the booted machine).
//! (Port of tests/boot-probes/*.sh; the checks, the commands they run and
//! the lines they print are the shell probes', word for word.)

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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

/// A command's exit status as the shell has it: its code, 128 + the signal
/// that ended it, 127 when it can't be started (said on stderr, as bash
/// says it).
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

/// Runs a command with stderr thrown away (`2>/dev/null`).
pub fn run_quiet(argv: &[&str]) -> i32 {
    status(command(argv).stderr(Stdio::null()).status(), argv[0])
}

/// A command's stdout, as `$(...)` has it (trailing newlines gone), and its
/// status; stderr passed through, or thrown away with `quiet`.
pub fn capture(argv: &[&str], quiet: bool) -> (i32, String) {
    let mut c = command(argv);
    c.stdin(Stdio::inherit()).stderr(if quiet { Stdio::null() } else { Stdio::inherit() });
    match c.output() {
        Ok(o) => (status(Ok(o.status), argv[0]), String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string()),
        Err(e) => (status(Err(e), argv[0]), String::new()),
    }
}

/// The lines of a command's stdout (a pipe into grep).
pub fn lines(argv: &[&str]) -> Vec<String> {
    capture(argv, false).1.split('\n').map(str::to_string).filter(|l| !l.is_empty()).collect()
}

/// `timeout SECS cmd...`: the command's status, or 124 once it has run SECS
/// seconds (it is sent SIGTERM then, and waited for).
pub fn run_timeout(argv: &[&str], limit: Duration) -> i32 {
    let mut child = match command(argv).spawn() {
        Ok(c) => c,
        Err(e) => return status(Err(e), argv[0]),
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return status(Ok(s), argv[0]),
            Ok(None) if start.elapsed() >= limit => {
                // SAFETY: kill(2) on the child's own pid, which it still is
                // (it has not been waited for)
                unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                let _ = child.wait();
                return 124;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return status(Err(e), argv[0]),
        }
    }
}

/// `kill -0 PID`: the process is there and may be signalled.
pub fn alive(pid: &str) -> bool {
    match pid.parse::<libc::pid_t>() {
        // SAFETY: signal 0 sends nothing; it only checks
        Ok(p) if p > 0 => unsafe { libc::kill(p, 0) == 0 },
        _ => false,
    }
}

/// `date +%s`
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `grep -qx LINE <<<"$text"`
pub fn has_line(text: &str, line: &str) -> bool {
    text.split('\n').any(|l| l == line)
}

#[cfg(test)]
mod tests {
    use super::*;

    // sh and sleep by their paths, never by a PATH lookup
    #[test]
    fn timeout_is_124_and_a_signal_is_128_plus_it() {
        let t = Instant::now();
        assert_eq!(run_timeout(&["/bin/sleep", "30"], Duration::from_millis(300)), 124);
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!(run_timeout(&["/bin/sh", "-c", "exit 7"], Duration::from_secs(5)), 7);
        assert_eq!(run_timeout(&["/bin/sh", "-c", "kill -TERM $$"], Duration::from_secs(5)), 143);
        assert_eq!(run_timeout(&["/nonexistent/probe-tool"], Duration::from_secs(5)), 127);
    }

    #[test]
    fn alive_is_kill_0() {
        assert!(alive(&std::process::id().to_string()));
        assert!(!alive("0") && !alive("") && !alive("x") && !alive("-1"));
    }

    #[test]
    fn grep_qx() {
        assert!(has_line("a\ngroup::---\nb", "group::---"));
        assert!(!has_line("a\ngroup::--- \nb", "group::---"));
    }
}
