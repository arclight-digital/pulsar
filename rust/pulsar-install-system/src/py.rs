//! Python's own behavior where the original leans on it: str.isspace,
//! strip and splitlines, repr(), shlex's quote, join and split, int() of a
//! string, float() of bootc's size, os.path.realpath, the text an OSError
//! prints, and the strict UTF-8 decoding of a text-mode pipe.

use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::printable::is_printable;

/// str.isspace() for one character (Python 3.15's table: U+001C to U+001F
/// count, which Rust's char::is_whitespace leaves out).
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | '\u{1c}'..='\u{1f}'
            | ' '
            | '\u{85}'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

/// str.strip()
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// str.rstrip()
pub fn rstrip(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// str.splitlines(): \n, \r, \r\n, \v, \f, \x1c, \x1d, \x1e, \x85, U+2028
/// and U+2029 end a line; a break at the very end makes no empty line.
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let brk = matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if !brk {
            continue;
        }
        out.push(&s[start..i]);
        let mut end = i + c.len_utf8();
        if c == '\r' {
            if let Some(&(j, '\n')) = it.peek() {
                it.next();
                end = j + 1;
            }
        }
        start = end;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// What a text-mode pipe or file gives Python (newline=None): \r\n and a
/// lone \r read as \n.
pub fn newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// The last `n` characters of `s` (a [-n:] slice).
pub fn tail_chars(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    let skip = count - n;
    let at = s.char_indices().nth(skip).map_or(s.len(), |(i, _)| i);
    &s[at..]
}

/// repr() of a str.
pub fn repr(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for c in s.chars() {
        let n = c as u32;
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if is_printable(c) => out.push(c),
            _ if n <= 0xff => out.push_str(&format!("\\x{n:02x}")),
            _ if n <= 0xffff => out.push_str(&format!("\\u{n:04x}")),
            _ => out.push_str(&format!("\\U{n:08x}")),
        }
    }
    out.push(q);
    out
}

/// repr() of a path as Python holds it: bytes that aren't UTF-8 are the
/// lone surrogates os.fsdecode makes of them (shown as \udcXX).
pub fn repr_path(p: &Path) -> String {
    let b = p.as_os_str().as_bytes();
    let mut s = String::new();
    let mut escaped = Vec::new();
    for chunk in b.utf8_chunks() {
        s.push_str(chunk.valid());
        for &byte in chunk.invalid() {
            // a private-use stand-in, swapped for the escape after repr()
            escaped.push(byte);
            s.push('\u{f8ff}');
        }
    }
    if escaped.is_empty() {
        return repr(&s);
    }
    let r = repr(&s);
    let mut out = String::with_capacity(r.len());
    let mut it = escaped.into_iter();
    for c in r.chars() {
        if c == '\u{f8ff}' {
            match it.next() {
                Some(byte) => out.push_str(&format!("\\udc{byte:02x}")),
                None => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A path as an f-string shows it.
pub fn show(p: &Path) -> String {
    String::from_utf8_lossy(p.as_os_str().as_bytes()).into_owned()
}

// --- shlex --------------------------------------------------------------------

/// shlex.quote of a str.
pub fn quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    let safe = |b: u8| b.is_ascii_alphanumeric() || b"%+,-./:=@_".contains(&b);
    if s.bytes().all(safe) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// shlex.join
pub fn join<S: AsRef<str>>(args: &[S]) -> String {
    args.iter().map(|a| quote(a.as_ref())).collect::<Vec<_>>().join(" ")
}

/// shlex.split(s) (POSIX rules, no comments). Err is the ValueError's text.
pub fn split(s: &str) -> Result<Vec<String>, String> {
    const WS: &[char] = &[' ', '\t', '\r', '\n'];
    let mut out = Vec::new();
    let mut chars = s.chars();
    loop {
        // one read_token()
        let mut token = String::new();
        let mut quoted = false;
        // ' ' between words, 'a' in one, a quote or '\\' while in that
        let mut state = ' ';
        let mut escaped_state = 'a';
        let eof = loop {
            let next = chars.next();
            match state {
                ' ' => match next {
                    None => break true,
                    Some(c) if WS.contains(&c) => {
                        if !token.is_empty() || quoted {
                            break false;
                        }
                    }
                    Some('\\') => {
                        escaped_state = 'a';
                        state = '\\';
                    }
                    Some(c @ ('\'' | '"')) => state = c,
                    Some(c) => {
                        token.push(c);
                        state = 'a';
                    }
                },
                '\'' | '"' => {
                    quoted = true;
                    match next {
                        None => return Err("No closing quotation".into()),
                        Some(c) if c == state => state = 'a',
                        Some('\\') if state == '"' => {
                            escaped_state = '"';
                            state = '\\';
                        }
                        Some(c) => token.push(c),
                    }
                }
                '\\' => match next {
                    None => return Err("No escaped character".into()),
                    Some(c) => {
                        if escaped_state != 'a' && c != '\\' && c != escaped_state {
                            token.push('\\');
                        }
                        token.push(c);
                        state = escaped_state;
                    }
                },
                _ => match next {
                    None => break true,
                    Some(c) if WS.contains(&c) => {
                        state = ' ';
                        if !token.is_empty() || quoted {
                            break false;
                        }
                    }
                    Some(c @ ('\'' | '"')) => state = c,
                    Some('\\') => {
                        escaped_state = 'a';
                        state = '\\';
                    }
                    Some(c) => token.push(c),
                },
            }
        };
        if !token.is_empty() || quoted {
            out.push(token);
        }
        if eof {
            return Ok(out);
        }
    }
}

// --- int() and float() ----------------------------------------------------------

/// The code points of each run of ten decimal digits (unicodedata.decimal
/// 0 to 9) in the image's Python 3.15.2 (Unicode 17.0.0).
const DIGIT_ZEROS: &[u32] = &[
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6, 0xe50, 0xed0,
    0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90, 0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620,
    0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10, 0x104a0, 0x10d30, 0x10d40, 0x11066, 0x110f0, 0x11136,
    0x111d0, 0x112f0, 0x11450, 0x114d0, 0x11650, 0x116c0, 0x116d0, 0x116da, 0x11730, 0x118e0, 0x11950, 0x11bf0,
    0x11c50, 0x11d50, 0x11da0, 0x11de0, 0x11f50, 0x16130, 0x16a60, 0x16ac0, 0x16b50, 0x16d70, 0x1ccf0, 0x1d7ce,
    0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0, 0x1e5f1, 0x1e950, 0x1fbf0,
];

/// unicodedata.decimal(c), or None.
pub fn decimal(c: char) -> Option<u32> {
    let n = c as u32;
    let i = DIGIT_ZEROS.partition_point(|&z| z <= n);
    let zero = *DIGIT_ZEROS.get(i.checked_sub(1)?)?;
    (n - zero < 10).then_some(n - zero)
}

/// What int() and float() do to a non-ASCII string first
/// (_PyUnicode_TransformDecimalAndSpaceToASCII): decimal digits become
/// ASCII digits, spaces become ' ', and anything else ends it with '?'.
fn to_ascii_digits(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if (c as u32) < 127 {
            out.push(c);
        } else if is_space(c) {
            out.push(' ');
        } else if let Some(d) = decimal(c) {
            out.push(char::from(b'0' + d as u8));
        } else {
            out.push('?');
            break;
        }
    }
    out
}

const ASCII_SPACE: &[char] = &[' ', '\t', '\n', '\u{b}', '\u{c}', '\r'];

/// int(s) for a str: its value in plain decimal digits, or None for the
/// ValueError (anything but an optionally signed run of digits with single
/// underscores between them, spaces around it allowed; more than 4300
/// digits).
pub fn int(s: &str) -> Option<String> {
    let t = to_ascii_digits(s);
    let t = t.trim_matches(ASCII_SPACE);
    let (neg, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let b = body.as_bytes();
    if b.is_empty() || !b[0].is_ascii_digit() || !b[b.len() - 1].is_ascii_digit() {
        return None;
    }
    let mut digits = String::with_capacity(b.len());
    let mut prev_us = false;
    for &c in b {
        match c {
            b'0'..=b'9' => {
                digits.push(char::from(c));
                prev_us = false;
            }
            b'_' if !prev_us => prev_us = true,
            _ => return None,
        }
    }
    if digits.len() > 4300 {
        return None;
    }
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return Some("0".into());
    }
    Some(if neg { format!("-{trimmed}") } else { trimmed.to_string() })
}

/// An int's decimal digits as a float (what Python's arithmetic with it
/// gives, short of ints past 2**53 needing exact sums).
pub fn int_f64(s: &str) -> f64 {
    s.parse().unwrap_or(f64::INFINITY)
}

/// float(s) for the digits-and-dots run bootc's size line matched; Err is
/// the ValueError's text.
pub fn float(s: &str) -> Result<f64, String> {
    let t = to_ascii_digits(s);
    let t = t.trim_matches(ASCII_SPACE);
    let ok = !t.is_empty()
        && t.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && t.bytes().filter(|&b| b == b'.').count() <= 1
        && t.bytes().any(|b| b.is_ascii_digit());
    match t.parse::<f64>() {
        Ok(f) if ok => Ok(f),
        _ => Err(format!("could not convert string to float: {}", repr(s))),
    }
}

/// round(x, 3), correctly rounded as Python's is.
pub fn round3(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.3}").parse().unwrap_or(x)
}

// --- os.path --------------------------------------------------------------------

/// os.path.realpath(p) (strict=False): symlinks resolved as far as they go,
/// `..` taken after them, a missing part kept as it is written.
pub fn realpath(p: &[u8]) -> Vec<u8> {
    use std::collections::HashMap;
    use std::os::unix::ffi::OsStringExt;
    let trimmed = {
        let mut e = p.len();
        while e > 0 && p[e - 1] == b'/' {
            e -= 1;
        }
        &p[..e]
    };
    // the parts still to walk, last first; None marks a resolved link,
    // whose own path comes off the stack next
    let mut rest: Vec<Option<Vec<u8>>> = trimmed.split(|&b| b == b'/').rev().map(|s| Some(s.to_vec())).collect();
    let mut part_count = rest.len();
    let mut path: Vec<u8> = if p.starts_with(b"/") {
        b"/".to_vec()
    } else {
        std::env::current_dir().map(|d| d.into_os_string().into_vec()).unwrap_or_else(|_| b"/".to_vec())
    };
    let mut seen: HashMap<Vec<u8>, Option<Vec<u8>>> = HashMap::new();
    while part_count > 0 {
        let Some(name) = rest.pop() else { break };
        let Some(name) = name else {
            if let Some(Some(link)) = rest.pop() {
                seen.insert(link, Some(path.clone()));
            }
            continue;
        };
        part_count -= 1;
        if name.is_empty() || name == b"." {
            continue;
        }
        if name == b".." {
            let cut = path.iter().rposition(|&b| b == b'/').unwrap_or(0);
            path.truncate(cut);
            if path.is_empty() {
                path = b"/".to_vec();
            }
            continue;
        }
        let mut newpath = path.clone();
        if newpath != b"/" {
            newpath.push(b'/');
        }
        newpath.extend_from_slice(&name);
        let np = Path::new(std::ffi::OsStr::from_bytes(&newpath));
        match std::fs::symlink_metadata(np) {
            Ok(m) if !m.file_type().is_symlink() => {
                path = newpath;
                continue;
            }
            Ok(_) => {
                if let Some(v) = seen.get(&newpath) {
                    match v {
                        Some(resolved) => {
                            path = resolved.clone();
                            continue;
                        }
                        None => {
                            path = newpath;
                            continue;
                        }
                    }
                }
                match std::fs::read_link(np) {
                    Ok(target) => {
                        let target = target.into_os_string().into_vec();
                        if target.starts_with(b"/") {
                            path = b"/".to_vec();
                        }
                        seen.insert(newpath.clone(), None);
                        rest.push(Some(newpath));
                        rest.push(None);
                        let parts: Vec<Option<Vec<u8>>> =
                            target.split(|&b| b == b'/').rev().map(|s| Some(s.to_vec())).collect();
                        part_count += parts.len();
                        rest.extend(parts);
                        continue;
                    }
                    Err(_) => path = newpath,
                }
            }
            Err(_) => path = newpath,
        }
    }
    path
}

// --- OSError ----------------------------------------------------------------------

/// The OSError subclass Python raises for `errno`.
pub fn os_error_class(errno: i32) -> &'static str {
    match errno {
        libc::EPERM | libc::EACCES => "PermissionError",
        libc::EPIPE => "BrokenPipeError",
        libc::ENOENT => "FileNotFoundError",
        libc::EEXIST => "FileExistsError",
        libc::ENOTDIR => "NotADirectoryError",
        libc::EISDIR => "IsADirectoryError",
        libc::EAGAIN => "BlockingIOError",
        libc::EINTR => "InterruptedError",
        libc::ECHILD => "ChildProcessError",
        libc::ESRCH => "ProcessLookupError",
        libc::ETIMEDOUT => "TimeoutError",
        _ => "OSError",
    }
}

/// strerror(errno), as os.strerror gives it.
pub fn strerror(errno: i32) -> String {
    let full = std::io::Error::from_raw_os_error(errno).to_string();
    full.strip_suffix(&format!(" (os error {errno})")).unwrap_or(&full).to_string()
}

/// str() of the OSError `e` raised for `path`: "[Errno 2] No such file or
/// directory: '/x'".
pub fn os_text(e: &std::io::Error, path: Option<&Path>) -> String {
    let n = e.raw_os_error().unwrap_or(libc::EIO);
    match path {
        Some(p) => format!("[Errno {n}] {}: {}", strerror(n), repr_path(p)),
        None => format!("[Errno {n}] {}", strerror(n)),
    }
}

/// The last line of the traceback an uncaught OSError makes.
pub fn os_line(e: &std::io::Error, path: Option<&Path>) -> String {
    format!("{}: {}", os_error_class(e.raw_os_error().unwrap_or(libc::EIO)), os_text(e, path))
}

// --- strict UTF-8 -------------------------------------------------------------------

/// A UnicodeDecodeError's text.
fn decode_error(b: &[u8], start: usize, end: usize, why: &str) -> String {
    if end - start == 1 {
        format!("'utf-8' codec can't decode byte 0x{:02x} in position {start}: {why}", b[start])
    } else {
        format!("'utf-8' codec can't decode bytes in position {start}-{}: {why}", end - 1)
    }
}

/// The utf-8 incremental decoder (errors="strict") on `b`: the text, and
/// how many bytes at the end it holds back as the start of a character not
/// finished yet (none when `last`). Err is the UnicodeDecodeError's text,
/// its positions counted in `b`.
pub fn decode_strict(b: &[u8], last: bool) -> Result<(String, usize), String> {
    match std::str::from_utf8(b) {
        Ok(s) => Ok((s.to_string(), 0)),
        Err(e) => {
            let at = e.valid_up_to();
            match e.error_len() {
                None if !last => Ok((String::from_utf8_lossy(&b[..at]).into_owned(), b.len() - at)),
                None => Err(decode_error(b, at, b.len(), "unexpected end of data")),
                Some(n) if (0xC2..=0xF4).contains(&b[at]) => Err(decode_error(b, at, at + n, "invalid continuation byte")),
                Some(n) => Err(decode_error(b, at, at + n, "invalid start byte")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ints_as_python_reads_them() {
        assert_eq!(int(" 12 ").as_deref(), Some("12"));
        assert_eq!(int("1_000").as_deref(), Some("1000"));
        assert_eq!(int("-007").as_deref(), Some("-7"));
        assert_eq!(int("-0").as_deref(), Some("0"));
        assert_eq!(int("+5").as_deref(), Some("5"));
        assert_eq!(int("\u{661}\u{662}").as_deref(), Some("12"));
        assert_eq!(int("\u{a0}3\u{3000}").as_deref(), Some("3"));
        for bad in ["", "_1", "1_", "1__0", "1x", "- 5", "\u{1c}5", "0x10", "1.0", "5\u{1c}"] {
            assert_eq!(int(bad), None, "{bad:?}");
        }
        assert_eq!(int(&"9".repeat(4301)), None);
    }

    #[test]
    fn shlex_as_python_has_it() {
        assert_eq!(join(&["a b", "", "it's", "x=1,2:/p@q%+"]), "'a b' '' 'it'\"'\"'s' x=1,2:/p@q%+");
        assert_eq!(split("podman run  'a b' \"c\\\"d\\e\" f\\ g ''").unwrap(), ["podman", "run", "a b", "c\"d\\e", "f g", ""]);
        assert_eq!(split("'open").unwrap_err(), "No closing quotation");
        assert_eq!(split("end\\").unwrap_err(), "No escaped character");
        assert!(split("  ").unwrap().is_empty());
    }

    #[test]
    fn rounding_and_lines() {
        assert_eq!(round3(0.0625), 0.062);
        assert_eq!(round3(0.49999), 0.5);
        assert_eq!(splitlines("a\r\nb\x1cc\u{2028}d\n"), ["a", "b", "c", "d"]);
        assert_eq!(tail_chars("héllo", 3), "llo");
        assert_eq!(repr("a'b\u{7f}\u{200b}"), "\"a'b\\x7f\\u200b\"");
    }
}
