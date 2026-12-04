//! Python's json module, as far as the original met it: json.load of the
//! exchange-rate cache and of Frankfurter's reply, json.loads of `pulsar
//! agent sessions --json`, json.dump of the cache, and repr()/str() of what
//! came back. Copied from rust/pulsar-presence/src/pyjson.rs; one change
//! below: repr breaks a tie between two shortest strings as Python does.
//!
//! Its own decoder, not serde_json's, because what it says on bad input is
//! journal text: "Expecting value: line 1 column 1 (char 0)", the
//! UnicodeDecodeError of the bytes, in CPython's scan order. It also keeps a
//! dict's keys in the order they came (a refusal from Discord prints them
//! that way), takes NaN and Infinity, ints of any size and lone surrogate
//! escapes, and reads UTF-16 and UTF-32 the way json.loads detects them.

use indexmap::IndexMap;

/// What json.loads makes of a document.
#[derive(Debug, Clone, PartialEq)]
pub enum Py {
    None,
    Bool(bool),
    /// An int, as its decimal digits: Python's ints have no size limit.
    Int(String),
    Float(f64),
    /// A str. A lone surrogate (which Python keeps, and Rust can't hold) is
    /// U+FFFD here.
    Str(String),
    List(Vec<Py>),
    /// A dict, in the order its keys first came.
    Dict(IndexMap<String, Py>),
}

impl Py {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Py::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&IndexMap<String, Py>> {
        match self {
            Py::Dict(d) => Some(d),
            _ => None,
        }
    }

    /// The number as a float, as `float - x` would use it. Err is the
    /// OverflowError's text for an int past a float's range.
    pub fn as_float(&self) -> Option<Result<f64, String>> {
        match self {
            Py::Bool(b) => Some(Ok(*b as u8 as f64)),
            Py::Float(f) => Some(Ok(*f)),
            Py::Int(d) => {
                let f: f64 = d.parse().unwrap_or(f64::INFINITY);
                Some(if f.is_finite() { Ok(f) } else { Err("int too large to convert to float".into()) })
            }
            _ => None,
        }
    }
}

/// Why a document didn't load: a ValueError (JSONDecodeError, the
/// UnicodeDecodeError of its bytes, an int too long to convert) or a
/// RecursionError (nesting past what Python's stack takes). Both carry
/// str() of the exception.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonError {
    Value(String),
    Recursion(String),
}

impl JsonError {
    pub fn text(&self) -> &str {
        match self {
            JsonError::Value(s) | JsonError::Recursion(s) => s,
        }
    }
}

/// How deep CPython's C scanner nests on the default 8 MB stack before its
/// RecursionError (measured on Python 3.15: 57925 deep loads, 57926 doesn't).
pub const MAX_DEPTH: usize = 57925;

/// Python's int() refuses strings of more digits than this.
const INT_MAX_STR_DIGITS: usize = 4300;

// --- bytes to text ----------------------------------------------------------

fn unicode_error(codec: &str, b: &[u8], start: usize, end: usize, why: &str) -> JsonError {
    JsonError::Value(if end - start == 1 {
        format!("'{codec}' codec can't decode byte 0x{:02x} in position {start}: {why}", b[start])
    } else {
        format!("'{codec}' codec can't decode bytes in position {start}-{}: {why}", end - 1)
    })
}

/// UTF-8 with Python's "surrogatepass": an encoded surrogate is kept (as
/// U+FFFD), anything else invalid is the UnicodeDecodeError CPython gives.
fn decode_utf8(b: &[u8]) -> Result<String, JsonError> {
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    loop {
        match std::str::from_utf8(&b[i..]) {
            Ok(s) => {
                out.push_str(s);
                return Ok(out);
            }
            Err(e) => {
                let at = i + e.valid_up_to();
                out.push_str(std::str::from_utf8(&b[i..at]).unwrap_or_default());
                if b.len() >= at + 3
                    && b[at] == 0xED
                    && (0xA0..=0xBF).contains(&b[at + 1])
                    && (0x80..=0xBF).contains(&b[at + 2])
                {
                    out.push('\u{FFFD}');
                    i = at + 3;
                    continue;
                }
                return Err(match e.error_len() {
                    None => unicode_error("utf-8", b, at, b.len(), "unexpected end of data"),
                    Some(n) if (0xC2..=0xF4).contains(&b[at]) => {
                        unicode_error("utf-8", b, at, at + n, "invalid continuation byte")
                    }
                    Some(n) => unicode_error("utf-8", b, at, at + n, "invalid start byte"),
                });
            }
        }
    }
}

/// UTF-16 with surrogatepass: pairs joined, lone surrogates kept (U+FFFD).
/// `skip` bytes of BOM come first.
fn decode_utf16(b: &[u8], skip: usize, le: bool, codec: &str) -> Result<String, JsonError> {
    let body = &b[skip..];
    let units = body.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
    let out: String = char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect();
    if body.len() % 2 == 1 {
        let at = b.len() - 1;
        return Err(unicode_error(codec, b, at, at + 1, "truncated data"));
    }
    Ok(out)
}

/// UTF-32 likewise.
fn decode_utf32(b: &[u8], skip: usize, le: bool, codec: &str) -> Result<String, JsonError> {
    let body = &b[skip..];
    let mut out = String::with_capacity(body.len() / 4);
    for (n, c) in body.chunks_exact(4).enumerate() {
        let v = if le { u32::from_le_bytes([c[0], c[1], c[2], c[3]]) } else { u32::from_be_bytes([c[0], c[1], c[2], c[3]]) };
        if v > 0x10FFFF {
            let at = skip + n * 4;
            return Err(unicode_error(codec, b, at, at + 4, "code point not in range(0x110000)"));
        }
        out.push(char::from_u32(v).unwrap_or('\u{FFFD}'));
    }
    let rest = body.len() % 4;
    if rest != 0 {
        let at = b.len() - rest;
        return Err(unicode_error(codec, b, at, b.len(), "truncated data"));
    }
    Ok(out)
}

/// json.detect_encoding, then bytes.decode(that, "surrogatepass").
fn decode_bytes(b: &[u8]) -> Result<String, JsonError> {
    if b.starts_with(&[0xFF, 0xFE, 0, 0]) {
        return decode_utf32(b, 4, true, "utf-32-le");
    }
    if b.starts_with(&[0, 0, 0xFE, 0xFF]) {
        return decode_utf32(b, 4, false, "utf-32-be");
    }
    if b.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16(b, 2, true, "utf-16-le");
    }
    if b.starts_with(&[0xFE, 0xFF]) {
        return decode_utf16(b, 2, false, "utf-16-be");
    }
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        // utf-8-sig: its positions count from after the BOM
        return decode_utf8(rest);
    }
    if b.len() >= 4 {
        if b[0] == 0 {
            return if b[1] != 0 { decode_utf16(b, 0, false, "utf-16-be") } else { decode_utf32(b, 0, false, "utf-32-be") };
        }
        if b[1] == 0 {
            return if b[2] != 0 || b[3] != 0 {
                decode_utf16(b, 0, true, "utf-16-le")
            } else {
                decode_utf32(b, 0, true, "utf-32-le")
            };
        }
    } else if b.len() == 2 {
        if b[0] == 0 {
            return decode_utf16(b, 0, false, "utf-16-be");
        }
        if b[1] == 0 {
            return decode_utf16(b, 0, true, "utf-16-le");
        }
    }
    decode_utf8(b)
}

// --- text to values ---------------------------------------------------------

/// A JSONDecodeError's text: the message, then where, counted in
/// characters as Python counts them.
fn decode_error(s: &str, msg: &str, pos: usize) -> JsonError {
    let before = &s[..pos];
    let chars = before.chars().count();
    let lineno = before.bytes().filter(|&c| c == b'\n').count() + 1;
    let colno = match before.rfind('\n') {
        Some(nl) => chars - before[..nl].chars().count(),
        None => chars + 1,
    };
    JsonError::Value(format!("{msg}: line {lineno} column {colno} (char {chars})"))
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

fn hex4(b: &[u8]) -> Option<u32> {
    b.iter().try_fold(0u32, |acc, c| Some(acc * 16 + (*c as char).to_digit(16)?))
}

/// A string's body from `start` (after its opening quote): the text and
/// where it ends (after the closing quote). scanstring_unicode's checks, in
/// its order.
fn scan_string(s: &str, start: usize) -> Result<(String, usize), JsonError> {
    let b = s.as_bytes();
    let begin = start - 1;
    let mut out = String::new();
    let mut i = start;
    loop {
        let chunk = i;
        while i < b.len() && b[i] != b'"' && b[i] != b'\\' {
            if b[i] <= 0x1f {
                return Err(decode_error(s, "Invalid control character at", i));
            }
            i += 1;
        }
        if i >= b.len() {
            return Err(decode_error(s, "Unterminated string starting at", begin));
        }
        out.push_str(&s[chunk..i]);
        if b[i] == b'"' {
            return Ok((out, i + 1));
        }
        i += 1;
        if i >= b.len() {
            return Err(decode_error(s, "Unterminated string starting at", begin));
        }
        if b[i] != b'u' {
            out.push(match b[i] {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                _ => return Err(decode_error(s, "Invalid \\escape", i - 1)),
            });
            i += 1;
            continue;
        }
        // \uXXXX: i is at the u
        let end = i + 5;
        if end >= b.len() {
            return Err(decode_error(s, "Invalid \\uXXXX escape", i));
        }
        let mut c = hex4(&b[i + 1..end]).ok_or_else(|| decode_error(s, "Invalid \\uXXXX escape", i))?;
        let mut next = end;
        // a high surrogate and another escape: a pair, when that one is low
        if (0xD800..=0xDBFF).contains(&c) && end + 6 < b.len() && b[end] == b'\\' && b[end + 1] == b'u' {
            let c2 = hex4(&b[end + 2..end + 6]).ok_or_else(|| decode_error(s, "Invalid \\uXXXX escape", end + 1))?;
            if (0xDC00..=0xDFFF).contains(&c2) {
                c = 0x10000 + (((c - 0xD800) << 10) | (c2 - 0xDC00));
                next = end + 6;
            }
        }
        out.push(char::from_u32(c).unwrap_or('\u{FFFD}'));
        i = next;
    }
}

/// A number at `i`, as _match_number_unicode reads it; None when there is
/// none (Python's StopIteration, said as "Expecting value").
fn scan_number(s: &str, start: usize) -> Option<Result<(Py, usize), JsonError>> {
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let mut i = start;
    if b[i] == b'-' {
        i += 1;
        if i >= b.len() {
            return None;
        }
    }
    match b[i] {
        b'1'..=b'9' => {
            i += 1;
            while digit(i) {
                i += 1;
            }
        }
        b'0' => i += 1,
        _ => return None,
    }
    let mut float = false;
    if i + 1 < b.len() && b[i] == b'.' && digit(i + 1) {
        float = true;
        i += 2;
        while digit(i) {
            i += 1;
        }
    }
    if i + 1 < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let e = i;
        i += 1;
        if i + 1 < b.len() && (b[i] == b'-' || b[i] == b'+') {
            i += 1;
        }
        while digit(i) {
            i += 1;
        }
        if b[i - 1].is_ascii_digit() {
            float = true;
        } else {
            i = e;
        }
    }
    let text = &s[start..i];
    if float {
        return Some(Ok((Py::Float(text.parse().unwrap_or(f64::NAN)), i)));
    }
    let digits = text.trim_start_matches('-');
    if digits.len() > INT_MAX_STR_DIGITS {
        return Some(Err(JsonError::Value(format!(
            "Exceeds the limit ({INT_MAX_STR_DIGITS} digits) for integer string conversion: value has {} digits; use sys.set_int_max_str_digits() to increase the limit",
            digits.len()
        ))));
    }
    let canonical = if digits == "0" { "0".to_string() } else { text.to_string() };
    Some(Ok((Py::Int(canonical), i)))
}

enum Open {
    List(Vec<Py>),
    /// the dict so far, and the key whose value comes next
    Dict(IndexMap<String, Py>, String),
}

/// After '{' (and its whitespace) at `i`, or after a ',': a key, its ':'
/// and the whitespace after; where its value starts.
fn scan_key(s: &str, i: usize) -> Result<(String, usize), JsonError> {
    let b = s.as_bytes();
    if b.get(i) != Some(&b'"') {
        return Err(decode_error(s, "Expecting property name enclosed in double quotes", i));
    }
    let (key, next) = scan_string(s, i + 1)?;
    let i = skip_ws(b, next);
    if b.get(i) != Some(&b':') {
        return Err(decode_error(s, "Expecting ':' delimiter", i));
    }
    Ok((key, skip_ws(b, i + 1)))
}

fn too_deep(what: &str) -> JsonError {
    JsonError::Recursion(format!("Stack overflow while decoding a JSON {what} from a unicode string"))
}

/// json.loads of a str (json.decoder.JSONDecoder.decode), without the
/// recursion: a stack of the lists and dicts still open.
pub fn loads_str(s: &str) -> Result<Py, JsonError> {
    if s.starts_with('\u{feff}') {
        return Err(decode_error(s, "Unexpected UTF-8 BOM (decode using utf-8-sig)", 0));
    }
    let b = s.as_bytes();
    let mut open: Vec<Open> = Vec::new();
    let mut i = skip_ws(b, 0);
    'value: loop {
        // a value starts at i
        let (mut val, mut end) = match b.get(i) {
            Some(b'"') => {
                let (t, e) = scan_string(s, i + 1)?;
                (Py::Str(t), e)
            }
            Some(b'{') => {
                if open.len() >= MAX_DEPTH {
                    return Err(too_deep("object"));
                }
                let j = skip_ws(b, i + 1);
                if b.get(j) == Some(&b'}') {
                    (Py::Dict(IndexMap::new()), j + 1)
                } else {
                    let (key, j) = scan_key(s, j)?;
                    open.push(Open::Dict(IndexMap::new(), key));
                    i = j;
                    continue 'value;
                }
            }
            Some(b'[') => {
                if open.len() >= MAX_DEPTH {
                    return Err(too_deep("array"));
                }
                let j = skip_ws(b, i + 1);
                if b.get(j) == Some(&b']') {
                    (Py::List(Vec::new()), j + 1)
                } else {
                    open.push(Open::List(Vec::new()));
                    i = j;
                    continue 'value;
                }
            }
            Some(_) if b[i..].starts_with(b"null") => (Py::None, i + 4),
            Some(_) if b[i..].starts_with(b"true") => (Py::Bool(true), i + 4),
            Some(_) if b[i..].starts_with(b"false") => (Py::Bool(false), i + 5),
            Some(_) if b[i..].starts_with(b"NaN") => (Py::Float(f64::NAN), i + 3),
            Some(_) if b[i..].starts_with(b"Infinity") => (Py::Float(f64::INFINITY), i + 8),
            Some(_) if b[i..].starts_with(b"-Infinity") => (Py::Float(f64::NEG_INFINITY), i + 9),
            Some(_) => match scan_number(s, i) {
                Some(r) => r?,
                None => return Err(decode_error(s, "Expecting value", i)),
            },
            None => return Err(decode_error(s, "Expecting value", i)),
        };
        // a value is whole: into what holds it, closing what it closes
        loop {
            let j = skip_ws(b, end);
            match open.last_mut() {
                None => {
                    if j != b.len() {
                        return Err(decode_error(s, "Extra data", j));
                    }
                    return Ok(val);
                }
                Some(Open::List(items)) => {
                    items.push(val);
                    if b.get(j) == Some(&b']') {
                        let Some(Open::List(items)) = open.pop() else { unreachable!() };
                        (val, end) = (Py::List(items), j + 1);
                        continue;
                    }
                    if b.get(j) != Some(&b',') {
                        return Err(decode_error(s, "Expecting ',' delimiter", j));
                    }
                    let k = skip_ws(b, j + 1);
                    if b.get(k) == Some(&b']') {
                        return Err(decode_error(s, "Illegal trailing comma before end of array", j));
                    }
                    i = k;
                    continue 'value;
                }
                Some(Open::Dict(map, key)) => {
                    map.insert(std::mem::take(key), val);
                    if b.get(j) == Some(&b'}') {
                        let Some(Open::Dict(map, _)) = open.pop() else { unreachable!() };
                        (val, end) = (Py::Dict(map), j + 1);
                        continue;
                    }
                    if b.get(j) != Some(&b',') {
                        return Err(decode_error(s, "Expecting ',' delimiter", j));
                    }
                    let k = skip_ws(b, j + 1);
                    if b.get(k) == Some(&b'}') {
                        return Err(decode_error(s, "Illegal trailing comma before end of object", j));
                    }
                    let (next_key, k) = scan_key(s, k)?;
                    *key = next_key;
                    i = k;
                    continue 'value;
                }
            }
        }
    }
}

/// json.loads of bytes: the encoding detected, then the text loaded.
pub fn loads(b: &[u8]) -> Result<Py, JsonError> {
    loads_str(&decode_bytes(b)?)
}

// --- values to text ---------------------------------------------------------

/// repr() of a float: the shortest digits that read back, written fixed
/// from 1e-4 up to 1e16 and as 1e+16 past that.
/// The shortest digits that read back as `f`, and the exponent of the
/// first. Where the float lies exactly halfway between two such strings,
/// Python's repr (David Gay's dtoa) takes the one ending in an even digit
/// and Rust's formatting the one above: here the even one, as Python. (A
/// change from pulsar-presence's copy, found by the side-by-side run:
/// 807887613374608.25 is "807887613374608.2" to Python.)
fn shortest_digits(f: f64) -> (String, i32) {
    let s = format!("{:e}", f.abs());
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let n = digits.len();
    // the float's exact decimal value (a float's expansion ends within 767 digits)
    let exact = format!("{:.800e}", f.abs());
    let (em, ee) = exact.split_once('e').unwrap_or((&exact, "0"));
    let ee: i32 = ee.parse().unwrap_or(0);
    let ed: String = em.chars().filter(|c| *c != '.').collect();
    let ed = ed.trim_end_matches('0');
    if ee != exp || ed.len() != n + 1 || !ed.ends_with('5') {
        return (digits, exp);
    }
    let low = &ed[..n];
    let Some(high) = increment(low) else { return (digits, exp) };
    let reads_back = |d: &str| {
        let text = format!("{}.{}e{exp}", &d[..1], &d[1..]);
        text.parse::<f64>().is_ok_and(|v| v == f.abs())
    };
    let even = |d: &str| d.bytes().last().is_some_and(|b| (b - b'0') % 2 == 0);
    for cand in [low.to_string(), high] {
        if even(&cand) && reads_back(&cand) {
            return (cand, exp);
        }
    }
    (digits, exp)
}

/// A run of digits plus one in its last place, or None when it carries out.
fn increment(d: &str) -> Option<String> {
    let mut b = d.as_bytes().to_vec();
    for i in (0..b.len()).rev() {
        if b[i] == b'9' {
            b[i] = b'0';
        } else {
            b[i] += 1;
            return String::from_utf8(b).ok();
        }
    }
    None
}

pub fn py_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.into();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let (digits, exp) = shortest_digits(f);
    let body = if (-4..16).contains(&exp) {
        if exp >= 0 {
            let e = exp as usize;
            if digits.len() <= e + 1 {
                format!("{digits}{}.0", "0".repeat(e + 1 - digits.len()))
            } else {
                format!("{}.{}", &digits[..e + 1], &digits[e + 1..])
            }
        } else {
            format!("0.{}{digits}", "0".repeat((-exp - 1) as usize))
        }
    } else {
        let m = if digits.len() == 1 { digits.clone() } else { format!("{}.{}", &digits[..1], &digits[1..]) };
        format!("{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    };
    if f < 0.0 {
        format!("-{body}")
    } else {
        body
    }
}

/// repr() of a str.
pub fn py_repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (0x7f..0xa0).contains(&(c as u32)) => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// repr() of a value.
pub fn py_repr(v: &Py) -> String {
    match v {
        Py::None => "None".into(),
        Py::Bool(b) => if *b { "True" } else { "False" }.into(),
        Py::Int(d) => d.clone(),
        Py::Float(f) => py_float(*f),
        Py::Str(s) => py_repr_str(s),
        Py::List(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Py::Dict(o) => format!(
            "{{{}}}",
            o.iter().map(|(k, v)| format!("{}: {}", py_repr_str(k), py_repr(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// str() of it: a str as itself, anything else as its repr.
pub fn py_str(v: &Py) -> String {
    match v {
        Py::Str(s) => s.clone(),
        v => py_repr(v),
    }
}

/// Python's truth value of it.
pub fn truthy(v: &Py) -> bool {
    match v {
        Py::None => false,
        Py::Bool(b) => *b,
        Py::Int(d) => d != "0",
        Py::Float(f) => *f != 0.0,
        Py::Str(s) => !s.is_empty(),
        Py::List(a) => !a.is_empty(),
        Py::Dict(o) => !o.is_empty(),
    }
}

/// type(v).__name__.
pub fn type_name(v: &Py) -> &'static str {
    match v {
        Py::None => "NoneType",
        Py::Bool(_) => "bool",
        Py::Int(_) => "int",
        Py::Float(_) => "float",
        Py::Str(_) => "str",
        Py::List(_) => "list",
        Py::Dict(_) => "dict",
    }
}

/// A str as json.dumps writes it (ASCII only, \uXXXX for the rest).
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

/// A value as json.dumps writes it (", " and ": " between items, NaN and
/// Infinity as Python writes them).
pub fn py_json(v: &Py) -> String {
    match v {
        Py::None => "null".into(),
        Py::Bool(b) => b.to_string(),
        Py::Int(d) => d.clone(),
        Py::Float(f) if f.is_nan() => "NaN".into(),
        Py::Float(f) if f.is_infinite() => if *f > 0.0 { "Infinity" } else { "-Infinity" }.into(),
        Py::Float(f) => py_float(*f),
        Py::Str(s) => json_str(s),
        Py::List(a) => format!("[{}]", a.iter().map(py_json).collect::<Vec<_>>().join(", ")),
        Py::Dict(o) => format!(
            "{{{}}}",
            o.iter().map(|(k, v)| format!("{}: {}", json_str(k), py_json(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}
