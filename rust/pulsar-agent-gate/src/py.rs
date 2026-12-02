//! The few pieces of Python's own behavior the original's refusals and
//! messages depend on: its whitespace (split, strip, splitlines), slicing
//! by code point, repr() and str(), its truthiness, the text a subprocess
//! hands back (strict UTF-8, universal newlines), and its json module
//! (dumps with ", " and ": " and \u escapes; loads with NaN, Infinity, big
//! integers and an object's keys in the order they came).

/// str.isspace(): Unicode White_Space, plus the four ASCII information
/// separators Python also counts.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// str.strip()
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// str.split() with no separator.
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|p| !p.is_empty()).collect()
}

/// str.splitlines(): every line boundary Python knows, no trailing empty line.
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let boundary = matches!(
            c,
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        );
        if boundary {
            out.push(&s[start..i]);
            let mut next = i + c.len_utf8();
            if c == '\r' {
                if let Some(&(j, '\n')) = it.peek() {
                    it.next();
                    next = j + 1;
                }
            }
            start = next;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// s[start:-end_back] by code point, as Python slices.
pub fn slice(s: &str, start: usize, end_back: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let a = start.min(n);
    let b = n.saturating_sub(end_back);
    if b <= a {
        String::new()
    } else {
        chars[a..b].iter().collect()
    }
}

/// What subprocess.run(text=True) gives: strict UTF-8 (anything else made
/// the original raise), "\r\n" and "\r" read as "\n".
pub fn text(b: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(b).ok()?;
    Some(if s.contains('\r') { s.replace("\r\n", "\n").replace('\r', "\n") } else { s.to_string() })
}

/// Bytes as Python shows a surrogate-escaped string on stderr: UTF-8 as it
/// is, each byte that isn't as \udcXX.
pub fn show_bytes(b: &[u8]) -> String {
    let mut out = String::new();
    let mut rest = b;
    loop {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.push_str(s);
                return out;
            }
            Err(e) => {
                let (good, bad) = rest.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(good).unwrap());
                let n = e.error_len().unwrap_or(bad.len());
                for byte in &bad[..n] {
                    out.push_str(&format!("\\udc{byte:02x}"));
                }
                rest = &bad[n..];
            }
        }
    }
}

/// str.isprintable(), as far as it can be told without Unicode's tables:
/// controls, separators other than the space, format characters, private
/// use and noncharacters are not.
fn printable(c: char) -> bool {
    let u = c as u32;
    if c == ' ' {
        return true;
    }
    if c.is_control() || (is_space(c) && c != ' ') {
        return false;
    }
    let format = matches!(u,
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF
        | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F);
    let private = matches!(u, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD);
    let nonchar = matches!(u, 0xFDD0..=0xFDEF) || (u & 0xFFFE) == 0xFFFE;
    !(format || private || nonchar)
}

/// A str as Python holds bytes it decoded with surrogateescape: each
/// character, or a byte that wasn't UTF-8 (the lone surrogate U+DC80+byte).
#[derive(Clone, Copy, PartialEq)]
enum Unit {
    C(char),
    Bad(u8),
}

fn units(b: &[u8]) -> Vec<Unit> {
    let mut out = Vec::new();
    let mut rest = b;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.extend(s.chars().map(Unit::C));
                break;
            }
            Err(e) => {
                let (good, bad) = rest.split_at(e.valid_up_to());
                out.extend(std::str::from_utf8(good).unwrap().chars().map(Unit::C));
                let n = e.error_len().unwrap_or(bad.len());
                out.extend(bad[..n].iter().map(|&x| Unit::Bad(x)));
                rest = &bad[n..];
            }
        }
    }
    out
}

/// repr() of a str.
pub fn repr_str(s: &str) -> String {
    repr_units(&s.chars().map(Unit::C).collect::<Vec<_>>())
}

/// repr() of a str made from bytes with surrogateescape (a path, an
/// argument): the bytes that aren't UTF-8 shown as '\udcXX'.
pub fn repr_bytes_str(b: &[u8]) -> String {
    repr_units(&units(b))
}

/// str(UnicodeDecodeError) for bytes that aren't UTF-8, as the original's
/// strict decoding raised it, with the exception's name.
pub fn decode_error(b: &[u8]) -> String {
    let Err(e) = std::str::from_utf8(b) else {
        return "UnicodeDecodeError".into();
    };
    let at = e.valid_up_to();
    let (n, reason) = match e.error_len() {
        None => (b.len() - at, "unexpected end of data"),
        Some(n) => {
            let start = matches!(b[at], 0xC2..=0xF4);
            (n, if start { "invalid continuation byte" } else { "invalid start byte" })
        }
    };
    let what = if n == 1 {
        format!("byte 0x{:02x} in position {at}", b[at])
    } else {
        format!("bytes in position {at}-{}", at + n - 1)
    };
    format!("UnicodeDecodeError: 'utf-8' codec can't decode {what}: {reason}")
}

/// str(UnicodeEncodeError) for a str made with surrogateescape written out
/// as strict UTF-8: the first run of escaped bytes, by character position.
pub fn encode_error(b: &[u8]) -> Option<String> {
    let u = units(b);
    let first = u.iter().position(|x| matches!(x, Unit::Bad(_)))?;
    let run = u[first..].iter().take_while(|x| matches!(x, Unit::Bad(_))).count();
    let what = match u[first] {
        Unit::Bad(x) if run == 1 => format!("character '\\udc{x:02x}' in position {first}"),
        _ => format!("characters in position {first}-{}", first + run - 1),
    };
    Some(format!("UnicodeEncodeError: 'utf-8' codec can't encode {what}: surrogates not allowed"))
}

fn repr_units(s: &[Unit]) -> String {
    let has = |c: char| s.contains(&Unit::C(c));
    let q = if has('\'') && !has('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(q);
    for u in s {
        let c = match *u {
            Unit::Bad(x) => {
                out.push_str(&format!("\\udc{x:02x}"));
                continue;
            }
            Unit::C(c) => c,
        };
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) < 0x7f || printable(c) => out.push(c),
            c if (c as u32) < 0x100 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push(q);
    out
}

/// repr() of a float: the shortest digits that read back, in fixed notation
/// from 1e-4 up to 1e16 and in Python's exponent form outside it.
pub fn repr_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let sci = format!("{:e}", f.abs());
    let (mant, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let n = digits.len() as i32;
    let decpt = exp + 1;
    let sign = if f.is_sign_negative() { "-" } else { "" };
    if f == 0.0 {
        return format!("{sign}0.0");
    }
    let body = if decpt <= -4 || decpt > 16 {
        let m = if n == 1 { digits.clone() } else { format!("{}.{}", &digits[..1], &digits[1..]) };
        let e = decpt - 1;
        format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
    } else if decpt <= 0 {
        format!("0.{}{}", "0".repeat((-decpt) as usize), digits)
    } else if decpt < n {
        format!("{}.{}", &digits[..decpt as usize], &digits[decpt as usize..])
    } else {
        format!("{}{}.0", digits, "0".repeat((decpt - n) as usize))
    };
    format!("{sign}{body}")
}

/// A JSON value as Python's json module holds one: integers of any size
/// (kept as their digits), floats, and objects in their keys' first order.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(String),
    Float(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn obj() -> Json {
        Json::Obj(Vec::new())
    }

    pub fn s(v: &str) -> Json {
        Json::Str(v.to_string())
    }

    /// dict.get(key)
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// d[key] = v: a key already there keeps its place.
    pub fn set(&mut self, key: &str, v: Json) {
        if let Json::Obj(kv) = self {
            match kv.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = v,
                None => kv.push((key.to_string(), v)),
            }
        }
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// bool(v)
    pub fn truthy(&self) -> bool {
        match self {
            Json::Null => false,
            Json::Bool(b) => *b,
            Json::Int(d) => d.trim_start_matches('-').chars().any(|c| c != '0'),
            Json::Float(f) => *f != 0.0,
            Json::Str(s) => !s.is_empty(),
            Json::Arr(a) => !a.is_empty(),
            Json::Obj(o) => !o.is_empty(),
        }
    }

    /// repr(v)
    pub fn repr(&self) -> String {
        match self {
            Json::Null => "None".into(),
            Json::Bool(true) => "True".into(),
            Json::Bool(false) => "False".into(),
            Json::Int(d) => d.clone(),
            Json::Float(f) => repr_float(*f),
            Json::Str(s) => repr_str(s),
            Json::Arr(a) => format!("[{}]", a.iter().map(Json::repr).collect::<Vec<_>>().join(", ")),
            Json::Obj(o) => format!(
                "{{{}}}",
                o.iter().map(|(k, v)| format!("{}: {}", repr_str(k), v.repr())).collect::<Vec<_>>().join(", ")
            ),
        }
    }

    /// type(v).__name__
    pub fn type_name(&self) -> &'static str {
        match self {
            Json::Null => "NoneType",
            Json::Bool(_) => "bool",
            Json::Int(_) => "int",
            Json::Float(_) => "float",
            Json::Str(_) => "str",
            Json::Arr(_) => "list",
            Json::Obj(_) => "dict",
        }
    }

    /// str(v)
    pub fn str(&self) -> String {
        match self {
            Json::Str(s) => s.clone(),
            v => v.repr(),
        }
    }

    /// json.dumps(v)
    pub fn dumps(&self) -> String {
        match self {
            Json::Null => "null".into(),
            Json::Bool(true) => "true".into(),
            Json::Bool(false) => "false".into(),
            Json::Int(d) => d.clone(),
            Json::Float(f) if f.is_nan() => "NaN".into(),
            Json::Float(f) if f.is_infinite() => (if *f > 0.0 { "Infinity" } else { "-Infinity" }).into(),
            Json::Float(f) => repr_float(*f),
            Json::Str(s) => dumps_str(s),
            Json::Arr(a) => format!("[{}]", a.iter().map(Json::dumps).collect::<Vec<_>>().join(", ")),
            Json::Obj(o) => format!(
                "{{{}}}",
                o.iter().map(|(k, v)| format!("{}: {}", dumps_str(k), v.dumps())).collect::<Vec<_>>().join(", ")
            ),
        }
    }
}

/// A str as json.dumps writes it (ensure_ascii).
pub fn dumps_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
        }
    }
    out.push('"');
    out
}

/// json.loads(s), or None where it raises ValueError. A string with a lone
/// surrogate, which Python would hold, is refused here (Rust can't hold one).
pub fn loads(s: &str) -> Option<Json> {
    if s.starts_with('\u{feff}') {
        return None;
    }
    let mut p = Parser { b: s.as_bytes(), i: 0, depth: 0 };
    p.ws();
    let v = p.value().ok()?;
    p.ws();
    (p.i == p.b.len()).then_some(v)
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
}

// Python's limit is its recursion limit; past it the original raised
// RecursionError, which nothing caught.
const MAX_DEPTH: usize = 1000;

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn eat(&mut self, lit: &str) -> bool {
        if self.b[self.i..].starts_with(lit.as_bytes()) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }

    fn value(&mut self) -> Result<Json, ()> {
        let Some(&c) = self.b.get(self.i) else { return Err(()) };
        match c {
            b'"' => self.string().map(Json::Str),
            b'{' => {
                self.nest()?;
                self.i += 1;
                let mut o = Json::obj();
                self.ws();
                if self.eat("}") {
                    self.depth -= 1;
                    return Ok(o);
                }
                loop {
                    self.ws();
                    if self.b.get(self.i) != Some(&b'"') {
                        return Err(());
                    }
                    let k = self.string()?;
                    self.ws();
                    if !self.eat(":") {
                        return Err(());
                    }
                    self.ws();
                    let v = self.value()?;
                    o.set(&k, v);
                    self.ws();
                    if self.eat(",") {
                        continue;
                    }
                    if self.eat("}") {
                        self.depth -= 1;
                        return Ok(o);
                    }
                    return Err(());
                }
            }
            b'[' => {
                self.nest()?;
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.eat("]") {
                    self.depth -= 1;
                    return Ok(Json::Arr(a));
                }
                loop {
                    self.ws();
                    a.push(self.value()?);
                    self.ws();
                    if self.eat(",") {
                        continue;
                    }
                    if self.eat("]") {
                        self.depth -= 1;
                        return Ok(Json::Arr(a));
                    }
                    return Err(());
                }
            }
            _ => {
                if self.eat("null") {
                    Ok(Json::Null)
                } else if self.eat("true") {
                    Ok(Json::Bool(true))
                } else if self.eat("false") {
                    Ok(Json::Bool(false))
                } else if self.eat("NaN") {
                    Ok(Json::Float(f64::NAN))
                } else if self.eat("Infinity") {
                    Ok(Json::Float(f64::INFINITY))
                } else if self.eat("-Infinity") {
                    Ok(Json::Float(f64::NEG_INFINITY))
                } else {
                    self.number()
                }
            }
        }
    }

    fn nest(&mut self) -> Result<(), ()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(())
        } else {
            Ok(())
        }
    }

    // -?(0|[1-9]\d*)(\.\d+)?([eE][-+]?\d+)?
    fn number(&mut self) -> Result<Json, ()> {
        let start = self.i;
        let digits = |p: &mut Self| {
            let s = p.i;
            while p.i < p.b.len() && p.b[p.i].is_ascii_digit() {
                p.i += 1;
            }
            p.i - s
        };
        self.eat("-");
        match self.b.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                digits(self);
            }
            _ => return Err(()),
        }
        let int_end = self.i;
        let mut float = false;
        if self.b.get(self.i) == Some(&b'.') {
            let save = self.i;
            self.i += 1;
            if digits(self) == 0 {
                self.i = save;
            } else {
                float = true;
            }
        }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            let save = self.i;
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if digits(self) == 0 {
                self.i = save;
            } else {
                float = true;
            }
        }
        let text = std::str::from_utf8(&self.b[start..self.i]).unwrap();
        if float {
            return text.parse::<f64>().map(Json::Float).map_err(|_| ());
        }
        // int() refuses more than 4300 digits (sys.int_info.default_max_str_digits)
        let d = &self.b[start..int_end];
        let n = d.iter().filter(|c| c.is_ascii_digit()).count();
        if n > 4300 {
            return Err(());
        }
        let t = if text == "-0" { "0" } else { text };
        Ok(Json::Int(t.to_string()))
    }

    fn hex4(&mut self) -> Result<u32, ()> {
        let h = self.b.get(self.i..self.i + 4).ok_or(())?;
        if !h.iter().all(u8::is_ascii_hexdigit) {
            return Err(());
        }
        self.i += 4;
        u32::from_str_radix(std::str::from_utf8(h).unwrap(), 16).map_err(|_| ())
    }

    fn string(&mut self) -> Result<String, ()> {
        self.i += 1;
        let mut out = String::new();
        loop {
            let start = self.i;
            while self.i < self.b.len() && !matches!(self.b[self.i], b'"' | b'\\') && self.b[self.i] >= 0x20 {
                self.i += 1;
            }
            out.push_str(std::str::from_utf8(&self.b[start..self.i]).map_err(|_| ())?);
            match self.b.get(self.i) {
                Some(b'"') => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.i += 1;
                    let e = *self.b.get(self.i).ok_or(())?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let u = self.hex4()?;
                            let c = if (0xD800..0xDC00).contains(&u)
                                && self.b.get(self.i..self.i + 2) == Some(b"\\u")
                            {
                                let save = self.i;
                                self.i += 2;
                                let lo = self.hex4()?;
                                if (0xDC00..0xE000).contains(&lo) {
                                    char::from_u32(0x10000 + ((u - 0xD800) << 10) + (lo - 0xDC00))
                                } else {
                                    self.i = save;
                                    None
                                }
                            } else {
                                char::from_u32(u)
                            };
                            out.push(c.ok_or(())?);
                        }
                        _ => return Err(()),
                    }
                }
                // a control character, or the end
                _ => return Err(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_is_pythons() {
        assert_eq!(split(" a\x1cb\u{a0}c "), vec!["a", "b", "c"]);
        assert_eq!(strip("\x1f x \n"), "x");
        assert_eq!(splitlines("a\r\nb\rc\n\nd\x0be\n"), vec!["a", "b", "c", "", "d", "e"]);
        assert_eq!(splitlines(""), Vec::<&str>::new());
    }

    #[test]
    fn slices_like_python() {
        assert_eq!(slice("remote.origin.url", 7, 4), "origin");
        assert_eq!(slice("remote.--upload-pack=touch", 7, 4), "--upload-pack=t");
        assert_eq!(slice("remote.a", 7, 4), "");
        assert_eq!(slice("remote.é.url", 7, 4), "é");
    }

    #[test]
    fn repr_like_python() {
        assert_eq!(repr_str("a'b"), "\"a'b\"");
        assert_eq!(repr_str("a'b\""), "'a\\'b\"'");
        assert_eq!(repr_str("x\x01\u{a0}é\u{200b}"), "'x\\x01\\xa0é\\u200b'");
        assert_eq!(repr_float(1e16), "1e+16");
        assert_eq!(repr_float(1e15), "1000000000000000.0");
        assert_eq!(repr_float(0.0001), "0.0001");
        assert_eq!(repr_float(0.00001), "1e-05");
        assert_eq!(repr_float(-1.5), "-1.5");
        assert_eq!(repr_float(123.456), "123.456");
    }

    #[test]
    fn json_like_python() {
        let v = loads(r#" {"b": 1, "a": [true, null, 1.0, "\u00e9\ud83d\ude00"], "b": 2} "#).unwrap();
        assert_eq!(v.dumps(), r#"{"b": 2, "a": [true, null, 1.0, "\u00e9\ud83d\ude00"]}"#);
        assert_eq!(v.repr(), "{'b': 2, 'a': [True, None, 1.0, 'é😀']}");
        assert!(loads("NaN").is_some());
        assert!(loads("[1,]").is_none());
        assert!(loads("\"\\ud800\"").is_none());
        assert!(loads(&"9".repeat(4301)).is_none());
        assert!(loads(&"[".repeat(2000)).is_none());
        assert!(!Json::Int("0".into()).truthy() && Json::Int("-3".into()).truthy());
        assert_eq!(dumps_str("a\"\\\x7f\x01"), r#""a\"\\\u007f\u0001""#);
    }

    #[test]
    fn unicode_errors_read_as_pythons() {
        assert_eq!(
            decode_error(b"\xff\xfe"),
            "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xff in position 0: invalid start byte"
        );
        assert_eq!(
            decode_error(b"ab\xe2\x28"),
            "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xe2 in position 2: invalid continuation byte"
        );
        assert_eq!(
            decode_error(b"a\xf0\x90\x80"),
            "UnicodeDecodeError: 'utf-8' codec can't decode bytes in position 1-3: unexpected end of data"
        );
        assert_eq!(
            encode_error(b"exec \xff hook").as_deref(),
            Some("UnicodeEncodeError: 'utf-8' codec can't encode character '\\udcff' in position 5: surrogates not allowed")
        );
        assert_eq!(
            encode_error(b"\xc3\xa9\xc3\xa9\x80\x81").as_deref(),
            Some("UnicodeEncodeError: 'utf-8' codec can't encode characters in position 2-3: surrogates not allowed")
        );
        assert_eq!(encode_error(b"fine"), None);
        assert_eq!(repr_bytes_str(b"a\xffb"), "'a\\udcffb'");
        assert_eq!(repr_bytes_str(b"it's"), "\"it's\"");
    }
}
