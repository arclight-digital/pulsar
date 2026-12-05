//! JSON as the CLI reads and writes it, on serde_json: what the jq programs
//! the bash CLI ran did, as Rust. The conventions are jq's, because other
//! programs and people's scripts read this output and files written by
//! older images: an object keeps its keys in the order they came
//! (serde_json's preserve_order), `//` takes the other side for null and
//! false, `.k` of what has no keys is an error (None here), values order
//! by kind and then by value, and text is written as jq 1.8 writes it.

pub use serde_json::{json, Map, Value};
use std::cmp::Ordering;

/// Every value of a text, one after another as jq reads them, or None
/// where one does not parse. Bytes that are not UTF-8 read as U+FFFD.
pub fn values(b: &[u8]) -> Option<Vec<Value>> {
    let text = String::from_utf8_lossy(b);
    let mut out = Vec::new();
    for v in serde_json::Deserializer::from_str(&text).into_iter::<Value>() {
        out.push(v.ok()?);
    }
    Some(out)
}

/// The one value of a text; None where it does not parse or holds no value.
pub fn value(b: &[u8]) -> Option<Value> {
    values(b)?.into_iter().next()
}

/// `--argjson`'s reading of a text: its one value, None where there is
/// none or more than one.
pub fn only(b: &[u8]) -> Option<Value> {
    let mut v = values(b)?;
    if v.len() == 1 {
        v.pop()
    } else {
        None
    }
}

/// The values of a file (`jq PROG FILE`); None where it cannot be read or
/// does not parse.
pub fn file_values(path: &str) -> Option<Vec<Value>> {
    values(&std::fs::read(path).ok()?)
}

/// The first value of a file.
pub fn file(path: &str) -> Option<Value> {
    file_values(path)?.into_iter().next()
}

pub const NULL: Value = Value::Null;

/// `jq -e . `'s verdict on a text: it parses, holds a value, and the last
/// one is neither null nor false.
pub fn holds(b: &[u8]) -> bool {
    values(b).is_some_and(|v| v.last().is_some_and(truthy))
}

/// `holds`, of a file.
pub fn file_holds(path: &str) -> bool {
    std::fs::read(path).is_ok_and(|b| holds(&b))
}

/// What `$(jq ...)` kept of the lines jq printed: joined, the newlines at
/// the end dropped.
pub fn subst(lines: &[String]) -> String {
    lines.join("\n").trim_end_matches('\n').to_string()
}

/// `.k`: null of null and of a missing key, None (jq's error) of what has
/// no keys.
pub fn key<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    match v {
        Value::Null => Some(&NULL),
        Value::Object(o) => Some(o.get(k).unwrap_or(&NULL)),
        _ => None,
    }
}

/// `.a.b.c`
pub fn path<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut at = v;
    for k in keys {
        at = key(at, k)?;
    }
    Some(at)
}

/// `.[i]`: null of null and past the end, None of what is no array.
/// A negative index counts from the end.
pub fn at(v: &Value, i: i64) -> Option<&Value> {
    match v {
        Value::Null => Some(&NULL),
        Value::Array(a) => {
            let n = a.len() as i64;
            let i = if i < 0 { n + i } else { i };
            Some(if i < 0 { &NULL } else { a.get(i as usize).unwrap_or(&NULL) })
        }
        _ => None,
    }
}

/// `setpath(keys; to)`: objects are made where the path meets null; None
/// (jq's error) where it meets anything else that has no keys.
pub fn set_path(v: &mut Value, keys: &[&str], to: Value) -> Option<()> {
    let Some((k, rest)) = keys.split_first() else {
        *v = to;
        return Some(());
    };
    if v.is_null() {
        *v = Value::Object(Map::new());
    }
    let o = v.as_object_mut()?;
    set_path(o.entry(k.to_string()).or_insert(Value::Null), rest, to)
}

/// `delpaths([keys])`: a path that is not there is left; None (jq's
/// error) where it meets what has no keys.
pub fn del_path(v: &mut Value, keys: &[&str]) -> Option<()> {
    let Some((k, rest)) = keys.split_first() else { return Some(()) };
    match v {
        Value::Null => Some(()),
        Value::Object(o) => {
            if rest.is_empty() {
                o.shift_remove(*k);
                Some(())
            } else {
                match o.get_mut(*k) {
                    Some(inner) => del_path(inner, rest),
                    None => Some(()),
                }
            }
        }
        _ => None,
    }
}

/// A file's values, each edited and written as `jq PROG FILE` printed
/// them (two spaces a level, a newline after each); None where the file
/// does not read or parse, or the edit fails for a value.
pub fn edited<F: FnMut(&mut Value) -> Option<()>>(path: &str, mut edit: F) -> Option<String> {
    let mut out = String::new();
    for mut v in file_values(path)? {
        edit(&mut v)?;
        out.push_str(&pretty(&v));
        out.push('\n');
    }
    Some(out)
}

/// `.[]`: an array's items or an object's values; None (jq's error) of
/// anything else.
pub fn items(v: &Value) -> Option<Vec<&Value>> {
    match v {
        Value::Array(a) => Some(a.iter().collect()),
        Value::Object(o) => Some(o.values().collect()),
        _ => None,
    }
}

/// `.[]?`: nothing where `.[]` is an error.
pub fn items_opt(v: &Value) -> Vec<&Value> {
    items(v).unwrap_or_default()
}

/// `jq -r PROG` over a text: `f` gives the lines a value prints, None for
/// jq's error. The lines printed before an error stay; the status is jq's
/// (0, or 5 for an error and for text that does not parse).
pub fn each<F: FnMut(&Value) -> Option<Vec<String>>>(input: Option<Vec<Value>>, mut f: F) -> (i32, String) {
    let Some(vals) = input else { return (5, String::new()) };
    let mut out = String::new();
    for v in &vals {
        match f(v) {
            Some(lines) => {
                for l in lines {
                    out.push_str(&l);
                    out.push('\n');
                }
            }
            None => return (5, out),
        }
    }
    (0, out)
}

/// `todate` of whole seconds since 1970: 2026-12-05T04:52:45Z.
pub fn todate(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // days to a civil date (Howard Hinnant's algorithm)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// `tonumber` of a text, for the whole and decimal numbers Pulsar's
/// own files hold (a time, an exit status): None where jq had an error
/// (spaces, letters, nothing).
pub fn tonumber(s: &str) -> Option<Value> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || digits == "." || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') || digits.matches('.').count() > 1 {
        return None;
    }
    match s.strip_prefix('+').unwrap_or(s).parse::<i64>() {
        Ok(n) => Some(Value::from(n)),
        Err(_) => s.parse::<f64>().ok().map(number),
    }
}

/// `now | floor`
pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// jq's truth: all but null and false.
pub fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

/// `a // b`
pub fn alt(a: &Value, b: Value) -> Value {
    if truthy(a) {
        a.clone()
    } else {
        b
    }
}

/// `strings`: the text of a string, None of anything else.
pub fn string(v: &Value) -> Option<&str> {
    v.as_str()
}

/// `.a.b // empty | strings`, the commonest read: a path's text, None
/// where it is missing, not a string, or the path meets what has no keys.
pub fn text_at<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    path(v, keys)?.as_str()
}

fn kind(v: &Value) -> u8 {
    match v {
        Value::Null => 0,
        Value::Bool(false) => 1,
        Value::Bool(true) => 2,
        Value::Number(_) => 3,
        Value::String(_) => 4,
        Value::Array(_) => 5,
        Value::Object(_) => 6,
    }
}

/// jq's order of two values: null, false, true, numbers, strings (by code
/// point), arrays (item by item), objects (by their sorted keys, then
/// their values in that order).
pub fn cmp(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x.as_f64().unwrap_or(0.0).partial_cmp(&y.as_f64().unwrap_or(0.0)).unwrap_or(Ordering::Equal)
        }
        (Value::String(x), Value::String(y)) => x.as_bytes().cmp(y.as_bytes()),
        (Value::Array(x), Value::Array(y)) => {
            for (p, q) in x.iter().zip(y.iter()) {
                let c = cmp(p, q);
                if c != Ordering::Equal {
                    return c;
                }
            }
            x.len().cmp(&y.len())
        }
        (Value::Object(x), Value::Object(y)) => {
            let mut kx: Vec<&String> = x.keys().collect();
            let mut ky: Vec<&String> = y.keys().collect();
            kx.sort_by(|p, q| p.as_bytes().cmp(q.as_bytes()));
            ky.sort_by(|p, q| p.as_bytes().cmp(q.as_bytes()));
            let c = kx.iter().map(|k| k.as_bytes()).cmp(ky.iter().map(|k| k.as_bytes()));
            if c != Ordering::Equal {
                return c;
            }
            for k in kx {
                let c = cmp(&x[k.as_str()], &y[k.as_str()]);
                if c != Ordering::Equal {
                    return c;
                }
            }
            Ordering::Equal
        }
        _ => kind(a).cmp(&kind(b)),
    }
}

/// `sort_by(f)`: jq's sort is stable.
pub fn sort_by<F: Fn(&Value) -> Value>(items: &mut [Value], f: F) {
    let mut keyed: Vec<(Value, Value)> = items.iter().map(|v| (f(v), v.clone())).collect();
    keyed.sort_by(|a, b| cmp(&a.0, &b.0));
    for (slot, (_, v)) in items.iter_mut().zip(keyed) {
        *slot = v;
    }
}

/// A number jq computed (a sum, a count): whole where it is whole.
pub fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        Value::from(n as i64)
    } else {
        Value::from(n)
    }
}

/// jq writes DEL as \u007f, which serde_json leaves as it is; the rest of
/// their escapes agree.
struct Jq<F>(F);

impl<F: serde_json::ser::Formatter> serde_json::ser::Formatter for Jq<F> {
    fn write_string_fragment<W: ?Sized + std::io::Write>(&mut self, w: &mut W, fragment: &str) -> std::io::Result<()> {
        let mut rest = fragment;
        while let Some(i) = rest.find('\u{7f}') {
            w.write_all(rest[..i].as_bytes())?;
            w.write_all(b"\\u007f")?;
            rest = &rest[i + 1..];
        }
        w.write_all(rest.as_bytes())
    }
    fn begin_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_array(w)
    }
    fn end_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_array(w)
    }
    fn begin_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
        self.0.begin_array_value(w, first)
    }
    fn end_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_array_value(w)
    }
    fn begin_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_object(w)
    }
    fn end_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_object(w)
    }
    fn begin_object_key<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
        self.0.begin_object_key(w, first)
    }
    fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_object_value(w)
    }
    fn end_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_object_value(w)
    }
}

fn written<F: serde_json::ser::Formatter>(v: &Value, f: F) -> String {
    use serde::Serialize;
    let mut out = Vec::new();
    let mut s = serde_json::Serializer::with_formatter(&mut out, Jq(f));
    let _ = v.serialize(&mut s);
    String::from_utf8_lossy(&out).into_owned()
}

/// `jq -c`: one line, no newline at its end.
pub fn compact(v: &Value) -> String {
    written(v, serde_json::ser::CompactFormatter)
}

/// `jq .`: two spaces a level, no newline at its end.
pub fn pretty(v: &Value) -> String {
    written(v, serde_json::ser::PrettyFormatter::with_indent(b"  "))
}

/// `jq -r`: a string as it is, anything else as `-c` has it.
pub fn raw(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        _ => compact(v),
    }
}

/// `tostring`, and what "\(v)" puts in a string.
pub fn tostring(v: &Value) -> String {
    raw(v)
}

/// `@tsv` of a row: strings with tab, newline, carriage return and
/// backslash escaped, numbers and booleans as written, null empty.
pub fn tsv(row: &[Value]) -> Option<String> {
    let mut out = String::new();
    for (i, v) in row.iter().enumerate() {
        if i > 0 {
            out.push('\t');
        }
        match v {
            Value::Null => {}
            Value::Bool(_) | Value::Number(_) => out.push_str(&compact(v)),
            Value::String(s) => {
                for c in s.chars() {
                    match c {
                        '\t' => out.push_str("\\t"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\\' => out.push_str("\\\\"),
                        c => out.push(c),
                    }
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What jq 1.8.2 printed for each (2026-12-04).
    #[test]
    fn text_is_written_as_jq_writes_it() {
        let v = value(r#"{"b":[1,2.5,{"x":null}],"a":"t\tq\"\u007fé\u0001","e":[],"o":{}}"#.as_bytes()).unwrap();
        assert_eq!(compact(&v), r#"{"b":[1,2.5,{"x":null}],"a":"t\tq\"\u007fé\u0001","e":[],"o":{}}"#);
        assert_eq!(
            pretty(&v),
            "{\n  \"b\": [\n    1,\n    2.5,\n    {\n      \"x\": null\n    }\n  ],\n  \"a\": \"t\\tq\\\"\\u007fé\\u0001\",\n  \"e\": [],\n  \"o\": {}\n}"
        );
        assert_eq!(raw(&json!("a\nb")), "a\nb");
        assert_eq!(tsv(&[json!("a\tb\\"), json!(1), Value::Null, json!(true)]).unwrap(), "a\\tb\\\\\t1\t\ttrue");
    }

    #[test]
    fn values_order_as_jq_orders_them() {
        let mut v = vec![json!({"a": 1}), json!([2]), json!("b"), json!(3), json!(true), json!(false), Value::Null, json!("B"), json!([1, 9])];
        sort_by(&mut v, |x| x.clone());
        assert_eq!(compact(&Value::Array(v)), r#"[null,false,true,3,"B","b",[1,9],[2],{"a":1}]"#);
    }

    /// jq 1.8.2's answers (2026-12-04).
    #[test]
    fn paths_are_set_and_deleted_as_jq_does() {
        let set = |t: &str| {
            let mut v = value(t.as_bytes()).unwrap();
            set_path(&mut v, &["a", "b"], json!(2)).map(|_| compact(&v))
        };
        assert_eq!(set(r#"{"a":1}"#), None);
        assert_eq!(set("null").as_deref(), Some(r#"{"a":{"b":2}}"#));
        assert_eq!(set(r#"{"x":1,"a":{"q":1}}"#).as_deref(), Some(r#"{"x":1,"a":{"q":1,"b":2}}"#));
        let del = |t: &str| {
            let mut v = value(t.as_bytes()).unwrap();
            del_path(&mut v, &["a", "b"]).map(|_| compact(&v))
        };
        assert_eq!(del(r#"{"a":1}"#), None);
        assert_eq!(del(r#"{"a":null}"#).as_deref(), Some(r#"{"a":null}"#));
        assert_eq!(del(r#"{"a":{"b":1,"c":2}}"#).as_deref(), Some(r#"{"a":{"c":2}}"#));
        assert_eq!(compact(&json!(compact(&json!("a\"b\u{7f}")))), r#""\"a\\\"b\\u007f\"""#);
    }

    #[test]
    fn reading_follows_jq() {
        assert_eq!(values(b"1 2\n{\"a\":").is_none(), true);
        assert_eq!(values(b"1 2\n").unwrap().len(), 2);
        let v = json!({"a": {"b": "x"}, "n": 3});
        assert_eq!(text_at(&v, &["a", "b"]), Some("x"));
        assert_eq!(path(&v, &["a", "z", "q"]), Some(&NULL));
        assert_eq!(path(&v, &["n", "q"]), None);
        assert_eq!(alt(&json!(false), json!(7)), json!(7));
    }
}
