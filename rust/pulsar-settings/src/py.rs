//! What the original's results depend on in Python itself: a JSON value's
//! truth, its str() in an f-string, dict.get on something that may not be a
//! dict, int() of what a field holds, str.strip()/splitlines()/lower() and
//! slicing by code points. Where Python raised (an AttributeError for .get
//! on a list, a TypeError for int - str), the original's handler stopped
//! there with a traceback; here that is an Err(Raised) carrying the
//! traceback's last line, and the GTK layer stops the handler at the same
//! point and prints it.

use pulsar_theme::json::{self, Value};
use pulsar_theme::num;
use pulsar_theme::pystr::PyStr;
use pulsar_theme::{exc, text};

/// An exception the original let out of a handler: its traceback's last line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raised(pub String);

impl Raised {
    pub fn new(class: &str, msg: &str) -> Raised {
        Raised(format!("{class}: {msg}"))
    }
}

pub type R<T> = Result<T, Raised>;

/// type(v).__name__
pub fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// bool(v)
pub fn truthy(v: Option<&Value>) -> bool {
    v.is_some_and(json::truthy)
}

/// v == "text"
pub fn eq_str(v: Option<&Value>, s: &str) -> bool {
    matches!(v, Some(Value::String(x)) if x == s)
}

/// v.get(key) on whatever v is: a dict's value (None when it has no such
/// key), or the AttributeError anything else raises.
pub fn get<'a>(v: &'a Value, key: &str) -> R<Option<&'a Value>> {
    match v {
        Value::Object(o) => Ok(o.get(key)),
        other => Err(Raised::new("AttributeError", &format!("'{}' object has no attribute 'get'", type_name(other)))),
    }
}

/// d[key]: the KeyError when it isn't there
pub fn index<'a>(v: &'a Value, key: &str) -> R<&'a Value> {
    match get(v, key)? {
        Some(x) => Ok(x),
        None => Err(Raised::new("KeyError", &PyStr::from(key).repr())),
    }
}

/// Whether hash(v) works: lists and dicts are unhashable, so a dict.get
/// with one raises.
pub fn hashable(v: Option<&Value>) -> R<()> {
    match v {
        Some(x @ (Value::Array(_) | Value::Object(_))) => {
            Err(Raised::new("TypeError", &format!("cannot use '{}' as a dict key (unhashable type: '{}')", type_name(x), type_name(x))))
        }
        _ => Ok(()),
    }
}

/// str(v), as an f-string writes it
pub fn str_of(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "None".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => repr(other),
    }
}

/// repr(v)
pub fn repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => num::repr(f),
            _ => n.to_string(),
        },
        Value::String(s) => PyStr::from(s.as_str()).repr(),
        Value::Array(a) => format!("[{}]", a.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter().map(|(k, v)| format!("{}: {}", PyStr::from(k.as_str()).repr(), repr(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// What set_subtitle(v) and a widget's title take: a str, or PyGObject's TypeError
pub fn as_text(v: &Value) -> R<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        other => Err(not_a_string(other)),
    }
}

/// PyGObject's TypeError for a str argument or property given something else
pub fn not_a_string(v: &Value) -> Raised {
    Raised::new("TypeError", &format!("Must be string, not {}", type_name(v)))
}

/// A number as Python holds it after int(): within i128, which every
/// timestamp, token count and duration here fits in.
pub type Int = i128;

/// int() of a str, as Python reads one: surrounding whitespace, a sign,
/// digits of any script, single underscores between digits.
pub fn int_of_str(s: &PyStr) -> R<Int> {
    let bad = || Raised::new("ValueError", &format!("invalid literal for int() with base 10: {}", s.repr()));
    let v = &s.0;
    let start = v.iter().position(|&c| !char::from_u32(c).is_some_and(char::is_whitespace)).unwrap_or(v.len());
    let end = v.iter().rposition(|&c| !char::from_u32(c).is_some_and(char::is_whitespace)).map_or(start, |i| i + 1);
    let mut t = &v[start..end];
    let mut neg = false;
    if let Some(&c) = t.first() {
        if c == '+' as u32 || c == '-' as u32 {
            neg = c == '-' as u32;
            t = &t[1..];
        }
    }
    if t.is_empty() {
        return Err(bad());
    }
    let mut n: Int = 0;
    let mut prev_digit = false;
    for (i, &c) in t.iter().enumerate() {
        if c == '_' as u32 {
            // only between two digits
            if !prev_digit || i + 1 == t.len() {
                return Err(bad());
            }
            prev_digit = false;
            continue;
        }
        let d = char::from_u32(c).and_then(|c| c.to_digit(10)).ok_or_else(bad)?;
        n = n
            .checked_mul(10)
            .and_then(|n| n.checked_add(d as Int))
            .ok_or_else(|| Raised::new("OverflowError", "int too large for this port"))?;
        prev_digit = true;
    }
    Ok(if neg { -n } else { n })
}

/// int(v) for a JSON value: Err is what int() raised
pub fn int_of(v: Option<&Value>) -> R<Int> {
    match v {
        None | Some(Value::Null) => {
            Err(Raised::new("TypeError", "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'"))
        }
        Some(Value::Bool(b)) => Ok(*b as Int),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(i) => Ok(i as Int),
            None => float_to_int(n.as_f64().unwrap_or(f64::NAN)),
        },
        Some(Value::String(s)) => int_of_str(&PyStr::from(s.as_str())),
        Some(other) => Err(Raised::new(
            "TypeError",
            &format!("int() argument must be a string, a bytes-like object or a real number, not '{}'", type_name(other)),
        )),
    }
}

/// int(f): toward zero; inf and nan raise
pub fn float_to_int(f: f64) -> R<Int> {
    if f.is_nan() {
        return Err(Raised::new("ValueError", "cannot convert float NaN to integer"));
    }
    if f.is_infinite() {
        return Err(Raised::new("OverflowError", "cannot convert float infinity to integer"));
    }
    let t = f.trunc();
    if t.abs() >= 1.7e38 {
        return Err(Raised::new("OverflowError", "int too large for this port"));
    }
    Ok(t as Int)
}

/// A number from JSON for arithmetic: an int (bool counts) or a float.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    I(Int),
    F(f64),
}

/// `now - v` where now is an int: Err is the TypeError for a non-number
pub fn int_minus(now: Int, v: Option<&Value>) -> R<Num> {
    match v {
        Some(Value::Bool(b)) => Ok(Num::I(now - *b as Int)),
        Some(Value::Number(n)) => Ok(match n.as_i64() {
            Some(i) => Num::I(now - i as Int),
            None => Num::F(now as f64 - n.as_f64().unwrap_or(f64::NAN)),
        }),
        other => Err(Raised::new(
            "TypeError",
            &format!("unsupported operand type(s) for -: 'int' and '{}'", other.map_or("NoneType", type_name)),
        )),
    }
}

/// int(n) of an int or float
pub fn num_to_int(n: Num) -> R<Int> {
    match n {
        Num::I(i) => Ok(i),
        Num::F(f) => float_to_int(f),
    }
}

/// `v > 0` for the snapshots count: Err is the TypeError for a non-number
pub fn gt_zero(v: &Value) -> R<bool> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => Ok(n.as_f64().is_some_and(|f| f > 0.0)),
        other => Err(Raised::new("TypeError", &format!("'>' not supported between instances of '{}' and 'int'", type_name(other)))),
    }
}

/// json.loads(text), its ValueError as None, as the original's parse();
/// the RecursionError it doesn't catch is the Err
pub fn loads(text: &str) -> R<Option<Value>> {
    exc::install_hook();
    match exc::catch(|| json::loads(text)) {
        Ok(Ok(v)) => Ok(Some(v)),
        Ok(Err(_)) => Ok(None),
        Err(e) => Err(Raised(e.line())),
    }
}

/// str.strip()
pub fn strip(s: &str) -> &str {
    text::py_strip(s)
}

/// s.splitlines()[-1] of a non-empty stripped s
pub fn last_line(s: &str) -> String {
    let v: Vec<u32> = s.chars().map(|c| c as u32).collect();
    let lines = text::splitlines(&v);
    lines.last().map(|l| l.iter().filter_map(|&c| char::from_u32(c)).collect()).unwrap_or_default()
}

/// s[-n:], by code points
pub fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// s[:n], by code points
pub fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(s: &str) -> Value {
        loads(s).unwrap().unwrap()
    }

    #[test]
    fn int_reads_as_python_does() {
        assert_eq!(int_of_str(&PyStr::from(" 1_000 ")), Ok(1000));
        assert_eq!(int_of_str(&PyStr::from("-12")), Ok(-12));
        assert!(int_of_str(&PyStr::from("\u{0661}\u{0662}")).is_err());
        assert!(int_of_str(&PyStr::from("1__0")).is_err());
        assert!(int_of_str(&PyStr::from("_1")).is_err());
        assert!(int_of_str(&PyStr::from("1.5")).is_err());
        assert_eq!(int_of(Some(&l("2.9"))), Ok(2));
        assert_eq!(int_of(Some(&l("-2.9"))), Ok(-2));
        assert_eq!(int_of(Some(&l("true"))), Ok(1));
    }

    #[test]
    fn str_and_repr_are_pythons() {
        assert_eq!(str_of(Some(&l("null"))), "None");
        assert_eq!(str_of(Some(&l("44"))), "44");
        assert_eq!(str_of(Some(&l("44.0"))), "44.0");
        assert_eq!(str_of(Some(&l("1e22"))), "1e22");
        assert_eq!(str_of(Some(&l("[\"a\", true, null]"))), "['a', True, None]");
        assert_eq!(str_of(Some(&l("{\"a\": 1}"))), "{'a': 1}");
        assert_eq!(str_of(Some(&l("\"x\""))), "x");
    }

    #[test]
    fn get_on_a_non_dict_is_the_attribute_error() {
        assert_eq!(get(&l("[1]"), "a").unwrap_err().0, "AttributeError: 'list' object has no attribute 'get'");
        assert_eq!(index(&l("{}"), "name").unwrap_err().0, "KeyError: 'name'");
    }

    #[test]
    fn strip_and_lines_take_pythons_whitespace() {
        assert_eq!(strip("\t a \u{a0}\n"), "a");
        assert_eq!(last_line("a\nb\x1ec"), "c");
        assert_eq!(tail("abcdef", 2), "ef");
        assert_eq!(head("abcdef", 2), "ab");
    }
}
