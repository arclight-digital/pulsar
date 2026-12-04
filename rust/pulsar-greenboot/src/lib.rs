//! What the three greenboot checks share: running a command the way the
//! shell originals did (`$(cmd 2>/dev/null)`, `cmd 2>&1 | head -N`, `cmd ||
//! true`) and printing lines that a closed stdout can't turn into a panic. A
//! panic in the required check would be a failed check, and a failed check
//! is a reboot.
//!
//! (Port of the helpers system_files/usr/lib/greenboot/check/*/*.sh used
//! from the shell; each program's top comment names its original.)

use std::io::{Read, Write};
use std::process::{Command, Stdio};

/// `${NAME:-default}`: unset and empty both take the default
pub fn env_or(name: &str, default: &str) -> String {
    match std::env::var_os(name) {
        Some(v) if !v.is_empty() => v.to_string_lossy().into_owned(),
        _ => default.to_string(),
    }
}

/// `echo "$line"`; a write that fails is dropped, as echo's would be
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

/// `$(...)`: the text with its trailing newlines stripped, as bash does
pub fn strip_newlines(bytes: &[u8]) -> String {
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b'\n' {
        end -= 1;
    }
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// `$(prog args 2>/dev/null)` and its status: stdout, trailing newlines
/// stripped. A command that can't be started reads as empty output and
/// status 127, as "command not found" does in bash.
pub fn capture(prog: &str, args: &[&str]) -> (String, i32) {
    match Command::new(prog).args(args).stdin(Stdio::inherit()).stderr(Stdio::null()).output() {
        Ok(o) => (strip_newlines(&o.stdout), o.status.code().unwrap_or(1)),
        Err(_) => (String::new(), 127),
    }
}

/// `prog args 2>&1 | head -<n>`: the first n lines of stdout and stderr
/// together, as written (the last one keeps or lacks its newline as it
/// did). A command that can't be started says so, as bash would.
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
    head(&all, n)
}

/// The first n lines of bytes, as `head -n` prints them
pub fn head(bytes: &[u8], n: usize) -> Vec<u8> {
    let mut lines = 0;
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\n' {
            lines += 1;
            if lines == n {
                return bytes[..=i].to_vec();
            }
        }
    }
    bytes.to_vec()
}

/// `prog args [2>/dev/null] || true`: its output goes straight to ours.
/// Its status, or 127 when it can't be started.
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
    fn strips_only_trailing_newlines() {
        assert_eq!(strip_newlines(b" a b \n\n"), " a b ");
        assert_eq!(strip_newlines(b"\n"), "");
    }

    #[test]
    fn head_keeps_the_first_lines_as_written() {
        assert_eq!(head(b"1\n2\n3\n", 2), b"1\n2\n");
        assert_eq!(head(b"1\n2", 10), b"1\n2");
        assert_eq!(head(b"", 1), b"");
    }
}
