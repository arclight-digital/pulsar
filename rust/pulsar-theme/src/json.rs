//! JSON as the original's json module read and wrote it (from pulsar-mcp's
//! reader and writer, extended): keys in the order they came, a repeated
//! key's last value in its first place, integers of any length, floats as
//! repr() writes them, NaN and Infinity, lone surrogates read and written,
//! indent 1 or 2 or none, ensure_ascii either way, and json.JSONDecodeError's
//! own messages and positions (the C scanner's, which json.loads uses),
//! which the engine prints for an agent config
//! it can't read. serde_json does none of the last five, and sorts keys
//! unless built with preserve_order.

use crate::pyfmt;
use crate::pystr::PyStr;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Bool(bool),
    /// an int, as its decimal digits (Python's are unbounded)
    Int(String),
    Float(f64),
    Str(PyStr),
    Array(Vec<Value>),
    Object(Obj),
}

/// A dict: keys in first-insertion order; setting a key again keeps its place.
#[derive(Clone, Debug, Default)]
pub struct Obj(pub Vec<(PyStr, Value)>);

impl Obj {
    pub fn new() -> Obj {
        Obj(Vec::new())
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k.is(key)).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.0.iter_mut().find(|(k, _)| k.is(key)).map(|(_, v)| v)
    }

    pub fn set(&mut self, key: &str, v: Value) {
        match self.0.iter_mut().find(|(k, _)| k.is(key)) {
            Some(slot) => slot.1 = v,
            None => self.0.push((PyStr::from(key), v)),
        }
    }

    /// dict.pop(key, None)
    pub fn pop(&mut self, key: &str) -> Option<Value> {
        let i = self.0.iter().position(|(k, _)| k.is(key))?;
        Some(self.0.remove(i).1)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn keys(&self) -> Vec<String> {
        self.0.iter().map(|(k, _)| k.lossy()).collect()
    }

    pub fn of(pairs: Vec<(&str, Value)>) -> Obj {
        let mut o = Obj::new();
        for (k, v) in pairs {
            o.set(k, v);
        }
        o
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub fn s(text: &str) -> Value {
    Value::Str(PyStr::from(text))
}

pub fn opt_s(text: Option<&str>) -> Value {
    text.map_or(Value::Null, s)
}

impl Value {
    pub fn as_obj(&self) -> Option<&Obj> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<String> {
        match self {
            Value::Str(s) => Some(s.lossy()),
            _ => None,
        }
    }
}

/// Python's == between two loaded values: 1 == 1.0 == True, and dicts
/// equal whatever their order.
pub fn py_eq(a: &Value, b: &Value) -> bool {
    fn num(v: &Value) -> Option<f64> {
        match v {
            Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            Value::Int(d) => d.parse().ok(),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q)),
        (Value::Object(x), Value::Object(y)) => {
            x.0.len() == y.0.len() && x.0.iter().all(|(k, v)| y.0.iter().any(|(k2, v2)| k == k2 && py_eq(v, v2)))
        }
        _ => match (num(a), num(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
    }
}

/// Python's limit on the digits of an int read from text.
const MAX_INT_DIGITS: usize = 4300;

/// How deep Python 3.15's json scanner nests before its stack check fails,
/// at the 8 MiB default stack: about 57,930 arrays or objects (measured
/// for rust/pulsar-mcp, whose limit and RecursionError text these are).
/// The engine runs on a thread with room for that (lib.rs).
const MAX_DEPTH: usize = 57_933;

/// json.loads(text): the value, or the ValueError's message.
pub fn loads(text: &PyStr) -> Result<Value, String> {
    let s = &text.0;
    if s.first() == Some(&0xfeff) {
        return Err(err(s, "Unexpected UTF-8 BOM (decode using utf-8-sig)", 0));
    }
    let mut p = Parser { s, depth: 0 };
    let start = p.ws(0);
    let (v, end) = match p.scan(start) {
        Ok(x) => x,
        Err(Stop::At(i)) => return Err(err(s, "Expecting value", i)),
        Err(Stop::Fail(m)) => return Err(m),
    };
    let end = p.ws(end);
    if end != s.len() {
        return Err(err(s, "Extra data", end));
    }
    Ok(v)
}

/// JSONDecodeError's text: "msg: line L column C (char P)"
fn err(s: &[u32], msg: &str, pos: usize) -> String {
    let before = &s[..pos.min(s.len())];
    let lineno = before.iter().filter(|&&c| c == 0x0a).count() + 1;
    let colno = match before.iter().rposition(|&c| c == 0x0a) {
        Some(i) => pos - i,
        None => pos + 1,
    };
    format!("{msg}: line {lineno} column {colno} (char {pos})")
}

enum Stop {
    /// scan_once's StopIteration: nothing that starts a value here
    At(usize),
    Fail(String),
}

struct Parser<'a> {
    s: &'a [u32],
    depth: usize,
}

const fn c(ch: char) -> u32 {
    ch as u32
}

fn is_ws(ch: u32) -> bool {
    matches!(ch, 0x20 | 0x09 | 0x0a | 0x0d)
}

impl Parser<'_> {
    fn at(&self, i: usize) -> Option<u32> {
        self.s.get(i).copied()
    }

    fn ws(&self, mut i: usize) -> usize {
        while self.at(i).is_some_and(is_ws) {
            i += 1;
        }
        i
    }

    fn lit(&self, i: usize, word: &str) -> bool {
        let w: Vec<u32> = word.chars().map(|ch| ch as u32).collect();
        self.s.len() >= i + w.len() && self.s[i..i + w.len()] == *w
    }

    fn fail(&self, msg: &str, pos: usize) -> Stop {
        Stop::Fail(err(self.s, msg, pos))
    }

    fn scan(&mut self, i: usize) -> Result<(Value, usize), Stop> {
        let Some(ch) = self.at(i) else { return Err(Stop::At(i)) };
        match ch {
            0x22 => {
                let (s, end) = self.string(i + 1)?;
                Ok((Value::Str(s), end))
            }
            0x7b => {
                self.depth += 1;
                if self.depth >= MAX_DEPTH {
                    crate::exc::raise("RecursionError", "Stack overflow (used 8152 kB) while decoding a JSON object from a unicode string");
                }
                let r = self.object(i + 1);
                self.depth -= 1;
                r
            }
            0x5b => {
                self.depth += 1;
                if self.depth >= MAX_DEPTH {
                    crate::exc::raise("RecursionError", "Stack overflow (used 8152 kB) while decoding a JSON array from a unicode string");
                }
                let r = self.array(i + 1);
                self.depth -= 1;
                r
            }
            _ if ch == c('n') && self.lit(i, "null") => Ok((Value::Null, i + 4)),
            _ if ch == c('t') && self.lit(i, "true") => Ok((Value::Bool(true), i + 4)),
            _ if ch == c('f') && self.lit(i, "false") => Ok((Value::Bool(false), i + 5)),
            _ if ch == c('N') && self.lit(i, "NaN") => Ok((Value::Float(f64::NAN), i + 3)),
            _ if ch == c('I') && self.lit(i, "Infinity") => Ok((Value::Float(f64::INFINITY), i + 8)),
            _ if ch == c('-') && self.lit(i, "-Infinity") => Ok((Value::Float(f64::NEG_INFINITY), i + 9)),
            _ => self.number(i),
        }
    }

    fn digits(&self, mut i: usize) -> usize {
        while self.at(i).is_some_and(|d| (c('0')..=c('9')).contains(&d)) {
            i += 1;
        }
        i
    }

    fn number(&self, start: usize) -> Result<(Value, usize), Stop> {
        let mut i = start;
        if self.at(i) == Some(c('-')) {
            i += 1;
        }
        match self.at(i) {
            Some(0x30) => i += 1,
            Some(d) if (c('1')..=c('9')).contains(&d) => i = self.digits(i),
            _ => return Err(Stop::At(start)),
        }
        let int_end = i;
        let mut is_float = false;
        if self.at(i) == Some(c('.')) && self.at(i + 1).is_some_and(|d| (c('0')..=c('9')).contains(&d)) {
            i = self.digits(i + 1);
            is_float = true;
        }
        if matches!(self.at(i), Some(0x65 | 0x45)) {
            let mut j = i + 1;
            if matches!(self.at(j), Some(0x2b | 0x2d)) {
                j += 1;
            }
            let k = self.digits(j);
            if k > j {
                i = k;
                is_float = true;
            }
        }
        let text: String = self.s[start..i].iter().map(|&d| d as u8 as char).collect();
        if is_float {
            return Ok((Value::Float(text.parse().unwrap_or(f64::INFINITY)), i));
        }
        let neg = text.starts_with('-');
        let digits = &text[usize::from(neg)..];
        if int_end - start - usize::from(neg) > MAX_INT_DIGITS {
            return Err(Stop::Fail(format!(
                "Exceeds the limit ({MAX_INT_DIGITS} digits) for integer string conversion: value has {} digits; use sys.set_int_max_str_digits() to increase the limit",
                int_end - start - usize::from(neg)
            )));
        }
        Ok((Value::Int(if neg && digits != "0" { text.clone() } else { digits.to_string() }), i))
    }

    fn hex4(&self, i: usize) -> Option<u32> {
        let mut v = 0;
        for k in 0..4 {
            let d = self.at(i + k).and_then(char::from_u32).and_then(|ch| ch.to_digit(16))?;
            v = v * 16 + d;
        }
        Some(v)
    }

    /// scanstring(s, end): `end` is just past the opening quote
    fn string(&self, end: usize) -> Result<(PyStr, usize), Stop> {
        let begin = end - 1;
        let mut out = Vec::new();
        let mut i = end;
        loop {
            let Some(ch) = self.at(i) else { return Err(self.fail("Unterminated string starting at", begin)) };
            match ch {
                0x22 => return Ok((PyStr(out), i + 1)),
                0x5c => {
                    let Some(e) = self.at(i + 1) else { return Err(self.fail("Unterminated string starting at", begin)) };
                    let ch = match char::from_u32(e) {
                        Some('"') => 0x22,
                        Some('\\') => 0x5c,
                        Some('/') => 0x2f,
                        Some('b') => 0x08,
                        Some('f') => 0x0c,
                        Some('n') => 0x0a,
                        Some('r') => 0x0d,
                        Some('t') => 0x09,
                        Some('u') => {
                            let Some(mut uni) = self.hex4(i + 2) else {
                                return Err(self.fail("Invalid \\uXXXX escape", i + 1));
                            };
                            let mut next = i + 6;
                            if (0xd800..=0xdbff).contains(&uni) && self.at(next) == Some(c('\\')) && self.at(next + 1) == Some(c('u')) {
                                let Some(lo) = self.hex4(next + 2) else {
                                    return Err(self.fail("Invalid \\uXXXX escape", next + 1));
                                };
                                if (0xdc00..=0xdfff).contains(&lo) {
                                    uni = 0x10000 + (((uni - 0xd800) << 10) | (lo - 0xdc00));
                                    next += 6;
                                }
                            }
                            out.push(uni);
                            i = next;
                            continue;
                        }
                        _ => {
                            // the C scanner's wording, at the backslash
                            // (json.loads uses _json.c; the pure-Python
                            // scanner names the character and points past it)
                            return Err(self.fail("Invalid \\escape", i));
                        }
                    };
                    out.push(ch);
                    i += 2;
                }
                _ if ch < 0x20 => {
                    return Err(self.fail("Invalid control character at", i));
                }
                _ => {
                    out.push(ch);
                    i += 1;
                }
            }
        }
    }

    fn array(&mut self, mut end: usize) -> Result<(Value, usize), Stop> {
        let mut items = Vec::new();
        end = self.ws(end);
        if self.at(end) == Some(c(']')) {
            return Ok((Value::Array(items), end + 1));
        }
        loop {
            let (v, e) = match self.scan(end) {
                Ok(x) => x,
                Err(Stop::At(p)) => return Err(self.fail("Expecting value", p)),
                Err(f) => return Err(f),
            };
            items.push(v);
            end = self.ws(e);
            let next = self.at(end);
            end += 1;
            if next == Some(c(']')) {
                return Ok((Value::Array(items), end));
            }
            if next != Some(c(',')) {
                return Err(self.fail("Expecting ',' delimiter", end - 1));
            }
            let comma = end - 1;
            end = self.ws(end);
            if self.at(end) == Some(c(']')) {
                return Err(self.fail("Illegal trailing comma before end of array", comma));
            }
        }
    }

    fn object(&mut self, mut end: usize) -> Result<(Value, usize), Stop> {
        let mut obj = Obj::new();
        let mut index: HashMap<PyStr, usize> = HashMap::new();
        end = self.ws(end);
        match self.at(end) {
            Some(0x7d) => return Ok((Value::Object(obj), end + 1)),
            Some(0x22) => {}
            _ => return Err(self.fail("Expecting property name enclosed in double quotes", end)),
        }
        end += 1;
        loop {
            let (key, e) = self.string(end)?;
            end = self.ws(e);
            if self.at(end) != Some(c(':')) {
                return Err(self.fail("Expecting ':' delimiter", end));
            }
            end = self.ws(end + 1);
            let (v, e) = match self.scan(end) {
                Ok(x) => x,
                Err(Stop::At(p)) => return Err(self.fail("Expecting value", p)),
                Err(f) => return Err(f),
            };
            match index.get(&key) {
                Some(&at) => obj.0[at].1 = v,
                None => {
                    index.insert(key.clone(), obj.0.len());
                    obj.0.push((key, v));
                }
            }
            end = self.ws(e);
            let next = self.at(end);
            end += 1;
            if next == Some(c('}')) {
                return Ok((Value::Object(obj), end));
            }
            if next != Some(c(',')) {
                return Err(self.fail("Expecting ',' delimiter", end - 1));
            }
            let comma = end - 1;
            end = self.ws(end);
            let next = self.at(end);
            end += 1;
            if next != Some(c('"')) {
                if next == Some(c('}')) {
                    return Err(self.fail("Illegal trailing comma before end of object", comma));
                }
                return Err(self.fail("Expecting property name enclosed in double quotes", end - 1));
            }
        }
    }
}

/// json.dumps(v, indent=indent, ensure_ascii=ascii). With ensure_ascii off,
/// a lone surrogate is written as it is, as Python writes it (the engine's
/// json_text then escapes it; toml_str leaves it to fail the write).
pub fn dumps_with(v: &Value, indent: Option<usize>, ascii: bool) -> PyStr {
    let mut out = Vec::new();
    dump(v, &mut out, indent, ascii, 0);
    PyStr(out)
}

/// json.dumps(v, indent=indent): ASCII
pub fn dumps(v: &Value, indent: Option<usize>) -> String {
    dumps_with(v, indent, true).lossy()
}

fn push(out: &mut Vec<u32>, s: &str) {
    out.extend(s.chars().map(|ch| ch as u32));
}

fn newline(out: &mut Vec<u32>, indent: Option<usize>, level: usize) {
    if let Some(n) = indent {
        out.push(0x0a);
        out.extend(std::iter::repeat_n(0x20, n * level));
    }
}

fn dump(v: &Value, out: &mut Vec<u32>, indent: Option<usize>, ascii: bool, level: usize) {
    let sep = if indent.is_some() { "," } else { ", " };
    match v {
        Value::Null => push(out, "null"),
        Value::Bool(true) => push(out, "true"),
        Value::Bool(false) => push(out, "false"),
        Value::Int(d) => push(out, d),
        Value::Float(f) if f.is_nan() => push(out, "NaN"),
        Value::Float(f) if f.is_infinite() => push(out, if *f > 0.0 { "Infinity" } else { "-Infinity" }),
        Value::Float(f) => push(out, &pyfmt::repr(*f)),
        Value::Str(s) => dump_str(s, out, ascii),
        Value::Array(items) => {
            if items.is_empty() {
                return push(out, "[]");
            }
            out.push(c('['));
            for (n, item) in items.iter().enumerate() {
                if n > 0 {
                    push(out, sep);
                }
                newline(out, indent, level + 1);
                dump(item, out, indent, ascii, level + 1);
            }
            newline(out, indent, level);
            out.push(c(']'));
        }
        Value::Object(o) => {
            if o.is_empty() {
                return push(out, "{}");
            }
            out.push(c('{'));
            for (n, (k, item)) in o.0.iter().enumerate() {
                if n > 0 {
                    push(out, sep);
                }
                newline(out, indent, level + 1);
                dump_str(k, out, ascii);
                push(out, ": ");
                dump(item, out, indent, ascii, level + 1);
            }
            newline(out, indent, level);
            out.push(c('}'));
        }
    }
}

fn dump_str(s: &PyStr, out: &mut Vec<u32>, ascii: bool) {
    out.push(c('"'));
    for &ch in &s.0 {
        match ch {
            0x22 => push(out, "\\\""),
            0x5c => push(out, "\\\\"),
            0x0a => push(out, "\\n"),
            0x0d => push(out, "\\r"),
            0x09 => push(out, "\\t"),
            0x08 => push(out, "\\b"),
            0x0c => push(out, "\\f"),
            0x00..=0x1f => push(out, &format!("\\u{ch:04x}")),
            // ensure_ascii=False keeps a lone surrogate as it is (a byte
            // that wasn't UTF-8 goes back out as that byte, or fails a
            // strict encode)
            0xd800..=0xdfff if !ascii => out.push(ch),
            0xd800..=0xdfff => push(out, &format!("\\u{ch:04x}")),
            0x20..=0x7e => out.push(ch),
            _ if !ascii => out.push(ch),
            0x10000.. => {
                let v = ch - 0x10000;
                push(out, &format!("\\u{:04x}\\u{:04x}", 0xd800 + (v >> 10), 0xdc00 + (v & 0x3ff)));
            }
            _ => push(out, &format!("\\u{ch:04x}")),
        }
    }
    out.push(c('"'));
}

/// bool(v)
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Int(d) => d != "0",
        Value::Float(f) => *f != 0.0,
        Value::Str(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(s: &str) -> Result<Value, String> {
        loads(&PyStr::from(s))
    }

    #[test]
    fn errors_are_worded_as_python() {
        assert_eq!(l("not json {").unwrap_err(), "Expecting value: line 1 column 1 (char 0)");
        assert_eq!(l("{\"a\": 1,}").unwrap_err(), "Illegal trailing comma before end of object: line 1 column 8 (char 7)");
        assert_eq!(l("[1] x").unwrap_err(), "Extra data: line 1 column 5 (char 4)");
        assert_eq!(l("{\"a\" 1}").unwrap_err(), "Expecting ':' delimiter: line 1 column 6 (char 5)");
    }

    /// json.loads in the image's Python 3.15.2 (its C scanner), on the same
    /// text: "" where it reads it
    #[test]
    fn errors_are_the_c_scanners() {
        #[rustfmt::skip]
        let cases: [(&str, &str); 94] = [
            ("{\"theme\": \"a\\x\"}", "Invalid \\escape: line 1 column 13 (char 12)"),
            ("{\"theme\": \"a\u{1}b\"}", "Invalid control character at: line 1 column 13 (char 12)"),
            ("{\"a\": \"\\u12\"}", "Invalid \\uXXXX escape: line 1 column 9 (char 8)"),
            ("{\"theme\": \"a\\ud800\"}", ""),
            ("{\"a\": [1, 2", "Expecting ',' delimiter: line 1 column 12 (char 11)"),
            ("{\"a\": 1}{\"b\": 2}", "Extra data: line 1 column 9 (char 8)"),
            ("{\"theme\": \"dark\",}", "Illegal trailing comma before end of object: line 1 column 17 (char 16)"),
            ("\u{feff}{\"theme\": \"x\"}", "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)"),
            ("\"abc", "Unterminated string starting at: line 1 column 1 (char 0)"),
            ("\"abc\\", "Unterminated string starting at: line 1 column 1 (char 0)"),
            ("\"\\", "Unterminated string starting at: line 1 column 1 (char 0)"),
            ("\"\\u", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\u1", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\u12", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\u123", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\u1234", "Unterminated string starting at: line 1 column 1 (char 0)"),
            ("\"\\u12345\"", ""),
            ("\"\\u12g4\"", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\uzzzz\"", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\ud800\\u12\"", "Invalid \\uXXXX escape: line 1 column 9 (char 8)"),
            ("\"\\ud800\\uzzzz\"", "Invalid \\uXXXX escape: line 1 column 9 (char 8)"),
            ("\"\\ud800\\u\"", "Invalid \\uXXXX escape: line 1 column 9 (char 8)"),
            ("\"\\ud800\\\"", "Unterminated string starting at: line 1 column 1 (char 0)"),
            ("\"\\ud800\\x\"", "Invalid \\escape: line 1 column 8 (char 7)"),
            ("\"\\ud800\\udc00\"", ""),
            ("\"\\ud800x\"", ""),
            ("\"\\u0x12\"", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\u-123\"", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\u+123\"", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\u 123\"", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\\u12_3\"", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            ("\"\u{0}\"", "Invalid control character at: line 1 column 2 (char 1)"),
            ("\"\u{1f}\"", "Invalid control character at: line 1 column 2 (char 1)"),
            ("\"\u{7f}\"", ""),
            ("\"a\nb\"", "Invalid control character at: line 1 column 3 (char 2)"),
            ("\"a\u{9}b\"", "Invalid control character at: line 1 column 3 (char 2)"),
            ("[", "Expecting value: line 1 column 2 (char 1)"),
            ("]", "Expecting value: line 1 column 1 (char 0)"),
            ("{", "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"),
            ("}", "Expecting value: line 1 column 1 (char 0)"),
            ("{\"a\"", "Expecting ':' delimiter: line 1 column 5 (char 4)"),
            ("{\"a\":", "Expecting value: line 1 column 6 (char 5)"),
            ("{\"a\" 1}", "Expecting ':' delimiter: line 1 column 6 (char 5)"),
            ("{\"a\":1,", "Expecting property name enclosed in double quotes: line 1 column 8 (char 7)"),
            ("{\"a\":1,}", "Illegal trailing comma before end of object: line 1 column 7 (char 6)"),
            ("{\"a\":1 \"b\":2}", "Expecting ',' delimiter: line 1 column 8 (char 7)"),
            ("{1:2}", "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"),
            ("{'a':1}", "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"),
            ("[1,]", "Illegal trailing comma before end of array: line 1 column 3 (char 2)"),
            ("[1 2]", "Expecting ',' delimiter: line 1 column 4 (char 3)"),
            ("[,]", "Expecting value: line 1 column 2 (char 1)"),
            ("[1,,2]", "Expecting value: line 1 column 4 (char 3)"),
            ("-", "Expecting value: line 1 column 1 (char 0)"),
            ("-x", "Expecting value: line 1 column 1 (char 0)"),
            ("1.", "Extra data: line 1 column 2 (char 1)"),
            ("1.e5", "Extra data: line 1 column 2 (char 1)"),
            ("1e", "Extra data: line 1 column 2 (char 1)"),
            ("1e+", "Extra data: line 1 column 2 (char 1)"),
            ("01", "Extra data: line 1 column 2 (char 1)"),
            ("00", "Extra data: line 1 column 2 (char 1)"),
            ("-01", "Extra data: line 1 column 3 (char 2)"),
            (".5", "Expecting value: line 1 column 1 (char 0)"),
            ("+1", "Expecting value: line 1 column 1 (char 0)"),
            ("nul", "Expecting value: line 1 column 1 (char 0)"),
            ("tru", "Expecting value: line 1 column 1 (char 0)"),
            ("NaN", ""),
            ("-NaN", "Expecting value: line 1 column 1 (char 0)"),
            ("Infinity", ""),
            ("-Infinity", ""),
            ("infinity", "Expecting value: line 1 column 1 (char 0)"),
            ("[NaN, Infinity]", ""),
            ("", "Expecting value: line 1 column 1 (char 0)"),
            (" ", "Expecting value: line 1 column 2 (char 1)"),
            ("\n\n  x", "Expecting value: line 3 column 3 (char 4)"),
            ("{\n\"a\": \n\u{2}}", "Expecting value: line 3 column 1 (char 8)"),
            ("{\"a\":\"b\"\n,\n}", "Illegal trailing comma before end of object: line 2 column 1 (char 9)"),
            ("\"\\ud800\\ud800\"", ""),
            ("\"\\udc00\"", ""),
            ("\"\\/\"", ""),
            ("\"\\b\\f\\n\\r\\t\"", ""),
            ("\"\\U1234\"", "Invalid \\escape: line 1 column 2 (char 1)"),
            ("\"\\a\"", "Invalid \\escape: line 1 column 2 (char 1)"),
            ("\"\\0\"", "Invalid \\escape: line 1 column 2 (char 1)"),
            ("[\"a\\", "Unterminated string starting at: line 1 column 2 (char 1)"),
            ("{\"a\\q\": 1}", "Invalid \\escape: line 1 column 4 (char 3)"),
            ("{\"\u{5}\": 1}", "Invalid control character at: line 1 column 3 (char 2)"),
            ("[1]x", "Extra data: line 1 column 4 (char 3)"),
            ("[1] x", "Extra data: line 1 column 5 (char 4)"),
            ("1 2", "Extra data: line 1 column 3 (char 2)"),
            ("true false", "Extra data: line 1 column 6 (char 5)"),
            ("\"\\uD834\\uDD1E\"", ""),
            ("\"\\ud834\\udd1\"", "Invalid \\uXXXX escape: line 1 column 9 (char 8)"),
            ("{\"a\": \"b\\", "Unterminated string starting at: line 1 column 7 (char 6)"),
            ("[\n  1,\n  \"\\c\"\n]", "Invalid \\escape: line 3 column 4 (char 10)"),
        ];
        for (text, want) in cases {
            assert_eq!(l(text).err().unwrap_or_default(), want, "{text:?}");
        }
    }

    #[test]
    fn a_lone_surrogate_is_kept_without_ensure_ascii_and_escaped_with_it() {
        let v = Value::Str(PyStr(vec![0x61, 0xdcff]));
        assert_eq!(dumps_with(&v, None, false), PyStr(vec![0x22, 0x61, 0xdcff, 0x22]));
        assert_eq!(dumps(&v, None), "\"a\\udcff\"");
    }

    #[test]
    fn dumps_indents_as_python() {
        let v = l("{\"a\": [1, 2.0, {}], \"b\": \"\u{e9}\"}").unwrap();
        assert_eq!(dumps(&v, Some(1)), "{\n \"a\": [\n  1,\n  2.0,\n  {}\n ],\n \"b\": \"\\u00e9\"\n}");
        assert_eq!(dumps_with(&v, None, false).lossy(), "{\"a\": [1, 2.0, {}], \"b\": \"\u{e9}\"}");
    }
}
