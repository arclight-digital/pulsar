//! The pieces of Python's own behavior the original's lines and refusals
//! lean on: a str made from bytes (latin-1 off the wire, surrogateescape
//! from the environment), repr() and what stderr shows of a str, int() of
//! a str (spaces, underscores, Unicode digits, the 4300-digit limit) and
//! arithmetic on what it gives, an OSError's repr and its traceback line,
//! and the paths pathlib, posixpath and tempfile make.

use std::cmp::Ordering;

use crate::printable::is_printable;

/// One code point of a Python str: a character, or a byte that wasn't
/// UTF-8 and became the lone surrogate U+DC80+byte (surrogateescape).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    C(char),
    Esc(u8),
}

/// os.fsdecode(b): UTF-8 where it is, each other byte an escape.
pub fn units(b: &[u8]) -> Vec<Unit> {
    let mut out = Vec::with_capacity(b.len());
    for chunk in b.utf8_chunks() {
        out.extend(chunk.valid().chars().map(Unit::C));
        out.extend(chunk.invalid().iter().map(|&x| Unit::Esc(x)));
    }
    out
}

/// bytes.decode('iso-8859-1'): each byte the character of that number.
pub fn latin1(b: &[u8]) -> String {
    b.iter().map(|&x| char::from(x)).collect()
}

/// str.encode('latin-1') of a str that came from latin1().
pub fn latin1_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|c| c as u32 as u8).collect()
}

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

/// str.split() with no separator.
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|p| !p.is_empty()).collect()
}

/// repr() of a str.
pub fn repr_units(s: &[Unit]) -> String {
    let has = |c: char| s.contains(&Unit::C(c));
    let q = if has('\'') && !has('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for u in s {
        let c = match *u {
            Unit::Esc(x) => {
                out.push_str(&format!("\\udc{x:02x}"));
                continue;
            }
            Unit::C(c) => c,
        };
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

/// repr() of a str.
pub fn repr(s: &str) -> String {
    repr_units(&s.chars().map(Unit::C).collect::<Vec<_>>())
}

/// repr() of a str made from bytes with surrogateescape (a path, a value
/// from the environment).
pub fn repr_bytes(b: &[u8]) -> String {
    repr_units(&units(b))
}

/// What sys.stderr (UTF-8, backslashreplace) writes for a str made from
/// bytes with surrogateescape: UTF-8 as it is, each escaped byte \udcXX.
pub fn show(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len());
    for chunk in b.utf8_chunks() {
        out.push_str(chunk.valid());
        for &x in chunk.invalid() {
            out.push_str(&format!("\\udc{x:02x}"));
        }
    }
    out
}

/// The first `n` characters of `s` (an [:n] slice).
pub fn head_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

// --- int() ------------------------------------------------------------------------

/// The code points of each run of ten decimal digits (unicodedata.decimal
/// 0 to 9) in the image's Python 3.15.2 (Unicode 17.0.0). Copied from
/// rust/pulsar-install-system/src/py.rs.
const DIGIT_ZEROS: &[u32] = &[
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6, 0xe50, 0xed0,
    0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90, 0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620,
    0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10, 0x104a0, 0x10d30, 0x10d40, 0x11066, 0x110f0, 0x11136,
    0x111d0, 0x112f0, 0x11450, 0x114d0, 0x11650, 0x116c0, 0x116d0, 0x116da, 0x11730, 0x118e0, 0x11950, 0x11bf0,
    0x11c50, 0x11d50, 0x11da0, 0x11de0, 0x11f50, 0x16130, 0x16a60, 0x16ac0, 0x16b50, 0x16d70, 0x1ccf0, 0x1d7ce,
    0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0, 0x1e5f1, 0x1e950, 0x1fbf0,
];

/// unicodedata.decimal(c), or None.
fn decimal(c: char) -> Option<u32> {
    let n = c as u32;
    let i = DIGIT_ZEROS.partition_point(|&z| z <= n);
    let zero = *DIGIT_ZEROS.get(i.checked_sub(1)?)?;
    (n - zero < 10).then_some(n - zero)
}

/// An int as Python holds one: a sign and its decimal digits, no leading
/// zeros ("0" for zero, never negative).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Int {
    neg: bool,
    mag: String,
}

impl Int {
    pub fn from_u64(n: u64) -> Int {
        Int { neg: false, mag: n.to_string() }
    }

    fn cmp_mag(a: &str, b: &str) -> Ordering {
        a.len().cmp(&b.len()).then_with(|| a.cmp(b))
    }

    /// The int as Python prints it.
    pub fn text(&self) -> String {
        if self.neg {
            format!("-{}", self.mag)
        } else {
            self.mag.clone()
        }
    }

    /// self * n, for a small positive n.
    pub fn mul(&self, n: u32) -> Int {
        if self.mag == "0" || n == 0 {
            return Int::from_u64(0);
        }
        let mut digits: Vec<u64> = self.mag.bytes().rev().map(|d| u64::from(d - b'0')).collect();
        let mut carry = 0u64;
        for d in digits.iter_mut() {
            let v = *d * u64::from(n) + carry;
            *d = v % 10;
            carry = v / 10;
        }
        while carry > 0 {
            digits.push(carry % 10);
            carry /= 10;
        }
        let mag: String = digits.iter().rev().map(|&d| char::from(b'0' + d as u8)).collect();
        Int { neg: self.neg, mag }
    }

    /// The value if it fits an i64.
    pub fn to_i64(&self) -> Option<i64> {
        self.text().parse().ok()
    }

    /// The value if it fits a u64 (and is not negative).
    pub fn to_u64(&self) -> Option<u64> {
        if self.neg {
            return None;
        }
        self.mag.parse().ok()
    }

    pub fn is_positive(&self) -> bool {
        !self.neg && self.mag != "0"
    }
}

impl PartialOrd for Int {
    fn partial_cmp(&self, other: &Int) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Int {
    fn cmp(&self, other: &Int) -> Ordering {
        match (self.neg, other.neg) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => Int::cmp_mag(&self.mag, &other.mag),
            (true, true) => Int::cmp_mag(&other.mag, &self.mag),
        }
    }
}

/// What int() does to a str that isn't all ASCII first
/// (_PyUnicode_TransformDecimalAndSpaceToASCII): decimal digits become
/// ASCII digits, spaces ' ', and anything else ends it with '?'.
fn to_ascii_digits(s: &[Unit]) -> String {
    if s.iter().all(|u| matches!(u, Unit::C(c) if c.is_ascii())) {
        return s.iter().map(|u| if let Unit::C(c) = u { *c } else { '?' }).collect();
    }
    let mut out = String::with_capacity(s.len());
    for u in s {
        match *u {
            Unit::C(c) if (c as u32) < 127 => out.push(c),
            Unit::C(c) if is_space(c) => out.push(' '),
            Unit::C(c) if decimal(c).is_some() => out.push(char::from(b'0' + decimal(c).unwrap() as u8)),
            _ => {
                out.push('?');
                break;
            }
        }
    }
    out
}

const ASCII_SPACE: &[char] = &[' ', '\t', '\n', '\u{b}', '\u{c}', '\r'];

/// int(s) for a str. Err is the ValueError's text: "invalid literal ..."
/// with the str's repr cut at 200 characters (%.200R), or the 4300-digit
/// limit's words.
pub fn int_units(s: &[Unit]) -> Result<Int, String> {
    let invalid = || {
        let r = repr_units(s);
        format!("invalid literal for int() with base 10: {}", head_chars(&r, 200))
    };
    let t = to_ascii_digits(s);
    let t = t.trim_matches(ASCII_SPACE);
    let (neg, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let b = body.as_bytes();
    if b.is_empty() || !b[0].is_ascii_digit() || !b[b.len() - 1].is_ascii_digit() {
        return Err(invalid());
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
            _ => return Err(invalid()),
        }
    }
    if digits.len() > 4300 {
        return Err(format!(
            "Exceeds the limit (4300 digits) for integer string conversion: value has {} digits; \
             use sys.set_int_max_str_digits() to increase the limit",
            digits.len()
        ));
    }
    let mag = digits.trim_start_matches('0');
    if mag.is_empty() {
        return Ok(Int::from_u64(0));
    }
    Ok(Int { neg, mag: mag.to_string() })
}

/// int(s) for a str of latin-1 characters (a header's value).
pub fn int(s: &str) -> Result<Int, String> {
    int_units(&s.chars().map(Unit::C).collect::<Vec<_>>())
}

// --- OSError ------------------------------------------------------------------------

/// The OSError subclass Python raises for `errno`.
pub fn os_error_class(errno: i32) -> &'static str {
    match errno {
        libc::EPERM | libc::EACCES => "PermissionError",
        libc::EPIPE | libc::ESHUTDOWN => "BrokenPipeError",
        libc::ENOENT => "FileNotFoundError",
        libc::EEXIST => "FileExistsError",
        libc::ENOTDIR => "NotADirectoryError",
        libc::EISDIR => "IsADirectoryError",
        libc::EAGAIN | libc::EALREADY | libc::EINPROGRESS => "BlockingIOError",
        libc::EINTR => "InterruptedError",
        libc::ECHILD => "ChildProcessError",
        libc::ESRCH => "ProcessLookupError",
        libc::ETIMEDOUT => "TimeoutError",
        libc::ECONNRESET => "ConnectionResetError",
        libc::ECONNABORTED => "ConnectionAbortedError",
        libc::ECONNREFUSED => "ConnectionRefusedError",
        _ => "OSError",
    }
}

/// strerror(errno), as os.strerror gives it.
pub fn strerror(errno: i32) -> String {
    let full = std::io::Error::from_raw_os_error(errno).to_string();
    full.strip_suffix(&format!(" (os error {errno})")).unwrap_or(&full).to_string()
}

pub fn errno_of(e: &std::io::Error) -> i32 {
    e.raw_os_error().unwrap_or(libc::EIO)
}

/// repr() of the OSError for `errno` (a filename, when it had one, is not
/// in its args and so not in the repr): "FileNotFoundError(2, 'No such
/// file or directory')".
pub fn os_repr(errno: i32) -> String {
    format!("{}({errno}, {})", os_error_class(errno), repr(&strerror(errno)))
}

/// The last line of the traceback an OSError makes, for a file when it
/// was raised for one: "FileNotFoundError: [Errno 2] No such file or
/// directory: '/x'".
pub fn os_line(errno: i32, file: Option<&[u8]>) -> String {
    let class = os_error_class(errno);
    match file {
        Some(f) => format!("{class}: [Errno {errno}] {}: {}", strerror(errno), repr_bytes(f)),
        None => format!("{class}: [Errno {errno}] {}", strerror(errno)),
    }
}

// --- paths ------------------------------------------------------------------------

/// str(pathlib.Path(p)): repeated slashes and "." parts dropped, no
/// trailing slash, two leading slashes kept as two (POSIX lets them mean
/// something), "." for nothing.
pub fn pathlib_str(p: &[u8]) -> Vec<u8> {
    let root: &[u8] = if p.starts_with(b"//") && !p.starts_with(b"///") {
        b"//"
    } else if p.starts_with(b"/") {
        b"/"
    } else {
        b""
    };
    let parts: Vec<&[u8]> = p.split(|&b| b == b'/').filter(|s| !s.is_empty() && *s != b".").collect();
    let mut out = root.to_vec();
    out.extend_from_slice(&parts.join(&b"/"[..]));
    if out.is_empty() {
        out.push(b'.');
    }
    out
}

/// os.path.normpath(p)
pub fn normpath(p: &[u8]) -> Vec<u8> {
    if p.is_empty() {
        return b".".to_vec();
    }
    let initial: usize = if p.starts_with(b"//") && !p.starts_with(b"///") {
        2
    } else if p.starts_with(b"/") {
        1
    } else {
        0
    };
    let mut comps: Vec<&[u8]> = Vec::new();
    for c in p.split(|&b| b == b'/') {
        if c.is_empty() || c == b"." {
            continue;
        }
        if c != b".." || (initial == 0 && comps.is_empty()) || comps.last() == Some(&&b".."[..]) {
            comps.push(c);
        } else if !comps.is_empty() {
            comps.pop();
        }
    }
    let mut out = vec![b'/'; initial];
    out.extend_from_slice(&comps.join(&b"/"[..]));
    if out.is_empty() {
        out.push(b'.');
    }
    out
}

/// os.path.abspath(p)
pub fn abspath(p: &[u8]) -> Vec<u8> {
    use std::os::unix::ffi::OsStringExt;
    if p.starts_with(b"/") {
        return normpath(p);
    }
    let mut cwd = std::env::current_dir().map(|d| d.into_os_string().into_vec()).unwrap_or_default();
    if !cwd.ends_with(b"/") {
        cwd.push(b'/');
    }
    cwd.extend_from_slice(p);
    normpath(&cwd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_reads_as_python() {
        assert_eq!(int(" +5 ").unwrap(), Int::from_u64(5));
        assert_eq!(int("5_0").unwrap(), Int::from_u64(50));
        assert_eq!(int("\u{a0}5\u{85}").unwrap(), Int::from_u64(5));
        assert_eq!(int("-0").unwrap(), Int::from_u64(0));
        assert!(int("-1").unwrap() < Int::from_u64(0));
        assert!(int("5__0").is_err());
        assert!(int("_5").is_err());
        assert!(int("\u{1c}5").is_err());
        assert!(int("²").is_err());
        assert_eq!(int("x").unwrap_err(), "invalid literal for int() with base 10: 'x'");
        let long = "1".repeat(4301);
        assert!(int(&long).unwrap_err().starts_with("Exceeds the limit (4300 digits)"));
        assert!(int(&"1_".repeat(2150)).is_err());
        assert!(int(&format!("{}1", "1_".repeat(2150))).is_ok());
        let wide = "x".repeat(300);
        assert_eq!(int(&wide).unwrap_err().chars().count(), 240);
    }

    #[test]
    fn ints_compare_and_multiply() {
        let big = int(&"9".repeat(40)).unwrap();
        assert!(big > Int::from_u64(u64::MAX));
        assert_eq!(Int::from_u64(256).mul(1024 * 1024), Int::from_u64(268435456));
        assert!(int("-3").unwrap().mul(1048576) < int("-2").unwrap());
    }

    #[test]
    fn paths_as_python_writes_them() {
        assert_eq!(pathlib_str(b"/tmp//a/./b/"), b"/tmp/a/b");
        assert_eq!(pathlib_str(b"//x"), b"//x");
        assert_eq!(pathlib_str(b"///x"), b"/x");
        assert_eq!(normpath(b"/a/../../b/."), b"/b");
        assert_eq!(normpath(b"a/../../b"), b"../b");
        assert_eq!(repr_bytes(b"a\xffb"), "'a\\udcffb'");
        assert_eq!(repr("it's"), "\"it's\"");
    }
}
