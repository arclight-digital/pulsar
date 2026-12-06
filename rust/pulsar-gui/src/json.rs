//! JSON is serde_json's (its maps keep their keys in the order set). Here:
//! a field read as a string, and a field set.

pub use serde_json::{from_str, json, Map, Value};

/// A JSON object.
pub type Dict = Map<String, Value>;

/// A value's fields by name.
pub trait J {
    /// v[k] as a str, when it is one
    fn get_str(&self, k: &str) -> Option<&str>;
    /// v[k] as a non-empty str
    fn get_str_t(&self, k: &str) -> Option<&str>;
    /// v[k] = value, when v is an object
    fn set(&mut self, k: &str, v: Value);
}

impl J for Value {
    fn get_str(&self, k: &str) -> Option<&str> {
        self.get(k).and_then(Value::as_str)
    }
    fn get_str_t(&self, k: &str) -> Option<&str> {
        self.get_str(k).filter(|s| !s.is_empty())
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
}

impl D for Dict {
    fn set(&mut self, k: &str, v: Value) {
        self.insert(k.to_string(), v);
    }
    fn contains(&self, k: &str) -> bool {
        self.contains_key(k)
    }
}
