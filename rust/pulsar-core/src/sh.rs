//! What the shell did for the CLI's parts, done the same way: coreutils'
//! dirname and basename, a command substitution's text, and the external
//! commands git.sh ran by name (realpath, head) with the same arguments.
//! Paths are byte strings, as bash holds them: `"${wt}/.git"` is a
//! concatenation, not a path join, so a folder given with a trailing slash
//! stays as written.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};

/// coreutils' dirname
pub fn dirname(p: &str) -> String {
    String::from_utf8_lossy(&dirname_b(p.as_bytes())).into_owned()
}

/// coreutils' basename (no suffix)
pub fn basename(p: &str) -> String {
    String::from_utf8_lossy(&basename_b(p.as_bytes())).into_owned()
}

/// dirname of a byte string
pub fn dirname_b(p: &[u8]) -> Vec<u8> {
    let t = trim_slashes(p);
    if t.is_empty() {
        return if p.first() == Some(&b'/') { b"/".to_vec() } else { b".".to_vec() };
    }
    match t.iter().rposition(|&c| c == b'/') {
        None => b".".to_vec(),
        Some(i) => {
            let d = trim_slashes(&t[..i]);
            if d.is_empty() {
                b"/".to_vec()
            } else {
                d.to_vec()
            }
        }
    }
}

/// basename of a byte string
pub fn basename_b(p: &[u8]) -> Vec<u8> {
    let t = trim_slashes(p);
    if t.is_empty() {
        return if p.first() == Some(&b'/') { b"/".to_vec() } else { Vec::new() };
    }
    match t.iter().rposition(|&c| c == b'/') {
        None => t.to_vec(),
        Some(i) => t[i + 1..].to_vec(),
    }
}

fn trim_slashes(p: &[u8]) -> &[u8] {
    let mut e = p.len();
    while e > 0 && p[e - 1] == b'/' {
        e -= 1;
    }
    &p[..e]
}

/// What `$(...)` makes of output: NUL bytes dropped, trailing newlines gone.
pub fn subst_bytes(out: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = out.iter().copied().filter(|&b| b != 0).collect();
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// `$(prog args...)`, its stderr kept (`quiet`: thrown away, as with
/// `2>/dev/null`, which also covers the shell's own "command not found").
/// Whether it exited 0, and its output as the substitution keeps it.
pub fn subst(prog: &str, args: &[&[u8]], quiet: bool) -> (bool, Vec<u8>) {
    let mut c = Command::new(prog);
    c.args(args.iter().map(|a| OsStr::from_bytes(a))).stdin(Stdio::inherit()).stdout(Stdio::piped());
    // output() would take stderr too: it goes where this program's goes
    c.stderr(if quiet { Stdio::null() } else { Stdio::inherit() });
    match c.output() {
        Ok(o) => (o.status.success(), subst_bytes(&o.stdout)),
        Err(e) => {
            if !quiet {
                let why = if e.kind() == std::io::ErrorKind::NotFound {
                    "command not found".to_string()
                } else {
                    strerror(e.raw_os_error().unwrap_or(0))
                };
                eprintln!("{prog}: {why}");
            }
            (false, Vec::new())
        }
    }
}

/// `$(head -n 1 "$f")`: the file's first line (the command's complaint, if
/// any, on stderr, and nothing).
pub fn head1(f: &[u8]) -> Vec<u8> {
    // head in this process (rust/pulsar-filters); the command for what that doesn't do
    match pulsar_filters::try_bytes("head", &[b"-n", b"1", f], b"") {
        Ok(r) => {
            if !r.err.is_empty() {
                use std::io::Write;
                let _ = std::io::stderr().write_all(&r.err);
            }
            subst_bytes(&r.out)
        }
        Err(_) => subst("head", &[b"-n", b"1", f], false).1,
    }
}

/// An errno's text as the C library words it (what coreutils, bash and
/// Python's strerror print).
pub fn strerror(n: i32) -> String {
    unsafe { std::ffi::CStr::from_ptr(libc::strerror(n)).to_string_lossy().into_owned() }
}

/// `[ -f p ]` (a link followed)
pub fn is_file(p: &[u8]) -> bool {
    !p.is_empty() && std::fs::metadata(OsStr::from_bytes(p)).map_or(false, |m| m.is_file())
}

/// `[ -d p ]` (a link followed)
pub fn is_dir(p: &[u8]) -> bool {
    !p.is_empty() && std::fs::metadata(OsStr::from_bytes(p)).map_or(false, |m| m.is_dir())
}

/// `[ -L p ]`
pub fn is_link(p: &[u8]) -> bool {
    !p.is_empty() && std::fs::symlink_metadata(OsStr::from_bytes(p)).map_or(false, |m| m.file_type().is_symlink())
}

/// `"$a$b..."`
pub fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// sq: single-quoted for sh, whatever the text holds (a ' inside as
/// '\''). For a file other shells will parse long after this one has
/// exited, such as a shim. (common.sh's sq)
pub fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// tq: one word for tmux's command parser: single-quoted, and a ' inside
/// as '"'"'. (common.sh's tq)
pub fn tq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r#"'"'"'"#))
}

/// human_age: 75 -> 1m, 7300 -> 2h 1m, 200000 -> 2d 7h, with bash's
/// arithmetic (division toward zero, a negative age in minutes); as
/// `$(human_age t)` has it, without the newline. (common.sh's human_age)
pub fn human_age(t: i64) -> String {
    if t < 3600 {
        format!("{}m", t / 60)
    } else if t < 86400 {
        format!("{}h {}m", t / 3600, t % 3600 / 60)
    } else {
        format!("{}d {}h", t / 86400, t % 86400 / 3600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirname_and_basename_as_coreutils() {
        for (p, d, b) in [
            ("/a/b", "/a", "b"),
            ("/a/b/", "/a", "b"),
            ("a", ".", "a"),
            ("/", "/", "/"),
            ("//", "/", "/"),
            ("", ".", ""),
            ("a//b//", "a", "b"),
            ("/a", "/", "a"),
            ("x/.git", "x", ".git"),
        ] {
            assert_eq!(dirname(p), d, "dirname {p:?}");
            assert_eq!(basename(p), b, "basename {p:?}");
        }
    }

    #[test]
    fn sq_and_tq_quote_a_single_quote_for_their_parsers() {
        assert_eq!(sq("it's"), r"'it'\''s'");
        assert_eq!(sq(""), "''");
        assert_eq!(sq("a b$c"), "'a b$c'");
        assert_eq!(tq("it's"), r#"'it'"'"'s'"#);
        assert_eq!(tq("''"), r#"''"'"''"'"''"#);
    }

    #[test]
    fn human_age_in_minutes_hours_and_days() {
        for (t, s) in [(0, "0m"), (75, "1m"), (3599, "59m"), (3600, "1h 0m"), (7300, "2h 1m"), (86400, "1d 0h"), (200000, "2d 7h"), (-100, "-1m")] {
            assert_eq!(human_age(t), s, "{t}");
        }
    }

    #[test]
    fn subst_drops_nul_and_trailing_newlines() {
        assert_eq!(subst_bytes(b"a\0b\n\n"), b"ab");
        assert_eq!(subst_bytes(b"\na\n"), b"\na");
    }
}
