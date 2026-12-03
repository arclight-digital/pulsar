//! JSON as the original's json module read and wrote it, and the Python
//! operations the original applied to what it read.
//!
//! Reading is json.loads: Python 3.15's C scanner, step for step, so a
//! document it refuses is refused here with the same message and position
//! ("Expecting ',' delimiter: line 1 column 9 (char 8)"), ints of any length
//! (but at most 4300 digits), NaN and Infinity, a repeated key's last value
//! in its first place, lone surrogate escapes kept. Writing is json.dump
//! with indent=1: ASCII only, keys in the order they came, floats as repr()
//! writes them. (The reader and writer started from pulsar-mcp's.)
//!
//! The rest is what the original did with the values: p["type"],
//! dev.get("size"), int(), ==, <, %, str() and repr(), each with the
//! exception Python raised for a value of the wrong kind, in its words,
//! since a plan systemd-repart writes oddly must stop the run where it
//! stopped the original.

use crate::pystr::PyStr;
use crate::unicode;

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

/// A dict: keys in first-insertion order.
#[derive(Clone, Debug, Default)]
pub struct Obj(pub Vec<(PyStr, Value)>);

impl Obj {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k.is(key)).map(|(_, v)| v)
    }
}

/// An exception the original raised: its class as a traceback names it,
/// and str() of it.
#[derive(Debug, Clone)]
pub struct Exc {
    pub class: &'static str,
    pub text: PyStr,
}

impl Exc {
    pub fn new(class: &'static str, text: impl Into<PyStr>) -> Exc {
        Exc { class, text: text.into() }
    }

    /// The traceback's last line.
    pub fn line(&self) -> PyStr {
        PyStr::from(self.class).plus_str(": ").plus(&self.text)
    }

    /// Whether `except (ValueError, LookupError, TypeError)` catches it.
    pub fn is_value_lookup_or_type(&self) -> bool {
        matches!(self.class, "ValueError" | "json.decoder.JSONDecodeError" | "KeyError" | "IndexError" | "TypeError")
    }

    /// Whether `except ValueError` catches it.
    pub fn is_value_error(&self) -> bool {
        matches!(self.class, "ValueError" | "json.decoder.JSONDecodeError")
    }
}

// ---------------------------------------------------------------------------
// json.loads
// ---------------------------------------------------------------------------

/// How deep Python 3.15's json scanner nests before its stack check fails,
/// at the 8 MiB default stack: one more array or object is a
/// RecursionError, whose message names the stack it had used then. The
/// original's limit moves a level or two from run to run (57,967 to 57,969
/// levels read, 8152 to 8160 kB, measured against it in the Pulsar image);
/// this is the middle of what was seen.
pub const MAX_DEPTH: usize = 57_969;

/// Python's limit on the digits of an int read from text.
const MAX_INT_DIGITS: usize = 4300;

/// json.loads(s), or the exception it raised.
pub fn loads(s: &PyStr) -> Result<Value, Exc> {
    let v = &s.0;
    if v.first() == Some(&0xfeff) {
        return Err(decode_error("Unexpected UTF-8 BOM (decode using utf-8-sig)", v, 0));
    }
    let mut p = Scanner { s: v, depth: 0 };
    let start = p.ws(0);
    let (value, end) = match p.scan(start) {
        Ok(x) => x,
        Err(Fail::Stop(at)) => return Err(decode_error("Expecting value", v, at)),
        Err(Fail::Raise(e)) => return Err(e),
    };
    let end = p.ws(end);
    if end != v.len() {
        return Err(decode_error("Extra data", v, end));
    }
    Ok(value)
}

/// JSONDecodeError(msg, doc, pos): "msg: line L column C (char P)".
fn decode_error(msg: &str, doc: &[u32], pos: usize) -> Exc {
    let before = &doc[..pos.min(doc.len())];
    let line = before.iter().filter(|&&c| c == 0x0a).count() + 1;
    let col = match before.iter().rposition(|&c| c == 0x0a) {
        Some(nl) => pos - nl,
        None => pos + 1,
    };
    Exc::new("json.decoder.JSONDecodeError", format!("{msg}: line {line} column {col} (char {pos})"))
}

enum Fail {
    /// StopIteration(idx): nothing to read at idx, "Expecting value" there
    Stop(usize),
    Raise(Exc),
}

struct Scanner<'a> {
    s: &'a [u32],
    depth: usize,
}

const fn is_ws(c: u32) -> bool {
    matches!(c, 0x20 | 0x09 | 0x0a | 0x0d)
}

const fn is_digit(c: u32) -> bool {
    c >= b'0' as u32 && c <= b'9' as u32
}

impl Scanner<'_> {
    fn at(&self, i: usize) -> Option<u32> {
        self.s.get(i).copied()
    }

    fn ws(&self, mut i: usize) -> usize {
        while matches!(self.at(i), Some(c) if is_ws(c)) {
            i += 1;
        }
        i
    }

    fn word(&self, i: usize, w: &str) -> bool {
        let w: Vec<u32> = w.chars().map(|c| c as u32).collect();
        // the C scanner wants the whole word in the text (idx + len - 1 < length)
        i + w.len() <= self.s.len() && self.s[i..i + w.len()] == w[..]
    }

    fn err(&self, msg: &str, pos: usize) -> Fail {
        Fail::Raise(decode_error(msg, self.s, pos))
    }

    /// scan_once_unicode: one value at idx; the value and the index after it.
    fn scan(&mut self, idx: usize) -> Result<(Value, usize), Fail> {
        let Some(c) = self.at(idx) else { return Err(Fail::Stop(idx)) };
        match char::from_u32(c) {
            Some('"') => return self.string(idx + 1).map(|(s, e)| (Value::Str(s), e)),
            Some('{') | Some('[') => {
                // Py_EnterRecursiveCall's stack check
                if self.depth + 1 >= MAX_DEPTH {
                    let kind = if c == '{' as u32 { "object" } else { "array" };
                    return Err(Fail::Raise(Exc::new(
                        "RecursionError",
                        format!("Stack overflow (used 8156 kB) while decoding a JSON {kind} from a unicode string"),
                    )));
                }
                self.depth += 1;
                let r = if c == '{' as u32 { self.object(idx + 1) } else { self.array(idx + 1) };
                self.depth -= 1;
                return r;
            }
            Some('n') if self.word(idx, "null") => return Ok((Value::Null, idx + 4)),
            Some('t') if self.word(idx, "true") => return Ok((Value::Bool(true), idx + 4)),
            Some('f') if self.word(idx, "false") => return Ok((Value::Bool(false), idx + 5)),
            Some('N') if self.word(idx, "NaN") => return Ok((Value::Float(f64::NAN), idx + 3)),
            Some('I') if self.word(idx, "Infinity") => return Ok((Value::Float(f64::INFINITY), idx + 8)),
            Some('-') if self.word(idx, "-Infinity") => return Ok((Value::Float(f64::NEG_INFINITY), idx + 9)),
            _ => {}
        }
        self.number(idx)
    }

    /// _match_number_unicode
    fn number(&self, start: usize) -> Result<(Value, usize), Fail> {
        let len = self.s.len();
        let mut idx = start;
        if self.at(idx) == Some('-' as u32) {
            idx += 1;
            if idx >= len {
                return Err(Fail::Stop(start));
            }
        }
        match self.at(idx) {
            Some(c) if (('1' as u32)..=('9' as u32)).contains(&c) => {
                idx += 1;
                while matches!(self.at(idx), Some(d) if is_digit(d)) {
                    idx += 1;
                }
            }
            Some(0x30) => idx += 1,
            _ => return Err(Fail::Stop(start)),
        }
        let mut is_float = false;
        // a '.' followed by a digit: the fraction
        if idx + 1 < len && self.s[idx] == '.' as u32 && is_digit(self.s[idx + 1]) {
            is_float = true;
            idx += 2;
            while matches!(self.at(idx), Some(d) if is_digit(d)) {
                idx += 1;
            }
        }
        // an 'e' with more after it: the exponent, or back to before it
        if idx + 1 < len && (self.s[idx] == 'e' as u32 || self.s[idx] == 'E' as u32) {
            let e_start = idx;
            idx += 1;
            if idx + 1 < len && (self.s[idx] == '-' as u32 || self.s[idx] == '+' as u32) {
                idx += 1;
            }
            while matches!(self.at(idx), Some(d) if is_digit(d)) {
                idx += 1;
            }
            if is_digit(self.s[idx - 1]) {
                is_float = true;
            } else {
                idx = e_start;
            }
        }
        let text: String = self.s[start..idx].iter().map(|&d| d as u8 as char).collect();
        if is_float {
            return Ok((Value::Float(text.parse().unwrap_or(f64::NAN)), idx));
        }
        let neg = text.starts_with('-');
        let digits = &text[usize::from(neg)..];
        if digits.len() > MAX_INT_DIGITS {
            return Err(Fail::Raise(Exc::new(
                "ValueError",
                format!(
                    "Exceeds the limit ({MAX_INT_DIGITS} digits) for integer string conversion: value has {} digits; \
                     use sys.set_int_max_str_digits() to increase the limit",
                    digits.len()
                ),
            )));
        }
        Ok((Value::Int(if neg && digits != "0" { text } else { digits.to_string() }), idx))
    }

    /// scanstring_unicode: the string whose opening quote is at end - 1.
    fn string(&self, mut end: usize) -> Result<(PyStr, usize), Fail> {
        let s = self.s;
        let len = s.len();
        let begin = end - 1;
        let mut out = Vec::new();
        loop {
            let mut next = end;
            let mut c = 0;
            while next < len {
                c = s[next];
                if c == '"' as u32 || c == '\\' as u32 {
                    break;
                }
                if c <= 0x1f {
                    return Err(self.err("Invalid control character at", next));
                }
                next += 1;
            }
            if next >= len {
                return Err(self.err("Unterminated string starting at", begin));
            }
            out.extend_from_slice(&s[end..next]);
            next += 1;
            if c == '"' as u32 {
                return Ok((PyStr(out), next));
            }
            if next == len {
                return Err(self.err("Unterminated string starting at", begin));
            }
            let e = s[next];
            if e != 'u' as u32 {
                end = next + 1;
                let ch = match char::from_u32(e) {
                    Some('"') => 0x22,
                    Some('\\') => 0x5c,
                    Some('/') => 0x2f,
                    Some('b') => 0x08,
                    Some('f') => 0x0c,
                    Some('n') => 0x0a,
                    Some('r') => 0x0d,
                    Some('t') => 0x09,
                    _ => return Err(self.err("Invalid \\escape", end - 2)),
                };
                out.push(ch);
                continue;
            }
            next += 1;
            end = next + 4;
            if end >= len {
                return Err(self.err("Invalid \\uXXXX escape", next - 1));
            }
            let hex = |from: usize, to: usize| -> Option<u32> {
                s[from..to].iter().try_fold(0u32, |v, &d| char::from_u32(d).and_then(|ch| ch.to_digit(16)).map(|x| v * 16 + x))
            };
            let Some(mut u) = hex(next, end) else { return Err(self.err("Invalid \\uXXXX escape", end - 5)) };
            // a high surrogate with a \u escape right after: maybe a pair
            if (0xd800..=0xdbff).contains(&u) && end + 6 < len && s[end] == '\\' as u32 && s[end + 1] == 'u' as u32 {
                let lo_end = end + 6;
                let Some(lo) = hex(end + 2, lo_end) else { return Err(self.err("Invalid \\uXXXX escape", lo_end - 5)) };
                if (0xdc00..=0xdfff).contains(&lo) {
                    u = 0x10000 + ((u - 0xd800) << 10) + (lo - 0xdc00);
                    end = lo_end;
                }
            }
            out.push(u);
        }
    }

    /// _parse_array_unicode: after its '['.
    fn array(&mut self, idx: usize) -> Result<(Value, usize), Fail> {
        let mut items = Vec::new();
        let mut idx = self.ws(idx);
        if self.at(idx) != Some(']' as u32) {
            loop {
                let (v, next) = self.scan(idx)?;
                items.push(v);
                idx = self.ws(next);
                if self.at(idx) == Some(']' as u32) {
                    break;
                }
                if self.at(idx) != Some(',' as u32) {
                    return Err(self.err("Expecting ',' delimiter", idx));
                }
                let comma = idx;
                idx = self.ws(idx + 1);
                if self.at(idx) == Some(']' as u32) {
                    return Err(self.err("Illegal trailing comma before end of array", comma));
                }
            }
        }
        Ok((Value::Array(items), idx + 1))
    }

    /// _parse_object_unicode: after its '{'.
    fn object(&mut self, idx: usize) -> Result<(Value, usize), Fail> {
        let mut obj = Obj::default();
        let mut idx = self.ws(idx);
        if self.at(idx) != Some('}' as u32) {
            loop {
                if self.at(idx) != Some('"' as u32) {
                    return Err(self.err("Expecting property name enclosed in double quotes", idx));
                }
                let (key, next) = self.string(idx + 1)?;
                idx = self.ws(next);
                if self.at(idx) != Some(':' as u32) {
                    return Err(self.err("Expecting ':' delimiter", idx));
                }
                idx = self.ws(idx + 1);
                let (v, next) = self.scan(idx)?;
                // a repeated key: the last value, in the first one's place
                match obj.0.iter_mut().find(|(k, _)| *k == key) {
                    Some(slot) => slot.1 = v,
                    None => obj.0.push((key, v)),
                }
                idx = self.ws(next);
                if self.at(idx) == Some('}' as u32) {
                    break;
                }
                if self.at(idx) != Some(',' as u32) {
                    return Err(self.err("Expecting ',' delimiter", idx));
                }
                let comma = idx;
                idx = self.ws(idx + 1);
                if self.at(idx) == Some('}' as u32) {
                    return Err(self.err("Illegal trailing comma before end of object", comma));
                }
            }
        }
        Ok((Value::Object(obj), idx + 1))
    }
}

// ---------------------------------------------------------------------------
// json.dump(v, sys.stdout, indent=1)
// ---------------------------------------------------------------------------

/// The deepest a list or dict can sit (the outermost is 1) for json.dump
/// to write it: the indented dump is the pure-Python encoder, one generator
/// frame per level under Python's recursion limit of 1000, and one more
/// level is a RecursionError there (measured against the original: a
/// partition label of 993 nested lists printed, 994 did not).
pub const MAX_DUMP_DEPTH: usize = 995;

/// What json.dump(v, indent=1) writes; or, for a value nested past
/// MAX_DUMP_DEPTH, what it had written when the RecursionError came, and
/// the error with the notes the encoder added on its way out ("when
/// serializing list item 0", innermost first).
pub fn dump_indent1(v: &Value) -> Result<String, (String, Exc)> {
    let mut out = String::new();
    let mut notes: Vec<PyStr> = Vec::new();
    match dump(v, 0, 1, &mut out, &mut notes) {
        Ok(()) => Ok(out),
        Err(()) => {
            let mut text = PyStr::from("maximum recursion depth exceeded");
            for n in &notes {
                text = text.plus_str("\n").plus(n);
            }
            Err((out, Exc::new("RecursionError", text)))
        }
    }
}

fn newline(out: &mut String, level: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n(' ', level));
}

fn dump(v: &Value, level: usize, depth: usize, out: &mut String, notes: &mut Vec<PyStr>) -> Result<(), ()> {
    if matches!(v, Value::Array(_) | Value::Object(_)) && depth > MAX_DUMP_DEPTH {
        return Err(());
    }
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(d) => out.push_str(d),
        Value::Float(f) if f.is_nan() => out.push_str("NaN"),
        Value::Float(f) if f.is_infinite() => out.push_str(if *f > 0.0 { "Infinity" } else { "-Infinity" }),
        Value::Float(f) => out.push_str(&float_repr(*f)),
        Value::Str(s) => dump_str(s, out),
        Value::Array(items) if items.is_empty() => out.push_str("[]"),
        Value::Array(items) => {
            out.push('[');
            for (n, item) in items.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                newline(out, level + 1);
                if dump(item, level + 1, depth + 1, out, notes).is_err() {
                    notes.push(PyStr::from(format!("when serializing list item {n}")));
                    return Err(());
                }
            }
            newline(out, level);
            out.push(']');
        }
        Value::Object(o) if o.0.is_empty() => out.push_str("{}"),
        Value::Object(o) => {
            out.push('{');
            for (n, (k, item)) in o.0.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                newline(out, level + 1);
                dump_str(k, out);
                out.push_str(": ");
                if dump(item, level + 1, depth + 1, out, notes).is_err() {
                    notes.push(PyStr::from("when serializing dict item ").plus(&k.repr_py()));
                    return Err(());
                }
            }
            newline(out, level);
            out.push('}');
        }
    }
    Ok(())
}

fn dump_str(s: &PyStr, out: &mut String) {
    out.push('"');
    for &ch in &s.0 {
        match ch {
            0x22 => out.push_str("\\\""),
            0x5c => out.push_str("\\\\"),
            0x0a => out.push_str("\\n"),
            0x0d => out.push_str("\\r"),
            0x09 => out.push_str("\\t"),
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            0x20..=0x7e => out.push(char::from_u32(ch).unwrap()),
            0x10000.. => {
                let v = ch - 0x10000;
                out.push_str(&format!("\\u{:04x}\\u{:04x}", 0xd800 + (v >> 10), 0xdc00 + (v & 0x3ff)));
            }
            _ => out.push_str(&format!("\\u{ch:04x}")),
        }
    }
    out.push('"');
}

/// repr() of a finite float: the shortest digits that read back the same,
/// fixed point while the exponent is in -4..16, else d.ddde+XX.
pub fn float_repr(f: f64) -> String {
    let sci = format!("{:e}", f.abs());
    let (mant, exp) = sci.split_once('e').unwrap();
    let digits: String = mant.chars().filter(|ch| *ch != '.').collect();
    let exp: i32 = exp.parse().unwrap();
    let decpt = exp + 1;
    let n = digits.len() as i32;
    let body = if decpt > -4 && decpt <= 16 {
        if decpt <= 0 {
            format!("0.{}{}", "0".repeat((-decpt) as usize), digits)
        } else if decpt >= n {
            format!("{}{}.0", digits, "0".repeat((decpt - n) as usize))
        } else {
            format!("{}.{}", &digits[..decpt as usize], &digits[decpt as usize..])
        }
    } else {
        let e = decpt - 1;
        let m = if n > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits.clone() };
        format!("{}e{}{:02}", m, if e < 0 { '-' } else { '+' }, e.abs())
    };
    if f.is_sign_negative() {
        format!("-{body}")
    } else {
        body
    }
}

// ---------------------------------------------------------------------------
// What the original did with the values
// ---------------------------------------------------------------------------

/// type(v).__name__
pub fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Int(_) => "int",
        Value::Float(_) => "float",
        Value::Str(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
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
        Value::Object(o) => !o.0.is_empty(),
    }
}

/// repr(v)
pub fn repr(v: &Value) -> PyStr {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Int(d) => PyStr::from(d.as_str()),
        Value::Float(f) if f.is_nan() => "nan".into(),
        Value::Float(f) if f.is_infinite() => if *f > 0.0 { "inf" } else { "-inf" }.into(),
        Value::Float(f) => PyStr::from(float_repr(*f)),
        Value::Str(s) => s.repr_py(),
        Value::Array(items) => list_repr(items),
        Value::Object(o) => {
            let mut s = PyStr::from("{");
            for (n, (k, item)) in o.0.iter().enumerate() {
                if n > 0 {
                    s = s.plus_str(", ");
                }
                s = s.plus(&k.repr_py()).plus_str(": ").plus(&repr(item));
            }
            s.plus_str("}")
        }
    }
}

/// repr() of a list.
pub fn list_repr(items: &[Value]) -> PyStr {
    let mut s = PyStr::from("[");
    for (n, item) in items.iter().enumerate() {
        if n > 0 {
            s = s.plus_str(", ");
        }
        s = s.plus(&repr(item));
    }
    s.plus_str("]")
}

/// str(v), as an f-string puts it in.
pub fn str_of(v: &Value) -> PyStr {
    match v {
        Value::Str(s) => s.clone(),
        _ => repr(v),
    }
}

/// v[key] for a str key (p["type"]).
pub fn item<'a>(v: &'a Value, key: &str) -> Result<&'a Value, Exc> {
    match v {
        Value::Object(o) => o.get(key).ok_or_else(|| Exc::new("KeyError", PyStr::from(key).repr())),
        Value::Array(_) => Err(Exc::new("TypeError", "list indices must be integers or slices, not str")),
        Value::Str(_) => Err(Exc::new("TypeError", "string indices must be integers, not 'str'")),
        other => Err(Exc::new("TypeError", format!("'{}' object is not subscriptable", type_name(other)))),
    }
}

/// v[0]
pub fn first(v: &Value) -> Result<Value, Exc> {
    match v {
        Value::Array(items) => items.first().cloned().ok_or_else(|| Exc::new("IndexError", "list index out of range")),
        Value::Str(s) => s
            .0
            .first()
            .map(|&c| Value::Str(PyStr(vec![c])))
            .ok_or_else(|| Exc::new("IndexError", "string index out of range")),
        // a dict's keys are str: 0 is never one of them
        Value::Object(_) => Err(Exc::new("KeyError", "0")),
        other => Err(Exc::new("TypeError", format!("'{}' object is not subscriptable", type_name(other)))),
    }
}

/// v.get(key)
pub fn get<'a>(v: &'a Value, key: &str) -> Result<Option<&'a Value>, Exc> {
    match v {
        Value::Object(o) => Ok(o.get(key)),
        other => Err(Exc::new("AttributeError", format!("'{}' object has no attribute 'get'", type_name(other)))),
    }
}

/// `for x in v`: a list's items, a dict's keys, a str's characters.
pub fn iterate(v: &Value) -> Result<Vec<Value>, Exc> {
    match v {
        Value::Array(items) => Ok(items.clone()),
        Value::Object(o) => Ok(o.0.iter().map(|(k, _)| Value::Str(k.clone())).collect()),
        Value::Str(s) => Ok(s.0.iter().map(|&c| Value::Str(PyStr(vec![c]))).collect()),
        other => Err(Exc::new("TypeError", format!("'{}' object is not iterable", type_name(other)))),
    }
}

/// v.strip() for a value that must be a str.
pub fn strip(v: &Value) -> Result<PyStr, Exc> {
    match v {
        Value::Str(s) => Ok(s.strip()),
        other => Err(Exc::new("AttributeError", format!("'{}' object has no attribute 'strip'", type_name(other)))),
    }
}

/// int(v), as its decimal digits.
pub fn int(v: &Value) -> Result<String, Exc> {
    match v {
        Value::Int(d) => Ok(d.clone()),
        Value::Bool(b) => Ok(if *b { "1" } else { "0" }.into()),
        Value::Float(f) if f.is_nan() => Err(Exc::new("ValueError", "cannot convert float NaN to integer")),
        Value::Float(f) if f.is_infinite() => Err(Exc::new("OverflowError", "cannot convert float infinity to integer")),
        Value::Float(f) => Ok(float_to_int(*f)),
        Value::Str(s) => int_from_str(s),
        other => Err(Exc::new(
            "TypeError",
            format!("int() argument must be a string, a bytes-like object or a real number, not '{}'", type_name(other)),
        )),
    }
}

/// int(float): truncated toward zero, every digit exact.
fn float_to_int(f: f64) -> String {
    let t = f.trunc();
    if t.abs() < 1e18 {
        return format!("{}", t as i64);
    }
    // t = m * 2^e exactly, e > 0 here
    let bits = t.abs().to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i32 - 1075;
    let mant = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
    // base 1e9 limbs, least significant first
    let mut limbs: Vec<u64> = vec![mant % 1_000_000_000, (mant / 1_000_000_000) % 1_000_000_000, mant / 1_000_000_000_000_000_000];
    for _ in 0..exp {
        let mut carry = 0;
        for l in limbs.iter_mut() {
            let x = *l * 2 + carry;
            *l = x % 1_000_000_000;
            carry = x / 1_000_000_000;
        }
        if carry > 0 {
            limbs.push(carry);
        }
    }
    while limbs.len() > 1 && *limbs.last().unwrap() == 0 {
        limbs.pop();
    }
    let mut s = format!("{}", limbs.last().unwrap());
    for l in limbs.iter().rev().skip(1) {
        s.push_str(&format!("{l:09}"));
    }
    if f < 0.0 {
        format!("-{s}")
    } else {
        s
    }
}

/// int(str) in base 10: digits of any script, Python's whitespace around,
/// a sign, single underscores between digits.
pub fn int_from_str(s: &PyStr) -> Result<String, Exc> {
    // Python words it with %.200R: the repr cut to its first 200 characters
    let invalid = || {
        let shown: String = s.repr().chars().take(200).collect();
        Exc::new("ValueError", format!("invalid literal for int() with base 10: {shown}"))
    };
    // what Python hands its parser: other scripts' digits as ASCII ones,
    // its whitespace as spaces, anything else non-ASCII as a bad character
    let ascii: Vec<u8> = s
        .0
        .iter()
        .map(|&ch| {
            if ch < 0x80 {
                ch as u8
            } else if unicode::is_space(ch) {
                b' '
            } else if let Some(d) = unicode::decimal(ch) {
                b'0' + d as u8
            } else {
                b'?'
            }
        })
        .collect();
    let is_space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r');
    let mut i = 0;
    while i < ascii.len() && is_space(ascii[i]) {
        i += 1;
    }
    let mut neg = false;
    if i < ascii.len() && (ascii[i] == b'+' || ascii[i] == b'-') {
        neg = ascii[i] == b'-';
        i += 1;
    }
    let mut digits = String::new();
    let mut last_underscore = false;
    while i < ascii.len() {
        match ascii[i] {
            d @ b'0'..=b'9' => {
                digits.push(d as char);
                last_underscore = false;
            }
            b'_' if !digits.is_empty() && !last_underscore => last_underscore = true,
            _ => break,
        }
        i += 1;
    }
    if digits.is_empty() || last_underscore {
        return Err(invalid());
    }
    while i < ascii.len() && is_space(ascii[i]) {
        i += 1;
    }
    if i != ascii.len() {
        return Err(invalid());
    }
    if digits.len() > MAX_INT_DIGITS {
        return Err(Exc::new(
            "ValueError",
            format!(
                "Exceeds the limit ({MAX_INT_DIGITS} digits) for integer string conversion: value has {} digits; \
                 use sys.set_int_max_str_digits() to increase the limit",
                digits.len()
            ),
        ));
    }
    let trimmed = digits.trim_start_matches('0');
    let trimmed = if trimmed.is_empty() { "0" } else { trimmed };
    Ok(if neg && trimmed != "0" { format!("-{trimmed}") } else { trimmed.to_string() })
}

/// A number as Python compares numbers: an exact integer (sign, digits)
/// or a float.
enum Num<'a> {
    Int(bool, &'a str),
    Float(f64),
}

fn num(v: &Value) -> Option<Num<'_>> {
    match v {
        Value::Bool(b) => Some(Num::Int(false, if *b { "1" } else { "0" })),
        Value::Int(d) => Some(match d.strip_prefix('-') {
            Some(abs) => Num::Int(true, abs),
            None => Num::Int(false, d),
        }),
        Value::Float(f) => Some(Num::Float(*f)),
        _ => None,
    }
}

/// Two exact integers compared.
fn cmp_ints(an: bool, a: &str, bn: bool, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    let mag = a.len().cmp(&b.len()).then_with(|| a.cmp(b));
    match (an, bn) {
        (false, false) => mag,
        (true, true) => mag.reverse(),
        (true, false) => {
            if a == "0" && b == "0" {
                Equal
            } else {
                Less
            }
        }
        (false, true) => {
            if a == "0" && b == "0" {
                Equal
            } else {
                Greater
            }
        }
    }
}

/// An integer against a float, exactly (as Python does: no rounding of the
/// integer to a float). None when the float is NaN.
fn cmp_int_float(neg: bool, digits: &str, f: f64) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering::*;
    if f.is_nan() {
        return None;
    }
    if f.is_infinite() {
        return Some(if f > 0.0 { Less } else { Greater });
    }
    let t = f.trunc();
    let ti = float_to_int(t);
    let (tn, td) = match ti.strip_prefix('-') {
        Some(abs) => (true, abs),
        None => (false, ti.as_str()),
    };
    match cmp_ints(neg, digits, tn, td) {
        Equal => {
            // the integer equals the float's whole part: the fraction decides
            let frac = f - t;
            Some(if frac > 0.0 {
                Less
            } else if frac < 0.0 {
                Greater
            } else {
                Equal
            })
        }
        o => Some(o),
    }
}

/// a < b, as two numbers; None when either isn't one.
fn num_cmp(a: &Value, b: &Value) -> Option<Option<std::cmp::Ordering>> {
    let (a, b) = (num(a)?, num(b)?);
    Some(match (a, b) {
        (Num::Int(an, ad), Num::Int(bn, bd)) => Some(cmp_ints(an, ad, bn, bd)),
        (Num::Int(n, d), Num::Float(f)) => cmp_int_float(n, d, f),
        (Num::Float(f), Num::Int(n, d)) => cmp_int_float(n, d, f).map(|o| o.reverse()),
        (Num::Float(x), Num::Float(y)) => x.partial_cmp(&y),
    })
}

/// a == b
pub fn eq(a: &Value, b: &Value) -> bool {
    if let Some(o) = num_cmp(a, b) {
        return o == Some(std::cmp::Ordering::Equal);
    }
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_or_eq(p, q)),
        (Value::Object(x), Value::Object(y)) => {
            x.0.len() == y.0.len()
                && x.0.iter().all(|(k, v)| y.0.iter().find(|(k2, _)| k2 == k).is_some_and(|(_, w)| same_or_eq(v, w)))
        }
        _ => false,
    }
}

/// == as a list, tuple or dict compares its items: identity first. Every
/// NaN json.loads makes is one object (json's own NaN constant), so two of
/// them are the same item there, though NaN == NaN is False.
pub fn same_or_eq(a: &Value, b: &Value) -> bool {
    matches!((a, b), (Value::Float(x), Value::Float(y)) if x.is_nan() && y.is_nan()) || eq(a, b)
}

/// a < b, or the TypeError for two values that can't be ordered.
pub fn lt(a: &Value, b: &Value) -> Result<bool, Exc> {
    if let Some(o) = num_cmp(a, b) {
        return Ok(o == Some(std::cmp::Ordering::Less));
    }
    match (a, b) {
        (Value::Str(x), Value::Str(y)) => Ok(x < y),
        (Value::Array(x), Value::Array(y)) => {
            // the first items that differ decide; else the shorter is less
            for (p, q) in x.iter().zip(y) {
                if !same_or_eq(p, q) {
                    return lt(p, q);
                }
            }
            Ok(x.len() < y.len())
        }
        _ => Err(Exc::new(
            "TypeError",
            format!("'<' not supported between instances of '{}' and '{}'", type_name(a), type_name(b)),
        )),
    }
}

/// sorted(items, key=...) with the keys already taken, stable, comparing
/// only with < as list.sort does. Two keys that can't be ordered are the
/// TypeError it raised.
pub fn sort_by_keys<T: Clone>(items: &[T], keys: &[Value]) -> Result<Vec<T>, Exc> {
    // binary insertion, as list.sort does for short lists
    let mut order: Vec<usize> = Vec::with_capacity(items.len());
    for i in 0..items.len() {
        let (mut lo, mut hi) = (0, order.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if lt(&keys[i], &keys[order[mid]])? {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        order.insert(lo, i);
    }
    Ok(order.into_iter().map(|i| items[i].clone()).collect())
}

/// What `v % 4096` gives, as far as the original looked at it: whether it
/// is zero (`== 0`, and its truth). A str is %-formatting, not a number.
pub fn mod4096_is_zero(v: &Value) -> Result<bool, Exc> {
    match v {
        Value::Int(d) => {
            let digits = d.trim_start_matches('-');
            let r = digits.bytes().fold(0u32, |r, b| (r * 10 + (b - b'0') as u32) % 4096);
            Ok(r == 0)
        }
        Value::Bool(b) => Ok(!b),
        // Python's float % is fmod's remainder moved to the divisor's sign:
        // zero exactly when fmod's is (inf and NaN give NaN)
        Value::Float(f) => Ok(f.is_finite() && f % 4096.0 == 0.0),
        Value::Str(s) if !s.contains('%') => {
            Err(Exc::new("TypeError", "not all arguments converted during string formatting (required 0, got 1)"))
        }
        // a str with a % in it formats 4096 into itself: a str, never 0
        Value::Str(_) => Ok(false),
        other => Err(Exc::new(
            "TypeError",
            format!("unsupported operand type(s) for %: '{}' and 'int'", type_name(other)),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(t: &str) -> Value {
        loads(&PyStr::from(t)).unwrap()
    }

    fn e(t: &str) -> String {
        let x = loads(&PyStr::from(t)).unwrap_err();
        format!("{}: {}", x.class, x.text.lossy())
    }

    #[test]
    fn dumps_with_indent_one_as_python() {
        let v = p(r#"[1e16, 1e-5, {"b": 1, "a": [], "b": {}}, "é😀", -0, NaN]"#);
        assert_eq!(
            dump_indent1(&v).unwrap(),
            "[\n 1e+16,\n 1e-05,\n {\n  \"b\": {},\n  \"a\": []\n },\n \"\\u00e9\\ud83d\\ude00\",\n 0,\n NaN\n]"
        );
    }

    #[test]
    fn dump_stops_where_pythons_recursion_limit_stopped_it() {
        let nest = |n: usize| format!(r#"[1, {{"label": {}{}}}]"#, "[".repeat(n), "]".repeat(n));
        assert!(dump_indent1(&p(&nest(MAX_DUMP_DEPTH - 2))).is_ok());
        let (partial, e) = dump_indent1(&p(&nest(MAX_DUMP_DEPTH - 1))).unwrap_err();
        // everything up to the opening of the list that was one too deep
        assert!(partial.starts_with("[\n 1,\n {\n  \"label\": [\n   [\n"), "{partial}");
        assert!(partial.ends_with(&format!("[\n{}", " ".repeat(MAX_DUMP_DEPTH))));
        let text = e.line().lossy();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "RecursionError: maximum recursion depth exceeded");
        // a note from each list the too-deep one was in, then the dict and the plan
        assert_eq!(lines.len(), 1 + (MAX_DUMP_DEPTH - 2) + 2);
        assert_eq!(lines[1], "when serializing list item 0");
        assert_eq!(&lines[lines.len() - 2..], ["when serializing dict item 'label'", "when serializing list item 1"]);
    }

    #[test]
    fn refuses_as_python_words_it() {
        assert_eq!(e(""), "json.decoder.JSONDecodeError: Expecting value: line 1 column 1 (char 0)");
        assert_eq!(e("[1,]"), "json.decoder.JSONDecodeError: Illegal trailing comma before end of array: line 1 column 3 (char 2)");
        assert_eq!(e("{\"a\" 1}"), "json.decoder.JSONDecodeError: Expecting ':' delimiter: line 1 column 6 (char 5)");
        assert_eq!(e("[1]\n x"), "json.decoder.JSONDecodeError: Extra data: line 2 column 2 (char 5)");
    }

    #[test]
    fn compares_as_python() {
        assert!(eq(&p("1"), &p("1.0")));
        assert!(eq(&p("true"), &p("1")));
        assert!(!eq(&p("NaN"), &p("NaN")));
        assert!(eq(&p("[NaN]"), &p("[NaN]")));
        assert!(!eq(&p("9007199254740993"), &p("9007199254740992.0")));
        assert!(lt(&p("-5"), &p("-4.5")).unwrap());
        assert_eq!(lt(&p("1"), &p("\"a\"")).unwrap_err().text.lossy(), "'<' not supported between instances of 'int' and 'str'");
    }

    #[test]
    fn mod_4096() {
        assert!(mod4096_is_zero(&p("8192")).unwrap());
        assert!(!mod4096_is_zero(&p("-1")).unwrap());
        assert!(mod4096_is_zero(&p("4096.0")).unwrap());
        assert!(!mod4096_is_zero(&p("true")).unwrap());
        assert_eq!(mod4096_is_zero(&p("null")).unwrap_err().text.lossy(), "unsupported operand type(s) for %: 'NoneType' and 'int'");
    }
}
