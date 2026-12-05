//! JSON is serde_json's (its maps keep their keys in the order set). Here:
//! the few ways the apps ask a value for what it holds.

pub use serde_json::{Map, Value};

/// A JSON object.
pub type Dict = Map<String, Value>;

/// Whether a value counts as set: not null, false, zero or empty.
pub trait J {
    fn truthy(&self) -> bool;
    /// v[k] when it counts as set
    fn get_t(&self, k: &str) -> Option<&Value>;
    /// v[k] as a str, when it is one
    fn get_str(&self, k: &str) -> Option<&str>;
    /// v[k] as a non-empty str
    fn get_str_t(&self, k: &str) -> Option<&str>;
    /// A whole number, a bool counted as 0 or 1
    fn as_int(&self) -> Option<i64>;
    /// A number as f64, a bool counted as 0 or 1
    fn as_num(&self) -> Option<f64>;
    /// v[k] = value, when v is an object
    fn set(&mut self, k: &str, v: Value);
}

impl J for Value {
    fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64() != Some(0.0),
            Value::String(s) => !s.is_empty(),
            Value::Array(l) => !l.is_empty(),
            Value::Object(d) => !d.is_empty(),
        }
    }
    fn get_t(&self, k: &str) -> Option<&Value> {
        self.get(k).filter(|v| v.truthy())
    }
    fn get_str(&self, k: &str) -> Option<&str> {
        self.get(k).and_then(Value::as_str)
    }
    fn get_str_t(&self, k: &str) -> Option<&str> {
        self.get_str(k).filter(|s| !s.is_empty())
    }
    fn as_int(&self) -> Option<i64> {
        self.as_bool().map(i64::from).or_else(|| self.as_i64())
    }
    fn as_num(&self) -> Option<f64> {
        self.as_bool().map(|b| f64::from(u8::from(b))).or_else(|| self.as_f64())
    }
    fn set(&mut self, k: &str, v: Value) {
        if let Value::Object(d) = self {
            d.insert(k.to_string(), v);
        }
    }
}

/// An object's entries set by a &str key.
pub trait D {
    fn set(&mut self, k: &str, v: Value);
    fn contains(&self, k: &str) -> bool;
    /// d[k], set to `v` first when it isn't there
    fn setdefault(&mut self, k: &str, v: Value) -> &mut Value;
}

impl D for Dict {
    fn set(&mut self, k: &str, v: Value) {
        self.insert(k.to_string(), v);
    }
    fn contains(&self, k: &str) -> bool {
        self.contains_key(k)
    }
    fn setdefault(&mut self, k: &str, v: Value) -> &mut Value {
        self.entry(k.to_string()).or_insert(v)
    }
}

/// What dict! takes as a value.
pub trait ToJ {
    fn to_j(self) -> Value;
}

macro_rules! to_j {
    ($($t:ty),*) => { $( impl ToJ for $t { fn to_j(self) -> Value { Value::from(self) } } )* };
}
to_j!(Value, &str, String, i64, i32, u64, usize, f64, bool, Vec<Value>, Dict, Option<Value>, Option<String>, Option<i64>);

impl ToJ for &Value {
    fn to_j(self) -> Value {
        self.clone()
    }
}

impl ToJ for Option<&Value> {
    fn to_j(self) -> Value {
        self.cloned().unwrap_or(Value::Null)
    }
}

impl ToJ for Option<&str> {
    fn to_j(self) -> Value {
        self.map_or(Value::Null, Value::from)
    }
}

/// An object from pairs.
#[macro_export]
macro_rules! dict {
    ($($k:expr => $v:expr),* $(,)?) => {{
        let mut d = $crate::json::Dict::new();
        $( d.insert(String::from($k), $crate::json::ToJ::to_j($v)); )*
        $crate::json::Value::Object(d)
    }};
}

/// Whether a maybe-missing value counts as set.
pub fn truthy(v: Option<&Value>) -> bool {
    v.is_some_and(J::truthy)
}

/// A whole number out of a number (toward zero), a bool or a string of
/// digits.
pub fn int_of(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) => s.trim().parse().ok(),
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)),
        other => other.as_int(),
    }
}

/// A value as text to show: a string as it is, nothing for null or
/// missing, anything else as JSON.
pub fn str_of(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

pub fn dumps(v: &Value) -> String {
    v.to_string()
}

pub fn loads(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}
