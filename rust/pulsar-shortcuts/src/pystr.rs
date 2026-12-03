//! The few str operations of Python's the original leans on, as Python does
//! them: strip and split on Python's whitespace (which counts \x1c-\x1f,
//! where Rust's doesn't), splitlines' line breaks, strict UTF-8 with the
//! UnicodeDecodeError text, universal newlines (text=True, read_text), and
//! repr. Copied from rust/pulsar-screen/src/pystr.rs, with split's maxsplit.

use crate::unicode;

/// str.strip().
pub fn strip(s: &str) -> &str {
    s.trim_matches(unicode::is_space)
}

/// str.split(None, max): the words between runs of whitespace, at most
/// `max` splits; the rest, whitespace before it dropped and after it kept,
/// is the last word.
pub fn split_max(s: &str, max: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s.trim_start_matches(unicode::is_space);
    while out.len() < max && !rest.is_empty() {
        match rest.find(unicode::is_space) {
            Some(i) => {
                out.push(&rest[..i]);
                rest = rest[i..].trim_start_matches(unicode::is_space);
            }
            None => {
                out.push(rest);
                rest = "";
            }
        }
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// str.splitlines(): \n, \r, \r\n, \v, \f, \x1c, \x1d, \x1e, \x85,
/// U+2028 and U+2029 each end a line; a last line with no break is kept.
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

/// Universal newlines: \r\n and a lone \r both become \n.
pub fn universal_newlines(s: String) -> String {
    if !s.contains('\r') {
        return s;
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// Text as Python reads it (text=True, read_text()): strict UTF-8, then
/// universal newlines. Err is the UnicodeDecodeError's message.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_whitespace_and_lines() {
        assert_eq!(strip("\x1c a \u{3000}"), "a");
        assert_eq!(splitlines("a\r\nb\x0cc\n\nd"), vec!["a", "b", "c", "", "d"]);
        assert_eq!(splitlines("a\n"), vec!["a"]);
        assert!(splitlines("").is_empty());
    }

    #[test]
    fn split_with_a_limit_keeps_the_rest_whole() {
        // as Python: 'a b  c d '.split(None, 2) == ['a', 'b', 'c d ']
        assert_eq!(split_max("  a b  c d ", 2), vec!["a", "b", "c d "]);
        assert_eq!(split_max("a\x1fb", 2), vec!["a", "b"]);
        assert_eq!(split_max("a b ", 2), vec!["a", "b"]);
        assert!(split_max(" \t", 2).is_empty());
    }

    #[test]
    fn utf8_errors_in_python_words() {
        assert_eq!(decode_strict(b"ab\xff").unwrap_err(), "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte");
        assert_eq!(decode_strict(b"\xe2\x82").unwrap_err(), "'utf-8' codec can't decode bytes in position 0-1: unexpected end of data");
    }

    #[test]
    fn repr_as_python() {
        assert_eq!(repr("a'b"), "\"a'b\"");
        assert_eq!(repr("\x1b\u{200b}é"), "'\\x1b\\u200bé'");
    }
}
