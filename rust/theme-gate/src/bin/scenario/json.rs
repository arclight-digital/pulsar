//! JSON is serde_json's, its objects keeping their keys in the order they
//! were set (preserve_order), so a report reads top to bottom as it was
//! made. Here: the few ways the scenarios ask a value for what it holds.

pub use serde_json::Value as Json;

pub trait J {
    /// v[k] when it counts as set (is_truthy)
    fn truthy(&self, k: &str) -> Option<&Json>;
    /// Whether a value counts as set: not null, false, 0, "" or empty.
    fn is_truthy(&self) -> bool;
    /// A number, a bool counted as 0 or 1.
    fn num(&self) -> Option<f64>;
    /// The i-th item of a list; null when there is none.
    fn at(&self, i: usize) -> &Json;
    /// How many items a list or an object holds; 0 for anything else.
    fn len(&self) -> usize;
    /// v[k] = value, when v is an object
    fn set(&mut self, k: &str, v: Json);
    /// A value as text to show: a string as it is, anything else as JSON.
    fn show(&self) -> String;
}

impl J for Json {
    fn truthy(&self, k: &str) -> Option<&Json> {
        self.get(k).filter(|v| v.is_truthy())
    }
    fn is_truthy(&self) -> bool {
        match self {
            Json::Null => false,
            Json::Bool(b) => *b,
            Json::Number(n) => n.as_f64() != Some(0.0),
            Json::String(s) => !s.is_empty(),
            Json::Array(l) => !l.is_empty(),
            Json::Object(o) => !o.is_empty(),
        }
    }
    fn num(&self) -> Option<f64> {
        self.as_bool().map(|b| f64::from(u8::from(b))).or_else(|| self.as_f64())
    }
    fn at(&self, i: usize) -> &Json {
        self.get(i).unwrap_or(&Json::Null)
    }
    fn len(&self) -> usize {
        match self {
            Json::Array(l) => l.len(),
            Json::Object(o) => o.len(),
            _ => 0,
        }
    }
    fn set(&mut self, k: &str, v: Json) {
        if let Json::Object(o) = self {
            o.insert(k.to_string(), v);
        }
    }
    fn show(&self) -> String {
        match self {
            Json::String(s) => s.clone(),
            v => v.to_string(),
        }
    }
}

/// An object from pairs, in their order.
pub fn obj(pairs: Vec<(String, Json)>) -> Json {
    Json::Object(pairs.into_iter().collect())
}

pub fn strs<S: AsRef<str>>(items: &[S]) -> Json {
    Json::Array(items.iter().map(|s| Json::from(s.as_ref())).collect())
}

/// A measured number. JSON has no NaN or infinity and serde_json would
/// write null for one, which a reader takes for "not measured": such a
/// number goes in as its name ("NaN", "inf"), which no reader takes for a
/// number.
pub fn float(f: f64) -> Json {
    if f.is_finite() {
        Json::from(f)
    } else {
        Json::from(f.to_string())
    }
}

/// A report's text: indented by `indent` spaces a level.
pub fn dump(v: &Json, indent: usize) -> String {
    let pad = " ".repeat(indent);
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, serde_json::ser::PrettyFormatter::with_indent(pad.as_bytes()));
    serde::Serialize::serialize(v, &mut ser).expect("a Value always serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// The value in `text`, or serde_json's words for why it is not JSON.
pub fn parse(text: &str) -> Result<Json, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_keeps_its_keys_in_the_order_they_were_set() {
        let mut r = obj(vec![("zeta".into(), Json::from(1)), ("alpha".into(), strs(&["a"]))]);
        r.set("mid", float(0.5));
        r.set("zeta", Json::from(2));
        assert_eq!(dump(&r, 1), "{\n \"zeta\": 2,\n \"alpha\": [\n  \"a\"\n ],\n \"mid\": 0.5\n}");
        assert_eq!(parse(&dump(&r, 2)), Ok(r));
    }

    #[test]
    fn text_that_is_not_json_is_an_error_with_its_reason() {
        for bad in ["", "{", "[1,]", "{\"a\": NaN}", "nul", "1 2"] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert!(parse("{").unwrap_err().contains("line 1"));
    }

    #[test]
    fn a_number_that_is_not_finite_is_never_written_as_null() {
        assert_eq!(float(f64::NAN), Json::from("NaN"));
        assert_eq!(float(f64::INFINITY), Json::from("inf"));
        assert_eq!(float(f64::NAN).num(), None);
        assert_eq!(float(1.5).num(), Some(1.5));
    }

    #[test]
    fn what_counts_as_set_and_as_a_number() {
        let v = parse(r#"{"z": 0, "f": 0.0, "e": "", "l": [], "o": {}, "n": null, "no": false, "one": 1, "t": true, "s": "x"}"#).unwrap();
        for k in ["z", "f", "e", "l", "o", "n", "no", "missing"] {
            assert!(v.truthy(k).is_none(), "{k}");
        }
        for k in ["one", "t", "s"] {
            assert!(v.truthy(k).is_some(), "{k}");
        }
        assert_eq!((v["t"].num(), v["one"].num(), v["s"].num(), v["n"].num()), (Some(1.0), Some(1.0), None, None));
        assert_eq!((v["l"].at(0), v.at(3)), (&Json::Null, &Json::Null));
        assert_eq!((v.len(), v["l"].len(), v["s"].len(), parse("[1, [2, 3]]").unwrap().len()), (10, 0, 0, 2));
        assert_eq!((v["s"].show(), v["one"].show(), v["l"].show()), ("x".to_string(), "1".to_string(), "[]".to_string()));
    }
}
