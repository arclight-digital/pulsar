//! The few str and bytes operations of Python's the original leans on, as
//! Python does them: strip and split on Python's whitespace (which counts
//! \x1c-\x1f, where Rust's doesn't), splitlines' line breaks, strict UTF-8
//! with the UnicodeDecodeError text, universal newlines (text=True), repr,
//! and base64.b64decode, which skips what isn't Base64 where the base64
//! crate refuses it.

use crate::unicode;

/// str.strip().
pub fn strip(s: &str) -> &str {
    s.trim_matches(unicode::is_space)
}

/// str.rstrip().
pub fn rstrip(s: &str) -> &str {
    s.trim_end_matches(unicode::is_space)
}

/// str.split(): the words between runs of whitespace.
pub fn split(s: &str) -> Vec<&str> {
    s.split(unicode::is_space).filter(|w| !w.is_empty()).collect()
}

/// str.splitlines(): \n, \r, \r\n, \v, \f, \x1c, \x1d, \x1e, \x85,
/// and   each end a line; a last line with no break is kept.
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let brk = matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if !brk {
            continue;
        }
        out.push(&s[start..i]);
        let mut end = i + c.len_utf8();
        if c == '\r' {
            if let Some(&(_, '\n')) = it.peek() {
                it.next();
                end += 1;
            }
        }
        start = end;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// The first `n` characters (str[:n]).
pub fn head(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// bytes.decode("utf-8") with errors="strict": the text, or the
/// UnicodeDecodeError's message as Python words it.
pub fn decode_strict(b: &[u8]) -> Result<String, String> {
    match std::str::from_utf8(b) {
        Ok(s) => Ok(s.to_string()),
        Err(e) => {
            let at = e.valid_up_to();
            let (len, why) = match e.error_len() {
                None => (b.len() - at, "unexpected end of data"),
                // a lead byte that can start a sequence, then a byte that
                // can't follow it: Python blames the follower
                Some(n) if (0xC2..=0xF4).contains(&b[at]) => (n, "invalid continuation byte"),
                Some(n) => (n, "invalid start byte"),
            };
            Err(if len == 1 {
                format!("'utf-8' codec can't decode byte 0x{:02x} in position {at}: {why}", b[at])
            } else {
                format!("'utf-8' codec can't decode bytes in position {at}-{}: {why}", at + len - 1)
            })
        }
    }
}

/// text=True's newline handling: \r\n and a lone \r both become \n.
pub fn universal_newlines(s: String) -> String {
    if !s.contains('\r') {
        return s;
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// A decoded child's output: strict UTF-8, then universal newlines.
pub fn text(b: &[u8]) -> Result<String, String> {
    decode_strict(b).map(universal_newlines)
}

/// repr(str).
pub fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if unicode::is_printable(c) => out.push(c),
            c if (c as u32) < 0x100 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push(quote);
    out
}

/// base64.b64decode(str) with its defaults, as Python 3.15's binascii does
/// it: a str that isn't ASCII is a ValueError; anything outside the Base64
/// alphabet is skipped; '=' never ends the data (characters after it go on
/// filling groups), but a last group left short needs enough of them after
/// its last character, else binascii.Error. Err is the exception's message.
pub fn b64decode(s: &str) -> Result<Vec<u8>, String> {
    if !s.is_ascii() {
        return Err("string argument should contain only ASCII characters".into());
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut quad = 0;
    let mut left: u32 = 0;
    let mut pads = 0;
    for &b in s.as_bytes() {
        if b == b'=' {
            pads += 1;
            continue;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        pads = 0;
        match quad {
            0 => {
                quad = 1;
                left = v;
            }
            1 => {
                quad = 2;
                out.push(((left << 2) | (v >> 4)) as u8);
                left = v & 0x0f;
            }
            2 => {
                quad = 3;
                out.push(((left << 4) | (v >> 2)) as u8);
                left = v & 0x03;
            }
            _ => {
                quad = 0;
                out.push(((left << 6) | v) as u8);
                left = 0;
            }
        }
    }
    match quad {
        0 => Ok(out),
        1 => Err(format!(
            "Invalid base64-encoded string: number of data characters ({}) cannot be 1 more than a multiple of 4",
            out.len() / 3 * 4 + 1
        )),
        _ if quad + pads >= 4 => Ok(out),
        _ => Err("Incorrect padding".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_whitespace_and_lines() {
        assert_eq!(strip("\x1c a \u{3000}"), "a");
        assert_eq!(split(" a\x1fb  c "), vec!["a", "b", "c"]);
        assert_eq!(splitlines("a\r\nb\x0cc\n\nd"), vec!["a", "b", "c", "", "d"]);
        assert_eq!(splitlines("a\n"), vec!["a"]);
        assert!(splitlines("").is_empty());
    }

    #[test]
    fn utf8_errors_in_python_words() {
        assert_eq!(decode_strict(b"ab\xff").unwrap_err(), "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte");
        assert_eq!(decode_strict(b"\xe2\x82").unwrap_err(), "'utf-8' codec can't decode bytes in position 0-1: unexpected end of data");
        assert_eq!(decode_strict(b"\xe2\x82A").unwrap_err(), "'utf-8' codec can't decode bytes in position 0-1: invalid continuation byte");
        assert_eq!(decode_strict(b"\xed\xa0\x80").unwrap_err(), "'utf-8' codec can't decode byte 0xed in position 0: invalid continuation byte");
    }

    #[test]
    fn base64_as_binascii() {
        assert_eq!(b64decode("aGk=").unwrap(), b"hi");
        assert_eq!(b64decode("a G\nk=").unwrap(), b"hi");
        assert_eq!(b64decode("aGk").unwrap_err(), "Incorrect padding");
        assert!(b64decode("aGkhZ").unwrap_err().contains("(5) cannot be 1 more"));
        assert_eq!(b64decode("aGk=junk").unwrap_err(), "Incorrect padding");
        assert_eq!(b64decode("aGk===x").unwrap(), b"hi1");
        assert_eq!(b64decode("aG==xy").unwrap(), b"hlr");
        assert!(b64decode("é").is_err());
    }

    #[test]
    fn repr_as_python() {
        assert_eq!(repr("a'b"), "\"a'b\"");
        assert_eq!(repr("a'b\""), "'a\\'b\"'");
        assert_eq!(repr("\x1b\u{200b}é"), "'\\x1b\\u200bé'");
    }
}
