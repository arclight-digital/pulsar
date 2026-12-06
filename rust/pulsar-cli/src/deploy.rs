//! What Pulsar reads out of `rpm-ostree status --json`: the booted and the
//! staged deployment and their fields. A None means the JSON has the
//! wrong shape (a `deployments` that is no list, a deployment that has no
//! keys).

use crate::jv::{self, Value};

/// The deployments whose `flag` is true.
pub fn all<'a>(v: &'a Value, flag: &str) -> Option<Vec<&'a Value>> {
    let mut found = Vec::new();
    for d in jv::items_opt(jv::key(v, "deployments")?) {
        if jv::key(d, flag)? == &Value::Bool(true) {
            found.push(d);
        }
    }
    Some(found)
}

/// `key` of the first deployment whose `flag` is true; `or` where there
/// is no such deployment, or the key is missing, null or false.
pub fn field(v: &Value, flag: &str, key: &str, or: Value) -> Option<Value> {
    Some(match all(v, flag)?.first() {
        Some(d) => jv::alt(jv::key(d, key)?, or),
        None => or,
    })
}

/// The size of a value: a list's items, an object's keys, a text's
/// characters, a number's absolute value, 0 for null; None of a boolean.
pub fn length(v: &Value) -> Option<f64> {
    Some(match v {
        Value::Null => 0.0,
        Value::Array(a) => a.len() as f64,
        Value::Object(o) => o.len() as f64,
        Value::String(s) => s.chars().count() as f64,
        Value::Number(n) => n.as_f64()?.abs(),
        Value::Bool(_) => return None,
    })
}

/// How many packages, overrides and modules the booted deployment has
/// layered on its image.
pub fn layered(v: &Value) -> Option<Value> {
    let mut n = 0.0;
    for d in all(v, "booted")? {
        for k in [
            "requested-packages",
            "requested-local-packages",
            "requested-local-fileoverride-packages",
            "requested-base-removals",
            "requested-base-local-replacements",
            "requested-modules",
        ] {
            n += length(jv::key(d, k)?)?;
        }
    }
    Some(jv::number(n))
}

/// An image reference without its transports (ostree-unverified-registry:,
/// docker://): every leading word of lowercase letters and hyphens that
/// ends in a colon is dropped, then one `//`.
pub fn bare_ref(r: &str) -> &str {
    let mut rest = r;
    let mut any = false;
    loop {
        let n = rest.bytes().take_while(|b| b.is_ascii_lowercase() || *b == b'-').count();
        if n == 0 || rest.as_bytes().get(n) != Some(&b':') {
            break;
        }
        rest = &rest[n + 1..];
        any = true;
    }
    if !any {
        return r;
    }
    rest.strip_prefix("//").unwrap_or(rest)
}

/// The booted deployment's image reference without its transports; None
/// where it is no text.
pub fn booted_ref(v: &Value) -> Option<Value> {
    let r = field(v, "booted", "container-image-reference", Value::from(""))?;
    Some(Value::from(bare_ref(r.as_str()?)))
}

/// What `f` gives for each JSON value of the text, one a line, the
/// newlines at the end dropped, and a status: 0, or 5 where the text does
/// not parse or `f` gives None. `say`: what the text is, for the error
/// line; None says nothing.
pub fn read<F: Fn(&Value) -> Option<Value>>(js: &[u8], say: Option<&str>, f: F) -> (i32, String) {
    let (st, o) = jv::each(jv::values(js), |v| Some(vec![jv::raw(&f(v)?)]));
    if let Some(what) = say.filter(|_| st != 0) {
        eprintln!("pulsar: {what}: not read as the JSON it should be");
    }
    (st, o.trim_end_matches('\n').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected values are what jq 1.8.2 printed for the same input.
    #[test]
    fn the_deployment_fields_are_as_jq_had_them() {
        let v = jv::value(
            br#"{"deployments":[{"staged":true,"version":"45.2","container-image-reference-digest":"sha256:s"},{"booted":true,"version":"45.1","pinned":true,"container-image-reference":"ostree-unverified-registry:ghcr.io/a/b:latest","requested-packages":["a","b"],"requested-modules":[],"requested-base-removals":["c"]}]}"#,
        )
        .unwrap();
        assert_eq!(booted_ref(&v), Some(Value::from("ghcr.io/a/b:latest")));
        assert_eq!(layered(&v), Some(Value::from(3)));
        assert_eq!(field(&v, "booted", "pinned", Value::Bool(false)), Some(Value::Bool(true)));
        assert_eq!(field(&v, "staged", "container-image-reference-digest", Value::from("")), Some(Value::from("sha256:s")));
        assert_eq!(field(&v, "staged", "x", Value::from("?")), Some(Value::from("?")));
        let none = jv::value(b"{}").unwrap();
        assert_eq!(layered(&none), Some(Value::from(0)));
        assert_eq!(booted_ref(&none), Some(Value::from("")));
        assert_eq!(field(&jv::value(br#"{"deployments":[3]}"#).unwrap(), "booted", "x", Value::Null), None);
        assert_eq!(field(&jv::value(b"[]").unwrap(), "booted", "x", Value::Null), None);
        for (a, b) in [
            ("ostree-image-signed:docker://ghcr.io/a/b:latest", "ghcr.io/a/b:latest"),
            ("docker://x", "x"),
            ("//x", "//x"),
            ("ghcr.io/a/b:latest", "ghcr.io/a/b:latest"),
            ("a:b:c", "c"),
            ("a:B:c", "B:c"),
            ("localhost:5000/x", "5000/x"),
            ("", ""),
        ] {
            assert_eq!(bare_ref(a), b, "{a}");
        }
    }
}
