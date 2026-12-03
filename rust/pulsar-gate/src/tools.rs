//! What the developer tools' ports (lint-containerfile, shellcheck-cli,
//! port-check, theme-test-image, pre-push) share beyond src/sh.rs: lines as
//! `while read` and awk read them, a command whose output goes to a file,
//! and one whose errors go to /dev/null (bash's message for a command that
//! isn't there with them).

use std::io::{Read, Write};
use std::process::{Command, Stdio};

use crate::sh;

/// The lines `while IFS= read -r line` reads: NUL bytes dropped (bash's read
/// drops them), and with `|| [ -n "$line" ]` (`keep_last`) a last line with
/// no newline after it, when anything is left of it.
pub fn read_lines(data: &[u8], keep_last: bool) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut parts: Vec<&[u8]> = data.split(|&c| c == b'\n').collect();
    // what follows the last newline: a line only if read got something
    let last = parts.pop().unwrap_or(&[]);
    for p in parts {
        out.push(p.iter().copied().filter(|&c| c != 0).collect());
    }
    let last: Vec<u8> = last.iter().copied().filter(|&c| c != 0).collect();
    if keep_last && !last.is_empty() {
        out.push(last);
    }
    out
}

/// awk's records: the text split at newlines, a last one without a newline
/// included, none after a final newline.
pub fn records(data: &[u8]) -> Vec<&[u8]> {
    if data.is_empty() {
        return Vec::new();
    }
    let body = data.strip_suffix(b"\n").unwrap_or(data);
    body.split(|&c| c == b'\n').collect()
}

/// The number of newlines (`wc -l`).
pub fn wc_l(b: &[u8]) -> usize {
    b.iter().filter(|&&c| c == b'\n').count()
}

/// Where a command's stdout or stderr goes.
pub enum To<'a> {
    Inherit,
    Null,
    /// `> file`
    File(&'a str),
}

fn open(to: &To) -> Result<Stdio, std::io::Error> {
    Ok(match to {
        To::Inherit => Stdio::inherit(),
        To::Null => Stdio::null(),
        To::File(f) => Stdio::from(std::fs::File::create(f)?),
    })
}

/// `cmd > out 2> err`, with `input` on its stdin when given (a pipe from
/// printf), in folder `cwd` when given. Its status; a command that can't
/// start gets bash's status, and bash's message where its stderr goes.
pub fn run_to(name: &str, argv: &[String], input: Option<&[u8]>, out: To, err: To, cwd: Option<&str>) -> i32 {
    let (o, e) = match (open(&out), open(&err)) {
        (Ok(o), Ok(e)) => (o, e),
        (Err(x), _) | (_, Err(x)) => {
            let f = match (&out, &err) {
                (To::File(f), _) | (_, To::File(f)) => f.to_string(),
                _ => String::new(),
            };
            crate::say_err(&format!("{name}: {f}: {}", crate::py::strerror(x.raw_os_error().unwrap_or(libc::EIO))));
            return 1;
        }
    };
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]).stdout(o).stderr(e);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    crate::flush();
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(x) => {
            let (code, why) = why(&argv[0], &x);
            let msg = format!("{name}: {}: {why}\n", argv[0]);
            match err {
                To::Inherit => sh::put(true, msg.as_bytes()),
                To::Null => {}
                To::File(f) => {
                    if let Ok(mut fh) = std::fs::OpenOptions::new().append(true).open(f) {
                        let _ = fh.write_all(msg.as_bytes());
                    }
                }
            }
            return code;
        }
    };
    let writer = input.map(|i| {
        let mut w = child.stdin.take().expect("piped");
        let data = i.to_vec();
        std::thread::spawn(move || {
            let _ = w.write_all(&data);
        })
    });
    let code = sh::wait(&mut child);
    if let Some(w) = writer {
        let _ = w.join();
    }
    code
}

/// bash's status and words for a command it can't start.
fn why(cmd: &str, e: &std::io::Error) -> (i32, String) {
    match e.raw_os_error() {
        Some(libc::ENOENT) if !cmd.contains('/') => (127, "command not found".into()),
        Some(libc::ENOENT) => (127, "No such file or directory".into()),
        Some(libc::EACCES) => (126, "Permission denied".into()),
        Some(n) => (126, crate::py::strerror(n)),
        None => (126, e.to_string()),
    }
}

/// `$(cmd 2>/dev/null)`: its status and its whole output (read to the end:
/// nothing upstream of a pipe dies of SIGPIPE here).
pub fn quiet_capture(argv: &[String]) -> (i32, Vec<u8>) {
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]).stdout(Stdio::piped()).stderr(Stdio::null());
    crate::flush();
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(x) => return (why(&argv[0], &x).0, Vec::new()),
    };
    let mut out = Vec::new();
    if let Some(mut r) = child.stdout.take() {
        let _ = r.read_to_end(&mut out);
    }
    (sh::wait(&mut child), out)
}

/// `a | (cd dir && b)` under pipefail: a's stderr and b's output the
/// script's; the status the last one that failed, or 0.
pub fn pipe_in(name: &str, a: &[String], b: &[String], dir: &str) -> i32 {
    let mut ca = Command::new(&a[0]);
    ca.args(&a[1..]).stdout(Stdio::piped());
    let mut ka = sh::spawn(a, &mut ca, name).ok();
    let mut cb = Command::new(&b[0]);
    cb.args(&b[1..]).current_dir(dir);
    match ka.as_mut().and_then(|k| k.stdout.take()) {
        Some(o) => {
            cb.stdin(Stdio::from(o));
        }
        None => {
            cb.stdin(Stdio::null());
        }
    }
    let sb = match sh::spawn(b, &mut cb, name) {
        Ok(mut k) => sh::wait(&mut k),
        Err(code) => code,
    };
    let sa = match ka.as_mut() {
        Some(k) => sh::wait(k),
        None => 127,
    };
    if sb != 0 {
        sb
    } else {
        sa
    }
}

/// An EXIT trap's `rm ARGS...`: run by name, as the originals' traps ran
/// it, its output and errors the script's, its status ignored.
pub fn trap_rm(name: &str, args: &[&str]) {
    let mut argv = vec!["rm".to_string()];
    argv.extend(args.iter().map(|a| a.to_string()));
    run_to(name, &argv, None, To::Inherit, To::Inherit, None);
}

/// `x=$(mktemp ARGS)` under set -e.
pub fn mktemp(name: &str, args: &[&str]) -> sh::Sh<String> {
    let mut argv = vec!["mktemp"];
    argv.extend_from_slice(args);
    let (c, out) = sh::capture(name, &argv, sh::Io::Inherit);
    sh::e(c)?;
    Ok(out)
}

/// bash's `[ -r f ]` (access for the effective ids).
pub fn readable(p: &str) -> bool {
    let c = std::ffi::CString::new(p).unwrap_or_default();
    if p.is_empty() {
        return false;
    }
    // SAFETY: faccessat reads the path it is given
    unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::R_OK, libc::AT_EACCESS) == 0 }
}

/// bash's `[ -f f ]`: a regular file, links followed.
pub fn is_file(p: &str) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// Bytes contain a byte string, from `from` on: where it starts.
pub fn find(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
    if from > h.len() || n.len() > h.len() - from {
        return None;
    }
    (from..=h.len() - n.len()).find(|&i| &h[i..i + n.len()] == n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_as_read_reads_them() {
        assert_eq!(read_lines(b"a\nb", true), vec![b"a".to_vec(), b"b".to_vec()]);
        assert_eq!(read_lines(b"a\nb", false), vec![b"a".to_vec()]);
        assert_eq!(read_lines(b"a\n\0", true), vec![b"a".to_vec()]);
        assert_eq!(read_lines(b"a\0b\n\n", true), vec![b"ab".to_vec(), b"".to_vec()]);
        assert_eq!(records(b"a\n\nb"), vec![&b"a"[..], b"", b"b"]);
        assert_eq!(records(b"a\n"), vec![&b"a"[..]]);
        assert!(records(b"").is_empty());
        assert_eq!(find(b"xxdracut -y", b"dracut -", 0), Some(2));
        assert_eq!(find(b"ab", b"abc", 0), None);
    }
}
