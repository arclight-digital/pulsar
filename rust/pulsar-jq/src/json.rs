//! JSON as jq 1.8 reads and prints it (from rust/pulsar-release/src/json.rs,
//! which did this first for the release scripts' programs). Objects keep their keys in the
//! order they came (a repeated key keeps its first place and its last
//! value), and a number keeps the literal it was written with, in the
//! canonical form jq's decNumber prints (1.10 stays 1.10, 1e2 is 1E+2, -0 is
//! -0). Strings print as jq prints them: \b \f \n \r \t by name, the other
//! controls and DEL as \u00XX, everything else as UTF-8; bytes that are not
//! UTF-8 read as U+FFFD. serde_json's Value can do neither without the
//! preserve_order and arbitrary_precision features, and those would change
//! every other crate in the workspace that uses it, so this is its own.

use std::fmt::Write as _;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    /// The literal, canonical (see `canon`).
    Num(String),
    Str(String),
    /// Shared: a copy of a value is a pointer, as in jq, so `..` over a
    /// deep document costs its nodes once and not once per level.
    Arr(Arc<Vec<J>>),
    Obj(Arc<Vec<(String, J)>>),
}

/// A jq error: its message, and the status jq exits with for it.
#[derive(Debug, PartialEq)]
pub struct Fail {
    pub msg: String,
    pub status: i32,
}

/// Every value in a document (jq reads any number of them, one after
/// another), or the parse error jq reports, as its message:
/// `jq: error (at FILE:N): MSG` is the caller's to print.
pub fn parse_all(b: &[u8]) -> Result<Vec<J>, String> {
    let mut p = P { b, i: 0 };
    let mut out = Vec::new();
    loop {
        p.ws();
        if p.i >= b.len() {
            return Ok(out);
        }
        out.push(p.value(0)?);
    }
}

/// The first value of a document, null when it has none: `$x[0]` of a
/// `--slurpfile x`.
pub fn first(b: &[u8]) -> Result<J, String> {
    Ok(parse_all(b)?.into_iter().next().unwrap_or(J::Null))
}

pub struct P<'a> {
    pub b: &'a [u8],
    pub i: usize,
}

impl P<'_> {
    pub fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn err<T>(&self, what: &str) -> Result<T, String> {
        let upto = &self.b[..self.i.min(self.b.len())];
        let line = upto.iter().filter(|&&c| c == b'\n').count() + 1;
        let col = upto.len() - upto.iter().rposition(|&c| c == b'\n').map(|x| x + 1).unwrap_or(0);
        Err(format!("{what} at line {line}, column {col}"))
    }

    pub fn value(&mut self, depth: usize) -> Result<J, String> {
        self.ws();
        let Some(&c) = self.b.get(self.i) else {
            return self.err("Unfinished JSON term at EOF");
        };
        match c {
            b'{' => {
                self.i += 1;
                // jq's limit, met as the bracket is read: an array is one
                // level, an object two
                if depth >= 10000 {
                    return self.err("Exceeds depth limit for parsing");
                }
                let mut kv: Vec<(String, J)> = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(J::Obj(kv.into()));
                }
                loop {
                    self.ws();
                    if self.b.get(self.i) != Some(&b'"') {
                        // a literal here is read (and judged) first
                        if self.b.get(self.i).is_some_and(|c| !matches!(c, b'[' | b']' | b'{' | b'}' | b',' | b':')) {
                            self.value(depth + 1)?;
                        }
                        return self.err("Object keys must be strings");
                    }
                    let k = self.string()?;
                    self.ws();
                    if self.b.get(self.i) != Some(&b':') {
                        return self.err("Objects must consist of key:value pairs");
                    }
                    self.i += 1;
                    // jq counts an object's value two levels down
                    let v = self.value(depth + 2)?;
                    set(&mut kv, k, v);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(J::Obj(kv.into()));
                        }
                        None => return self.err("Unfinished JSON term at EOF"),
                        _ => return self.err("Expected separator between values"),
                    }
                }
            }
            b'[' => {
                self.i += 1;
                // jq's limit, met as the bracket is read: an array is one
                // level, an object two
                if depth >= 10000 {
                    return self.err("Exceeds depth limit for parsing");
                }
                let mut a = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(J::Arr(a.into()));
                }
                loop {
                    a.push(self.value(depth + 1)?);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(J::Arr(a.into()));
                        }
                        None => return self.err("Unfinished JSON term at EOF"),
                        _ => return self.err("Expected separator between values"),
                    }
                }
            }
            b'"' => Ok(J::Str(self.string()?)),
            b']' | b'}' | b',' | b':' => self.err("Expected JSON value"),
            _ => {
                // jq reads a literal as one token, up to whitespace or
                // punctuation, and judges it when it ends: its message is
                // placed after the character that ended it
                let s = self.i;
                while self.i < self.b.len()
                    && !matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r' | b'[' | b']' | b'{' | b'}' | b',' | b':' | b'"')
                {
                    self.i += 1;
                }
                let tok = &self.b[s..self.i];
                match tok {
                    b"true" => return Ok(J::Bool(true)),
                    b"false" => return Ok(J::Bool(false)),
                    b"null" => return Ok(J::Null),
                    _ => {}
                }
                if let Some(n) = std::str::from_utf8(tok).ok().and_then(canon) {
                    return Ok(J::Num(n));
                }
                match tok {
                    b"nan" | b"NaN" => return Ok(J::Null),
                    b"Infinity" => return Ok(J::Num("1.7976931348623157e+308".into())),
                    b"-Infinity" => return Ok(J::Num("-1.7976931348623157e+308".into())),
                    _ => {}
                }
                // a word that began as true, false or null is a bad
                // literal, anything else a bad number
                let word = matches!(tok.first(), Some(b't') | Some(b'f')) || (tok.first() == Some(&b'n') && tok.get(1) == Some(&b'u'));
                let what = if word { "Invalid literal" } else { "Invalid numeric literal" };
                if self.i >= self.b.len() {
                    return self.err(&format!("{what} at EOF"));
                }
                self.i += 1;
                self.err(what)
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.b.get(self.i..self.i + 4).and_then(|h| std::str::from_utf8(h).ok());
        match h.and_then(|h| u32::from_str_radix(h, 16).ok()) {
            Some(v) => {
                self.i += 4;
                Ok(v)
            }
            None => self.err("Invalid escape"),
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.b.get(self.i) else {
                return self.err("Unfinished JSON term at EOF");
            };
            self.i += 1;
            match c {
                b'"' => return Ok(lossy(&out)),
                b'\\' => {
                    let Some(&e) = self.b.get(self.i) else {
                        return self.err("Unfinished JSON term at EOF");
                    };
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xd800..0xdc00).contains(&hi) {
                                if self.b.get(self.i..self.i + 2) != Some(b"\\u") {
                                    return self.err("Invalid \\uXXXX\\uXXXX surrogate pair escape");
                                }
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xdc00..0xe000).contains(&lo) {
                                    return self.err("Invalid \\uXXXX\\uXXXX surrogate pair escape");
                                }
                                0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00)
                            } else if (0xdc00..0xe000).contains(&hi) {
                                return self.err("Invalid \\uXXXX\\uXXXX surrogate pair escape");
                            } else {
                                hi
                            };
                            char::from_u32(cp).unwrap_or('\u{fffd}')
                        }
                        _ => return self.err("Invalid escape"),
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                _ => out.push(c),
            }
        }
    }
}

/// Bytes as text the way jq reads them: a sequence that is not UTF-8 is
/// one U+FFFD. jq takes the length from the lead byte, so a surrogate or
/// an overlong form is one, where Rust's own lossy reading gives one a
/// byte.
pub fn lossy(b: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    let mut o = String::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let len = match c {
            0x00..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 0,
        };
        if len == 0 {
            o.push('\u{fffd}');
            i += 1;
            continue;
        }
        // as far as the continuation bytes go
        let mut n = 1;
        while n < len && i + n < b.len() && b[i + n] & 0xc0 == 0x80 {
            n += 1;
        }
        match std::str::from_utf8(&b[i..i + n]) {
            Ok(s) if n == len => o.push_str(s),
            _ => o.push('\u{fffd}'),
        }
        i += n;
    }
    o
}

/// A JSON number literal in decNumber's to-scientific-string form, which is
/// what jq 1.8 prints for a number it read and did not compute with: the
/// coefficient's digits as written (leading zeros gone, trailing ones
/// kept), plain while the exponent is at most 0 and the adjusted exponent
/// at least -6, else d.dddE+n. None when it is not a JSON number.
pub fn canon(lit: &str) -> Option<String> {
    let b = lit.as_bytes();
    let mut i = 0;
    let neg = b.first() == Some(&b'-');
    if neg {
        i += 1;
    }
    let is = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int = &lit[is..i];
    if int.is_empty() || (int.len() > 1 && int.starts_with('0')) {
        return None;
    }
    let mut frac = "";
    if b.get(i) == Some(&b'.') {
        let fs = i + 1;
        i = fs;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac = &lit[fs..i];
        if frac.is_empty() {
            return None;
        }
    }
    let mut exp: i64 = 0;
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        let es = i;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let ds = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if ds == i {
            return None;
        }
        exp = lit[es..i].parse::<i64>().ok()?;
    }
    if i != b.len() {
        return None;
    }
    let mut digits: String = format!("{int}{frac}").trim_start_matches('0').to_string();
    if digits.is_empty() {
        digits.push('0');
    }
    let exponent = exp - frac.len() as i64;
    let n = digits.len() as i64;
    let adjusted = exponent + n - 1;
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    if exponent <= 0 && adjusted >= -6 {
        if exponent == 0 {
            s.push_str(&digits);
        } else {
            let point = n + exponent;
            if point > 0 {
                s.push_str(&digits[..point as usize]);
                s.push('.');
                s.push_str(&digits[point as usize..]);
            } else {
                s.push_str("0.");
                for _ in 0..(-point) {
                    s.push('0');
                }
                s.push_str(&digits);
            }
        }
    } else {
        s.push_str(&digits[..1]);
        if n > 1 {
            s.push('.');
            s.push_str(&digits[1..]);
        }
        s.push('E');
        if adjusted >= 0 {
            s.push('+');
        }
        let _ = write!(s, "{adjusted}");
    }
    Some(s)
}

/// `obj + {k: v}` for one key: a key it has keeps its place.
pub fn set(kv: &mut Vec<(String, J)>, k: String, v: J) {
    match kv.iter_mut().find(|(x, _)| *x == k) {
        Some(slot) => slot.1 = v,
        None => kv.push((k, v)),
    }
}

/// A computed whole number (jq's `length`).
pub fn int(n: usize) -> J {
    J::Num(n.to_string())
}

impl J {
    pub fn kind(&self) -> &'static str {
        match self {
            J::Null => "null",
            J::Bool(_) => "boolean",
            J::Num(_) => "number",
            J::Str(_) => "string",
            J::Arr(_) => "array",
            J::Obj(_) => "object",
        }
    }

    /// Anything but null and false.
    pub fn truthy(&self) -> bool {
        !matches!(self, J::Null | J::Bool(false))
    }

    /// `.k`: null on null and on an object without it.
    pub fn get(&self, k: &str) -> Result<J, Fail> {
        match self {
            J::Null => Ok(J::Null),
            J::Obj(kv) => Ok(kv.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone()).unwrap_or(J::Null)),
            _ => Err(self.cannot_index(k)),
        }
    }

    /// jq's message for `.k` (and `.k = v`, `del(.k)`) on what has no keys.
    pub fn cannot_index(&self, k: &str) -> Fail {
        Fail { msg: format!("Cannot index {} with string{}", self.kind(), J::Str(k.into()).shown()), status: 5 }
    }

    /// `.k = v`.
    pub fn with(&self, k: &str, v: J) -> Result<J, Fail> {
        match self {
            J::Null => Ok(J::Obj(vec![(k.to_string(), v)].into())),
            J::Obj(kv) => {
                let mut kv = kv.to_vec();
                set(&mut kv, k.to_string(), v);
                Ok(J::Obj(kv.into()))
            }
            _ => Err(self.cannot_index(k)),
        }
    }

    /// `.[]`.
    pub fn iter(&self) -> Result<Vec<J>, Fail> {
        match self {
            J::Arr(a) => Ok(a.to_vec()),
            J::Obj(kv) => Ok(kv.iter().map(|(_, v)| v.clone()).collect()),
            _ => Err(Fail { msg: format!("Cannot iterate over {}{}", self.kind(), self.shown()), status: 5 }),
        }
    }

    /// The value as jq 1.8's error messages quote it, after its type: its
    /// compact JSON whole up to 29 bytes; past that cut to 29: its start
    /// (less a character the cut would split), "...", and the closing
    /// quote or bracket of a string, array or object.
    pub fn shown(&self) -> String {
        let s = self.compact();
        let s = if s.len() > 29 {
            let close = match self {
                J::Str(_) => "\"",
                J::Arr(_) => "]",
                J::Obj(_) => "}",
                _ => "",
            };
            let mut e = 26 - close.len();
            while !s.is_char_boundary(e) {
                e -= 1;
            }
            format!("{}...{close}", &s[..e])
        } else {
            s
        };
        format!(" ({s})")
    }

    /// `length`.
    pub fn length(&self) -> Result<J, Fail> {
        match self {
            J::Null => Ok(int(0)),
            J::Arr(a) => Ok(int(a.len())),
            J::Obj(kv) => Ok(int(kv.len())),
            J::Str(s) => Ok(int(s.chars().count())),
            // its absolute value, as written
            J::Num(n) => Ok(J::Num(n.trim_start_matches('-').to_string())),
            J::Bool(_) => Err(Fail { msg: format!("{}{} has no length", self.kind(), self.shown()), status: 5 }),
        }
    }

    /// `del(.a, .b)` of top-level keys.
    pub fn del(&self, keys: &[&str]) -> Result<J, Fail> {
        match self {
            J::Null => Ok(J::Null),
            J::Obj(kv) => Ok(J::Obj(kv.iter().filter(|(k, _)| !keys.contains(&k.as_str())).cloned().collect::<Vec<_>>().into())),
            _ => Err(self.cannot_index(keys.first().copied().unwrap_or(""))),
        }
    }

    /// jq's `==`: numbers by value, objects by their keys whatever the
    /// order.
    pub fn same(&self, o: &J) -> bool {
        match (self, o) {
            (J::Num(a), J::Num(b)) => num_key(a) == num_key(b),
            (J::Arr(a), J::Arr(b)) => a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.same(y)),
            (J::Obj(a), J::Obj(b)) => {
                a.len() == b.len() && a.iter().all(|(k, v)| b.iter().any(|(k2, v2)| k == k2 && v.same(v2)))
            }
            _ => self == o,
        }
    }

    /// `tostring`, and what `"\(.)"` makes of a value: a string as itself,
    /// anything else as compact JSON.
    pub fn tostring(&self) -> String {
        match self {
            J::Str(s) => s.clone(),
            _ => self.compact(),
        }
    }

    /// `jq -c`.
    pub fn compact(&self) -> String {
        let mut s = String::new();
        dump(self, &mut s, None, false);
        s
    }

    /// `jq` (two-space indent); `sort` is `-S`. No newline after it.
    pub fn pretty(&self, sort: bool) -> String {
        let mut s = String::new();
        dump(self, &mut s, Some(0), sort);
        s
    }

    /// `jq -r`: a string raw, anything else as `pretty`; with its newline.
    pub fn raw_line(&self) -> String {
        match self {
            J::Str(s) => format!("{s}\n"),
            _ => format!("{}\n", self.pretty(false)),
        }
    }
}

/// A number's value, for comparing: sign, digits without the zeros at
/// either end, and the exponent of the last one.
pub fn num_key(s: &str) -> (bool, String, i64) {
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let (mant, exp) = match rest.find('E') {
        Some(i) => (&rest[..i], rest[i + 1..].parse::<i64>().unwrap_or(0)),
        None => (rest, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let mut digits = format!("{int}{frac}");
    let mut e = exp - frac.len() as i64;
    let lead = digits.len() - digits.trim_start_matches('0').len();
    digits.drain(..lead);
    while digits.ends_with('0') {
        digits.pop();
        e += 1;
    }
    if digits.is_empty() {
        return (false, String::new(), 0);
    }
    (neg, digits, e)
}

pub fn esc(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn indent(out: &mut String, n: usize) {
    out.push('\n');
    for _ in 0..n {
        out.push_str("  ");
    }
}

fn dump(v: &J, out: &mut String, ind: Option<usize>, sort: bool) {
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(n),
        J::Str(s) => esc(s, out),
        J::Arr(a) => {
            if a.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(n) = ind {
                    indent(out, n + 1);
                }
                dump(x, out, ind.map(|n| n + 1), sort);
            }
            if let Some(n) = ind {
                indent(out, n);
            }
            out.push(']');
        }
        J::Obj(kv) => {
            if kv.is_empty() {
                out.push_str("{}");
                return;
            }
            let mut items: Vec<&(String, J)> = kv.iter().collect();
            if sort {
                items.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            }
            out.push('{');
            for (i, (k, x)) in items.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(n) = ind {
                    indent(out, n + 1);
                }
                esc(k, out);
                out.push(':');
                if ind.is_some() {
                    out.push(' ');
                }
                dump(x, out, ind.map(|n| n + 1), sort);
            }
            if let Some(n) = ind {
                indent(out, n);
            }
            out.push('}');
        }
    }
}

