//! JSON as the original's json module read and wrote it, since a client
//! sees exactly what json.dumps made: ", " and ": " between items, every
//! character outside printable ASCII as a lowercase \u escape, keys in the
//! order they came, floats as Python's repr writes them (1e+16, 1e-05),
//! integers of any length, and NaN and Infinity read and written. serde_json
//! does none of the last four, and refuses a lone surrogate that Python
//! takes, so this is its own small reader and writer.
//!
//! Also here: the Python coercions the original applied to the values it
//! got (str(), int(), truthiness, type names), which reach its output.

use crate::pystr::PyStr;
use crate::unicode;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Obj(pub Vec<(PyStr, Value)>);

impl Obj {
    pub fn new() -> Obj {
        Obj(Vec::new())
    }

    /// dict.get(key): None when it's missing.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k.is(key)).map(|(_, v)| v)
    }

    pub fn set(&mut self, key: &str, v: Value) {
        match self.0.iter_mut().find(|(k, _)| k.is(key)) {
            Some(slot) => slot.1 = v,
            None => self.0.push((PyStr::from(key), v)),
        }
    }

    /// An object from (key, value) pairs written in order.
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

/// Why a document didn't load.
#[derive(Debug, PartialEq)]
pub enum ParseError {
    /// json.loads raised a ValueError (bad JSON, or an int past 4300 digits)
    Invalid,
    /// it ran out of stack nesting arrays or objects this deep: a
    /// RecursionError in Python, which nothing in the original catches
    TooDeep(&'static str),
}

/// How deep Python 3.15's json scanner nests before its stack check fails,
/// at the 8 MiB default stack: measured, about 57,930 arrays or objects.
pub const MAX_DEPTH: usize = 57_933;

/// Python's limit on the digits of an int read from text.
const MAX_INT_DIGITS: usize = 4300;

/// json.loads of a str (its code points).
pub fn parse(text: &PyStr) -> Result<Value, ParseError> {
    let mut p = Parser { s: &text.0, i: 0 };
    p.ws();
    let v = p.value(0)?;
    p.ws();
    if p.i != p.s.len() {
        return Err(ParseError::Invalid);
    }
    Ok(v)
}

struct Parser<'a> {
    s: &'a [u32],
    i: usize,
}

const fn c(ch: char) -> u32 {
    ch as u32
}

impl Parser<'_> {
    fn peek(&self) -> Option<u32> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(0x20 | 0x09 | 0x0a | 0x0d)) {
            self.i += 1;
        }
    }

    fn lit(&mut self, word: &str) -> bool {
        let w: Vec<u32> = word.chars().map(|ch| ch as u32).collect();
        if self.s[self.i..].starts_with(&w) {
            self.i += w.len();
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, ParseError> {
        let Some(ch) = self.peek() else { return Err(ParseError::Invalid) };
        match ch {
            0x22 => {
                self.i += 1;
                self.string().map(Value::Str)
            }
            0x7b => {
                if depth + 1 >= MAX_DEPTH {
                    return Err(ParseError::TooDeep("object"));
                }
                self.i += 1;
                self.object(depth + 1)
            }
            0x5b => {
                if depth + 1 >= MAX_DEPTH {
                    return Err(ParseError::TooDeep("array"));
                }
                self.i += 1;
                self.array(depth + 1)
            }
            _ if self.lit("null") => Ok(Value::Null),
            _ if self.lit("true") => Ok(Value::Bool(true)),
            _ if self.lit("false") => Ok(Value::Bool(false)),
            _ if self.lit("NaN") => Ok(Value::Float(f64::NAN)),
            _ if self.lit("Infinity") => Ok(Value::Float(f64::INFINITY)),
            _ if self.lit("-Infinity") => Ok(Value::Float(f64::NEG_INFINITY)),
            _ => self.number(),
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.i;
        while matches!(self.peek(), Some(d) if (c('0')..=c('9')).contains(&d)) {
            self.i += 1;
        }
        self.i - start
    }

    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.i;
        if self.peek() == Some(c('-')) {
            self.i += 1;
        }
        match self.peek() {
            Some(0x30) => self.i += 1,
            Some(d) if (c('1')..=c('9')).contains(&d) => {
                self.digits();
            }
            _ => return Err(ParseError::Invalid),
        }
        let int_end = self.i;
        let mut is_float = false;
        // a '.' or 'e' not followed by digits ends the number before it,
        // and what follows is then an error wherever it stands
        if self.peek() == Some(c('.')) && matches!(self.s.get(self.i + 1), Some(d) if (c('0')..=c('9')).contains(d)) {
            self.i += 1;
            self.digits();
            is_float = true;
        }
        if matches!(self.peek(), Some(0x65 | 0x45)) {
            let save = self.i;
            self.i += 1;
            if matches!(self.peek(), Some(0x2b | 0x2d)) {
                self.i += 1;
            }
            if self.digits() == 0 {
                self.i = save;
            } else {
                is_float = true;
            }
        }
        let text: String = self.s[start..self.i].iter().map(|&d| d as u8 as char).collect();
        if is_float {
            return Ok(Value::Float(text.parse().map_err(|_| ParseError::Invalid)?));
        }
        let neg = text.starts_with('-');
        let digits = &text[usize::from(neg)..];
        if int_end - start - usize::from(neg) > MAX_INT_DIGITS {
            return Err(ParseError::Invalid);
        }
        Ok(Value::Int(if neg && digits != "0" { text } else { digits.to_string() }))
    }

    fn hex4(&mut self) -> Result<u32, ParseError> {
        let mut v = 0;
        for _ in 0..4 {
            let d = self.peek().and_then(char::from_u32).and_then(|ch| ch.to_digit(16)).ok_or(ParseError::Invalid)?;
            v = v * 16 + d;
            self.i += 1;
        }
        Ok(v)
    }

    fn string(&mut self) -> Result<PyStr, ParseError> {
        let mut out = Vec::new();
        loop {
            let ch = self.peek().ok_or(ParseError::Invalid)?;
            self.i += 1;
            match ch {
                0x22 => return Ok(PyStr(out)),
                0x5c => {
                    let e = self.peek().ok_or(ParseError::Invalid)?;
                    self.i += 1;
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
                            let mut u = self.hex4()?;
                            // a high surrogate escape and a low one right after are one character
                            if (0xd800..=0xdbff).contains(&u)
                                && self.i + 6 < self.s.len()
                                && self.s[self.i] == c('\\')
                                && self.s[self.i + 1] == c('u')
                            {
                                let save = self.i;
                                self.i += 2;
                                let lo = self.hex4()?;
                                if (0xdc00..=0xdfff).contains(&lo) {
                                    u = 0x10000 + ((u - 0xd800) << 10) + (lo - 0xdc00);
                                } else {
                                    self.i = save;
                                }
                            }
                            u
                        }
                        _ => return Err(ParseError::Invalid),
                    };
                    out.push(ch);
                }
                _ if ch < 0x20 => return Err(ParseError::Invalid),
                _ => out.push(ch),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, ParseError> {
        let mut items = Vec::new();
        self.ws();
        if self.peek() == Some(c(']')) {
            self.i += 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.ws();
            items.push(self.value(depth)?);
            self.ws();
            match self.peek() {
                Some(0x5d) => {
                    self.i += 1;
                    return Ok(Value::Array(items));
                }
                Some(0x2c) => self.i += 1,
                _ => return Err(ParseError::Invalid),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, ParseError> {
        let mut obj = Obj::new();
        let mut index: HashMap<PyStr, usize> = HashMap::new();
        self.ws();
        if self.peek() == Some(c('}')) {
            self.i += 1;
            return Ok(Value::Object(obj));
        }
        loop {
            self.ws();
            if self.peek() != Some(c('"')) {
                return Err(ParseError::Invalid);
            }
            self.i += 1;
            let key = self.string()?;
            self.ws();
            if self.peek() != Some(c(':')) {
                return Err(ParseError::Invalid);
            }
            self.i += 1;
            self.ws();
            let v = self.value(depth)?;
            // a repeated key: the last value, in the first one's place
            match index.get(&key) {
                Some(&at) => obj.0[at].1 = v,
                None => {
                    index.insert(key.clone(), obj.0.len());
                    obj.0.push((key, v));
                }
            }
            self.ws();
            match self.peek() {
                Some(0x7d) => {
                    self.i += 1;
                    return Ok(Value::Object(obj));
                }
                Some(0x2c) => self.i += 1,
                _ => return Err(ParseError::Invalid),
            }
        }
    }
}

/// json.dumps(v): ASCII, ", " and ": ".
pub fn dumps(v: &Value) -> String {
    let mut out = String::new();
    dump(v, &mut out);
    out
}

fn dump(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(d) => out.push_str(d),
        Value::Float(f) if f.is_nan() => out.push_str("NaN"),
        Value::Float(f) if f.is_infinite() => out.push_str(if *f > 0.0 { "Infinity" } else { "-Infinity" }),
        Value::Float(f) => out.push_str(&float_repr(*f)),
        Value::Str(s) => dump_str(s, out),
        Value::Array(items) => {
            out.push('[');
            for (n, item) in items.iter().enumerate() {
                if n > 0 {
                    out.push_str(", ");
                }
                dump(item, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (n, (k, item)) in o.0.iter().enumerate() {
                if n > 0 {
                    out.push_str(", ");
                }
                dump_str(k, out);
                out.push_str(": ");
                dump(item, out);
            }
            out.push('}');
        }
    }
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

/// `x or default` for a value that may be missing.
pub fn or<'a>(v: Option<&'a Value>, default: &'a Value) -> &'a Value {
    match v {
        Some(v) if truthy(v) => v,
        _ => default,
    }
}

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

/// repr(v)
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Int(d) => d.clone(),
        Value::Float(f) if f.is_nan() => "nan".into(),
        Value::Float(f) if f.is_infinite() => if *f > 0.0 { "inf".into() } else { "-inf".into() },
        Value::Float(f) => float_repr(*f),
        Value::Str(s) => s.repr(),
        Value::Array(items) => format!("[{}]", items.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.0.iter().map(|(k, v)| format!("{}: {}", k.repr(), py_repr(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// str(v)
pub fn py_str(v: &Value) -> PyStr {
    match v {
        Value::Str(s) => s.clone(),
        _ => PyStr::from(py_repr(v)),
    }
}

/// int(v), as its decimal digits, or the message of what Python raised.
pub fn py_int(v: &Value) -> Result<String, PyStr> {
    match v {
        Value::Int(d) => Ok(d.clone()),
        Value::Bool(b) => Ok(if *b { "1" } else { "0" }.into()),
        Value::Float(f) if f.is_nan() => Err("cannot convert float NaN to integer".into()),
        Value::Float(f) if f.is_infinite() => Err("cannot convert float infinity to integer".into()),
        Value::Float(f) => Ok(float_to_int(*f)),
        Value::Str(s) => int_from_str(s),
        other => Err(PyStr::from(format!(
            "int() argument must be a string, a bytes-like object or a real number, not '{}'",
            type_name(other)
        ))),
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
fn int_from_str(s: &PyStr) -> Result<String, PyStr> {
    // Python words it with %.200R: the repr cut to its first 200 characters
    let invalid = || {
        let shown: String = s.repr().chars().take(200).collect();
        PyStr::from(format!("invalid literal for int() with base 10: {shown}"))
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
        return Err(PyStr::from(format!(
            "Exceeds the limit ({MAX_INT_DIGITS} digits) for integer string conversion: value has {} digits; \
             use sys.set_int_max_str_digits() to increase the limit",
            digits.len()
        )));
    }
    let trimmed = digits.trim_start_matches('0');
    let trimmed = if trimmed.is_empty() { "0" } else { trimmed };
    Ok(if neg && trimmed != "0" { format!("-{trimmed}") } else { trimmed.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(t: &str) -> Value {
        parse(&PyStr::from(t)).unwrap()
    }

    #[test]
    fn dumps_as_python() {
        let v = p(r#"[1e16, 1e-5, 1.5, -0.0, 1e400, NaN, 123456789012345678901234567890, "\u007f\u00e9\ud83d\ude00\ud800", {"b": 1, "a": [], "b": 2}]"#);
        assert_eq!(
            dumps(&v),
            r#"[1e+16, 1e-05, 1.5, -0.0, Infinity, NaN, 123456789012345678901234567890, "\u007f\u00e9\ud83d\ude00\ud800", {"b": 2, "a": []}]"#
        );
        assert_eq!(dumps(&p("-0")), "0");
        assert_eq!(dumps(&p("100.0")), "100.0");
        assert_eq!(dumps(&p("1e15")), "1000000000000000.0");
        assert_eq!(dumps(&p("0.0001")), "0.0001");
    }

    #[test]
    fn what_python_refuses() {
        for bad in ["", "01", "1.", "[1,]", "{\"a\" 1}", "\"\t\"", "[1] x", "'a'", "\"\\x\"", "-", "1e"] {
            assert_eq!(parse(&PyStr::from(bad)), Err(ParseError::Invalid), "{bad}");
        }
        assert_eq!(parse(&PyStr::from("1".repeat(4301).as_str())), Err(ParseError::Invalid));
        assert!(parse(&PyStr::from("1".repeat(4300).as_str())).is_ok());
    }

    #[test]
    fn int_as_python() {
        assert_eq!(py_int(&s(" 12 ")).unwrap(), "12");
        assert_eq!(py_int(&s("1_000")).unwrap(), "1000");
        assert_eq!(py_int(&s("\u{0661}\u{0662}")).unwrap(), "12");
        assert_eq!(py_int(&s("1__0")).unwrap_err().lossy(), "invalid literal for int() with base 10: '1__0'");
        // the bad value's repr is cut to 200 characters (not bytes), no closing quote
        let cut = |v: &str| py_int(&s(v)).unwrap_err().lossy();
        assert_eq!(cut(&"x".repeat(300)), format!("invalid literal for int() with base 10: '{}", "x".repeat(199)));
        assert_eq!(cut(&"x".repeat(198)), format!("invalid literal for int() with base 10: '{}'", "x".repeat(198)));
        assert_eq!(cut(&("'".repeat(250) + "\"")), format!("invalid literal for int() with base 10: '{}", "\\'".repeat(99) + "\\"));
        assert_eq!(cut(&"\u{e9}".repeat(300)), format!("invalid literal for int() with base 10: '{}", "\u{e9}".repeat(199)));
        assert_eq!(py_int(&Value::Float(2.7)).unwrap(), "2");
        assert_eq!(py_int(&Value::Float(-0.5)).unwrap(), "0");
        assert_eq!(
            py_int(&Value::Float(1e300)).unwrap(),
            "1000000000000000052504760255204420248704468581108159154915854115511802457988908195786371375080447864043704443832883878176942523235360430575644792184786706982848387200926575803737830233794788090059368953234970799945081119038967640880074652742780142494579258788820056842838115669472196386865459400540160"
        );
        assert_eq!(py_int(&Value::Array(vec![])).unwrap_err().lossy(),
                   "int() argument must be a string, a bytes-like object or a real number, not 'list'");
    }
}
