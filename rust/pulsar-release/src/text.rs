//! The text tools the scripts piped through, where the answer is plain
//! enough to compute here: date's UTC fields, sha256sum, base64 -d, cut,
//! awk's fields, grep's patterns built from a value, sed's indent. (sort,
//! `date -d` and the scripts' own commands stay commands: their answers are
//! theirs.)

use sha2::{Digest, Sha256};

/// Seconds since the epoch, as `date -u +%s`.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// (year, month, day, hour, minute, second) in UTC.
pub fn utc(t: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    // Howard Hinnant's civil_from_days
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, (secs / 3600) as u32, ((secs % 3600) / 60) as u32, (secs % 60) as u32)
}

/// `date -u +%Y%m%d`.
pub fn ymd(t: i64) -> String {
    let (y, m, d, ..) = utc(t);
    format!("{y:04}{m:02}{d:02}")
}

/// `date -u -Iseconds`.
pub fn iso_seconds(t: i64) -> String {
    let (y, m, d, h, mi, s) = utc(t);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}+00:00")
}

/// `date -u +%Y-%m-%dT%H:%M:%SZ`.
pub fn iso_z(t: i64) -> String {
    let (y, m, d, h, mi, s) = utc(t);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// `sha256sum | cut -d' ' -f1`.
pub fn sha256_hex(b: &[u8]) -> String {
    let d = Sha256::digest(b);
    d.iter().map(|x| format!("{x:02x}")).collect()
}

/// `base64 -d`: what it decodes before anything it cannot.
pub fn base64_decode(s: &[u8]) -> Vec<u8> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    }
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for &c in s {
        if c == b'\n' {
            continue;
        }
        if c == b'=' {
            break;
        }
        let Some(v) = val(c) else { break };
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// The lines of `s` as a here-string or `printf '%s\n'` feeds them: none for
/// "", else split on newlines.
pub fn lines(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return vec![""];
    }
    s.split('\n').collect()
}

/// `cut -d<d> -f<n>-` (to_end) or `-f<n>` on each line; a line without the
/// delimiter passes whole, as cut does without -s.
pub fn cut(s: &str, d: char, n: usize, to_end: bool) -> String {
    let mut out = Vec::new();
    let body = s.strip_suffix('\n').unwrap_or(s);
    if s.is_empty() {
        return String::new();
    }
    for l in body.split('\n') {
        if !l.contains(d) {
            out.push(l.to_string());
            continue;
        }
        let f: Vec<&str> = l.split(d).collect();
        if to_end {
            out.push(if n <= f.len() { f[n - 1..].join(&d.to_string()) } else { String::new() });
        } else {
            out.push(f.get(n - 1).copied().unwrap_or("").to_string());
        }
    }
    let mut r = out.join("\n");
    r.push('\n');
    r
}

/// awk's fields of one line: split on runs of blanks, leading ones ignored.
pub fn fields(l: &str) -> Vec<&str> {
    l.split([' ', '\t']).filter(|f| !f.is_empty()).collect()
}

/// awk's number out of a field: its numeric prefix, as strtod reads it.
pub fn awk_num(f: &str) -> f64 {
    let b = f.trim_start().as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let start_digits = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i == start_digits {
        return 0.0;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let ds = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > ds {
            i = j;
        }
    }
    std::str::from_utf8(&b[..i]).ok().and_then(|s| s.parse().ok()).unwrap_or(0.0)
}

/// awk's print of an integral number: %d while it fits exactly, %.6g past.
pub fn awk_int(x: f64) -> String {
    let t = x.trunc();
    if t.abs() < 1e16 {
        format!("{}", t as i64)
    } else {
        let s = format!("{:e}", t);
        // %.6g of a large integer: d.ddddde+XX
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let mf: f64 = m.parse().unwrap_or(0.0);
        let ei: i32 = e.parse().unwrap_or(0);
        let mut ms = format!("{:.5}", mf);
        while ms.ends_with('0') {
            ms.pop();
        }
        if ms.ends_with('.') {
            ms.pop();
        }
        format!("{ms}e{}{:02}", if ei < 0 { '-' } else { '+' }, ei.abs())
    }
}

/// `sed 's/^/  /'` on text, a newline after each line.
pub fn indent(s: &str, by: &str) -> String {
    let mut o = String::new();
    if s.is_empty() {
        return o;
    }
    for l in s.strip_suffix('\n').unwrap_or(s).split('\n') {
        o.push_str(by);
        o.push_str(l);
        o.push('\n');
    }
    o
}

/// A POSIX basic regular expression, as grep reads one, in the regex
/// crate's syntax: `.`, `*`, `[...]`, `^` first and `$` last are special,
/// `\{m,n\}` is an interval, and everything else (+ ? | ( ) { }) is literal.
pub fn bre_to_regex(bre: &str) -> String {
    let c: Vec<char> = bre.chars().collect();
    let mut o = String::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        match ch {
            '^' if i == 0 => o.push('^'),
            '$' if i + 1 == c.len() => o.push('$'),
            '.' => o.push('.'),
            '*' if i == 0 || (i == 1 && c[0] == '^') => o.push_str("\\*"),
            '*' => o.push('*'),
            '[' => {
                // a bracket expression, copied through to its close
                let mut j = i + 1;
                if j < c.len() && c[j] == '^' {
                    j += 1;
                }
                if j < c.len() && c[j] == ']' {
                    j += 1;
                }
                while j < c.len() && c[j] != ']' {
                    if c[j] == '[' && j + 1 < c.len() && matches!(c[j + 1], ':' | '.' | '=') {
                        let close = c[j + 1];
                        j += 2;
                        while j + 1 < c.len() && !(c[j] == close && c[j + 1] == ']') {
                            j += 1;
                        }
                        j += 2;
                        continue;
                    }
                    j += 1;
                }
                if j >= c.len() {
                    o.push_str("\\[");
                } else {
                    let inner: String = c[i + 1..j].iter().collect();
                    o.push('[');
                    for x in inner.chars() {
                        if x == '\\' {
                            o.push_str("\\\\");
                        } else {
                            o.push(x);
                        }
                    }
                    o.push(']');
                    i = j;
                }
            }
            '\\' if i + 1 < c.len() => {
                let n = c[i + 1];
                i += 1;
                match n {
                    '{' => o.push('{'),
                    '}' => o.push('}'),
                    '(' => o.push('('),
                    ')' => o.push(')'),
                    '|' => o.push('|'),
                    d if d.is_ascii_digit() => o.push_str(&format!("\\{d}")),
                    x => {
                        o.push_str(&regex::escape(&x.to_string()));
                    }
                }
            }
            x => o.push_str(&regex::escape(&x.to_string())),
        }
        i += 1;
    }
    o
}

/// `grep -q PATTERN` (basic) on `text` as a here-string feeds it.
pub fn grep_bre(pattern: &str, text: &str) -> bool {
    match regex::Regex::new(&bre_to_regex(pattern)) {
        Ok(re) => lines(text).iter().any(|l| re.is_match(l)),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(ymd(0), "19700101");
        assert_eq!(iso_seconds(1_796_300_000), "2026-12-03T12:13:20+00:00");
        assert_eq!(iso_z(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn b64() {
        assert_eq!(base64_decode(b"Ym90OnNla3JpdC1naGNy\n"), b"bot:sekrit-ghcr");
    }

    #[test]
    fn cut_fields() {
        assert_eq!(cut("a:b:c\n", ':', 2, true), "b:c\n");
        assert_eq!(cut("abc\n", ':', 2, true), "abc\n");
        assert_eq!(cut("r:x:0:0:root:/root:/bin/bash\n", ':', 6, false), "/root\n");
    }

    #[test]
    fn bre() {
        assert!(grep_bre("^VERSION=\"44.2026.0\"", "NAME=x\nVERSION=\"44.2026.0\"\n"));
        assert!(grep_bre("^VERSION=\"44.2026.0\"", "VERSION=\"44x2026y0\""));
        assert!(!grep_bre("^VERSION=\"44.2026.0\"", "VERSION=\"44.2026.1\""));
        assert!(grep_bre("^a+b", "a+b"));
        assert!(!grep_bre("^a+b", "aab"));
    }

    #[test]
    fn awk() {
        assert_eq!(awk_int(awk_num("12345678") / 1048576.0), "11");
        assert_eq!(awk_int(awk_num("-") / 1048576.0), "0");
    }
}
