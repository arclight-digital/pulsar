//! What the three greenboot checks share: running a command for its output,
//! for its first lines, or for its status alone, and printing lines that a
//! closed stdout can't turn into a panic. A panic in the required check
//! would be a failed check, and a failed check is a reboot.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

/// A setting from the environment: unset and empty both take the default
pub fn env_or(name: &str, default: &str) -> String {
    match std::env::var_os(name) {
        Some(v) if !v.is_empty() => v.to_string_lossy().into_owned(),
        _ => default.to_string(),
    }
}

/// A line on stdout; a write that fails is dropped
pub fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// Raw bytes to stdout, as a child writing there would
pub fn put(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

/// A command's stdout, trailing newlines stripped and its stderr dropped,
/// and its status. A command that can't be started reads as empty output
/// and status 127.
pub fn capture(prog: &str, args: &[&str]) -> (String, i32) {
    match Command::new(prog).args(args).stdin(Stdio::inherit()).stderr(Stdio::null()).output() {
        Ok(o) => (String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string(), o.status.code().unwrap_or(1)),
        Err(_) => (String::new(), 127),
    }
}

/// The first n lines of a command's stdout and stderr together, as written
/// (the last one keeps or lacks its newline as it did). A command that
/// can't be started reads as one line that says so.
pub fn merged_head(prog: &str, args: &[&str], n: usize) -> Vec<u8> {
    let (mut reader, writer) = match std::io::pipe() {
        Ok(p) => p,
        Err(_) => return Vec::new(),
    };
    let err = match writer.try_clone() {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };
    let mut cmd = Command::new(prog);
    cmd.args(args).stdin(Stdio::inherit()).stdout(writer).stderr(err);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return format!("{prog}: command not found\n").into_bytes(),
    };
    // the pipe's write ends live in `cmd` until it goes
    drop(cmd);
    let mut all = Vec::new();
    let _ = reader.read_to_end(&mut all);
    let _ = child.wait();
    all.split_inclusive(|b| *b == b'\n').take(n).flatten().copied().collect()
}

/// Runs a command whose output goes straight to ours (its stderr dropped
/// when `quiet_stderr`). Its status, or 127 when it can't be started.
pub fn run(prog: &str, args: &[&str], quiet_stderr: bool) -> i32 {
    let mut cmd = Command::new(prog);
    cmd.args(args).stdin(Stdio::inherit()).stdout(Stdio::inherit());
    cmd.stderr(if quiet_stderr { Stdio::null() } else { Stdio::inherit() });
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(_) => {
            if !quiet_stderr {
                eprintln!("{prog}: command not found");
            }
            127
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_strips_only_trailing_newlines() {
        assert_eq!(capture("printf", &[" a b \n\n"]), (" a b ".to_string(), 0));
        assert_eq!(capture("printf", &["\n"]), (String::new(), 0));
    }

    #[test]
    fn merged_head_keeps_the_first_lines_as_written() {
        assert_eq!(merged_head("printf", &["1\n2\n3\n"], 2), b"1\n2\n");
        assert_eq!(merged_head("printf", &["1\n2"], 10), b"1\n2");
        assert_eq!(merged_head("printf", &[""], 1), b"");
    }
}
