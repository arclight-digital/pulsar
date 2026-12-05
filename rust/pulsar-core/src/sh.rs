//! Text for and from a shell: a command's output as a variable keeps it,
//! a word quoted for sh or for tmux, an errno in the C library's words, and
//! an age in minutes, hours or days. Paths are std::path's and files
//! std::fs's; nothing here stands in for a command.

/// What `$(...)` makes of output: NUL bytes dropped, trailing newlines gone.
pub fn subst_bytes(out: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = out.iter().copied().filter(|&b| b != 0).collect();
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// An errno's text as the C library words it (what coreutils, bash and
/// Python's strerror print).
pub fn strerror(n: i32) -> String {
    unsafe { std::ffi::CStr::from_ptr(libc::strerror(n)).to_string_lossy().into_owned() }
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
