//! JSON through serde_json, with keys kept in the order they came
//! (preserve_order), and the few things the engine asks of a value.

pub use serde_json::Value;

/// An object: keys in first-insertion order; setting a key again keeps its
/// place.
pub type Obj = serde_json::Map<String, Value>;

pub trait ObjExt {
    fn set(&mut self, key: &str, v: Value);
    /// Takes a key out, the others keeping their order.
    fn pop(&mut self, key: &str) -> Option<Value>;
    fn contains(&self, key: &str) -> bool;
    fn of(pairs: Vec<(&str, Value)>) -> Obj;
}

impl ObjExt for Obj {
    fn set(&mut self, key: &str, v: Value) {
        self.insert(key.to_string(), v);
    }

    fn pop(&mut self, key: &str) -> Option<Value> {
        self.shift_remove(key)
    }

    fn contains(&self, key: &str) -> bool {
        self.contains_key(key)
    }

    fn of(pairs: Vec<(&str, Value)>) -> Obj {
        pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }
}

pub fn s(text: &str) -> Value {
    Value::String(text.to_string())
}

pub fn opt_s(text: Option<&str>) -> Value {
    text.map_or(Value::Null, s)
}

/// Whether two values are the same setting: equal, objects whatever their
/// key order, and a number equal to the same number written another way
/// (1 and 1.0).
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        _ => a == b,
    }
}

/// The value in `text`, or serde_json's own words for what is wrong with it.
pub fn loads(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

/// A value as text: on one line, or indented by `indent` spaces a level.
pub fn dumps(v: &Value, indent: Option<usize>) -> String {
    let Some(n) = indent else { return v.to_string() };
    let pad = " ".repeat(n);
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, serde_json::ser::PrettyFormatter::with_indent(pad.as_bytes()));
    serde::Serialize::serialize(v, &mut ser).expect("a Value always serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// Whether a value counts as set: not null, false, 0, "" or empty.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
