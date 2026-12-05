//! The JSON pulsar-release reads (skopeo, GitHub, manifest and SBOM
//! documents) and writes (the changelog), with serde_json. Its
//! preserve_order feature keeps an object's keys in the order they came (a
//! repeated key keeps its first place and its last value), and its pretty
//! printer is the two-space layout the published files have always had.
//!
//! The scripts did these reads with jq, and their callers branch on jq's
//! statuses, so those are kept: 5 for a document that is not JSON or not
//! the shape a read needs, 2 for a file that cannot be opened, and under
//! `exit` 1 for an answer of null or false and 4 for no answer. A document
//! is every value in it, one after another; a value a read fails on is
//! reported and the next one is read, and the status is the last one's.
//!
//! What serde_json would print differently from the files already
//! published is refused (status 5) and never written: a number that is not
//! a whole number it holds exactly (1.10, 1e2, -0, one past 64 bits), and a
//! string with DEL in it.

use serde_json::{json, Value};

/// Why a read failed. Its status is 5.
#[derive(Debug, PartialEq)]
pub struct Fail(pub String);

static NULL: Value = Value::Null;

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Anything but null and false.
pub fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

/// `v[k]`: null for null and for an object without the key; anything else
/// has no keys.
pub fn field<'a>(v: &'a Value, k: &str) -> Result<&'a Value, Fail> {
    match v {
        Value::Null => Ok(&NULL),
        Value::Object(m) => Ok(m.get(k).unwrap_or(&NULL)),
        _ => Err(Fail(format!("\"{k}\" asked of {}", kind(v)))),
    }
}

/// The items of a list, or the values of an object.
pub fn items(v: &Value) -> Result<Vec<&Value>, Fail> {
    match v {
        Value::Array(a) => Ok(a.iter().collect()),
        Value::Object(m) => Ok(m.values().collect()),
        _ => Err(Fail(format!("{} has no items", kind(v)))),
    }
}

/// How many items a list or object has, or characters a string; 0 for null.
pub fn length(v: &Value) -> Result<usize, Fail> {
    match v {
        Value::Null => Ok(0),
        Value::Array(a) => Ok(a.len()),
        Value::Object(m) => Ok(m.len()),
        Value::String(s) => Ok(s.chars().count()),
        _ => Err(Fail(format!("{} has no length", kind(v)))),
    }
}

/// Whether serde_json prints `v` as the published files have it (see the
/// top comment).
fn printable(v: &Value) -> Result<(), Fail> {
    let string = |s: &str| match s.contains('\u{7f}') {
        true => Err(Fail(format!("the string {s:?} has DEL in it"))),
        false => Ok(()),
    };
    match v {
        Value::Number(n) if n.is_f64() => Err(Fail(format!("the number {n} is not a whole number"))),
        Value::String(s) => string(s),
        Value::Array(a) => a.iter().try_for_each(printable),
        Value::Object(m) => m.iter().try_for_each(|(k, x)| string(k).and_then(|()| printable(x))),
        _ => Ok(()),
    }
}

/// A value as it is written to a file: two-space indent, keys in order, no
/// newline after it.
pub fn written(v: &Value) -> Result<String, Fail> {
    printable(v)?;
    serde_json::to_string_pretty(v).map_err(|e| Fail(e.to_string()))
}

/// How a read's answers are printed.
#[derive(Clone, Copy, PartialEq)]
pub enum Print {
    /// As `written`.
    Json,
    /// A string as itself, anything else as `written`.
    Raw,
    /// Keys sorted at every level, for comparing two documents. This text is
    /// never written anywhere, so nothing is refused.
    Sorted,
}

/// One read of a document: what it printed, and its status.
pub struct Run {
    pub out: Vec<u8>,
    pub status: i32,
    /// Its messages, for the caller to show or drop.
    pub err: Vec<u8>,
}

impl Run {
    /// Its messages, on stderr.
    pub fn show_err(&self) {
        let _ = crate::sh::err(&String::from_utf8_lossy(&self.err));
    }

    fn fail(&mut self, name: &str, why: &str, status: i32) {
        self.err.extend_from_slice(format!("{}: {name}: {why}\n", crate::sh::argv0_base()).as_bytes());
        self.status = status;
    }
}

/// `f` over every value in `doc`, its answers printed one to a line; `name`
/// is what the document is called in a message. See the top comment for the
/// statuses.
pub fn run(doc: &[u8], name: &str, print: Print, exit: bool, f: &dyn Fn(&Value) -> Result<Vec<Value>, Fail>) -> Run {
    run_each(doc, name, print, exit, &|v, o| {
        o.extend(f(v)?);
        Ok(())
    })
}

/// `run` for a read with any number of answers, which it pushes as it makes
/// them: those made before it fails are printed.
pub fn run_each(
    doc: &[u8],
    name: &str,
    print: Print,
    exit: bool,
    f: &dyn Fn(&Value, &mut Vec<Value>) -> Result<(), Fail>,
) -> Run {
    let mut r = Run { out: Vec::new(), status: 0, err: Vec::new() };
    let mut last: Option<bool> = None;
    // bytes that are not UTF-8 read as U+FFFD
    let text = String::from_utf8_lossy(doc);
    for v in serde_json::Deserializer::from_str(&text).into_iter::<Value>() {
        let v = match v {
            Ok(v) => v,
            Err(e) => {
                r.fail(name, &format!("not JSON: {e}"), 5);
                return r;
            }
        };
        let mut outs = Vec::new();
        let mut res = f(&v, &mut outs);
        for mut o in outs {
            let line = match (print, &o) {
                (Print::Raw, Value::String(s)) => Ok(s.clone()),
                (Print::Sorted, _) => {
                    o.sort_all_objects();
                    serde_json::to_string_pretty(&o).map_err(|e| Fail(e.to_string()))
                }
                _ => written(&o),
            };
            match line {
                Ok(l) => {
                    r.out.extend_from_slice(l.as_bytes());
                    r.out.push(b'\n');
                    last = Some(truthy(&o));
                }
                Err(e) => {
                    res = Err(e);
                    break;
                }
            }
        }
        match res {
            Ok(()) => r.status = 0,
            Err(Fail(why)) => r.fail(name, &why, 5),
        }
    }
    if exit && r.status == 0 {
        r.status = match last {
            None => 4,
            Some(true) => 0,
            Some(false) => 1,
        };
    }
    r
}

/// `run` over a file: one that cannot be opened is status 2.
pub fn run_file(path: &std::path::Path, print: Print, exit: bool, f: &dyn Fn(&Value) -> Result<Vec<Value>, Fail>) -> Run {
    run_file_each(path, print, exit, &|v, o| {
        o.extend(f(v)?);
        Ok(())
    })
}

/// `run_each` over a file.
pub fn run_file_each(
    path: &std::path::Path,
    print: Print,
    exit: bool,
    f: &dyn Fn(&Value, &mut Vec<Value>) -> Result<(), Fail>,
) -> Run {
    let name = path.to_string_lossy();
    match std::fs::read(path) {
        Ok(doc) => run_each(&doc, &name, print, exit, f),
        Err(e) => {
            let mut r = Run { out: Vec::new(), status: 0, err: Vec::new() };
            r.fail(&name, &format!("cannot open: {e}"), 2);
            r
        }
    }
}

/// What a read printed, written to standard output: a write that fails is
/// status 2.
pub fn emit(b: &[u8]) -> i32 {
    match crate::sh::write_fd(1, b) {
        Ok(()) => 0,
        Err(e) => {
            let _ = crate::sh::eecho(&format!("{}: cannot write: {}", crate::sh::argv0_base(), crate::sh::strerror(e)));
            2
        }
    }
}

/// The scripts' one-line reads, for `run` and `run_each`. sbom-changelog's
/// are in src/sbom_changelog.rs.
pub mod prog {
    use super::{field, items, json, length, truthy, Fail, Value};

    /// `a`, or `b` when it is null or false.
    fn or(a: &Value, b: &str) -> Value {
        match truthy(a) {
            true => a.clone(),
            false => json!(b),
        }
    }

    /// build: "chunked NAME: N layers", N the length of `.Layers`.
    pub fn chunked(v: &Value, name: &str) -> Result<Vec<Value>, Fail> {
        Ok(vec![json!(format!("chunked {name}: {} layers", length(field(v, "Layers")?)?))])
    }

    /// publish: how many of `.packages` have a versionInfo.
    pub fn count_versioned(v: &Value) -> Result<Vec<Value>, Fail> {
        let mut n = 0;
        for x in items(field(v, "packages")?)? {
            if truthy(field(x, "versionInfo")?) {
                n += 1;
            }
        }
        Ok(vec![json!(n)])
    }

    /// publish: the length of `.packages`.
    pub fn count_all(v: &Value) -> Result<Vec<Value>, Fail> {
        Ok(vec![json!(length(field(v, "packages")?)?)])
    }

    /// publish: the document with `held` set to `{"nvidia": r}` (a new key
    /// goes last).
    pub fn held(v: &Value, r: &str) -> Result<Vec<Value>, Fail> {
        let mut m = match v {
            Value::Null => serde_json::Map::new(),
            Value::Object(m) => m.clone(),
            _ => return Err(field(v, "held").unwrap_err()),
        };
        m.insert("held".into(), json!({ "nvidia": r }));
        Ok(vec![Value::Object(m)])
    }

    /// publish: `.summary`, and `.version`, and any `.K`.
    pub fn get(v: &Value, k: &str) -> Result<Vec<Value>, Fail> {
        Ok(vec![field(v, k)?.clone()])
    }

    /// publish: the document without these top-level keys.
    pub fn del(v: &Value, keys: &[&str]) -> Result<Vec<Value>, Fail> {
        let mut v = v.clone();
        match &mut v {
            Value::Null => {}
            Value::Object(m) => keys.iter().for_each(|k| {
                m.shift_remove(*k);
            }),
            other => return Err(field(other, keys.first().copied().unwrap_or("")).unwrap_err()),
        }
        Ok(vec![v])
    }

    /// nightly: whether `.manifests` is a list.
    pub fn is_index(v: &Value) -> Result<Vec<Value>, Fail> {
        Ok(vec![json!(field(v, "manifests")?.is_array())])
    }

    /// nightly: the digest of each of the index's manifests for
    /// architecture `a`, os linux (or none given) and no variant.
    pub fn arch_digests(v: &Value, a: &str, out: &mut Vec<Value>) -> Result<(), Fail> {
        for m in items(field(v, "manifests")?)? {
            let plat = field(m, "platform")?;
            if field(plat, "architecture")? != a || or(field(plat, "os")?, "linux") != "linux" || or(field(plat, "variant")?, "") != "" {
                continue;
            }
            out.push(field(m, "digest")?.clone());
        }
        Ok(())
    }

    /// nightly: whether `.permissions.push` is true.
    pub fn push_ok(v: &Value) -> Result<Vec<Value>, Fail> {
        Ok(vec![json!(field(field(v, "permissions")?, "push")? == &Value::Bool(true))])
    }

    /// nightly: `.auths["ghcr.io"].auth`, when there is one.
    pub fn ghcr_auth(v: &Value) -> Result<Vec<Value>, Fail> {
        let a = field(field(field(v, "auths")?, "ghcr.io")?, "auth")?;
        Ok(if truthy(a) { vec![a.clone()] } else { vec![] })
    }

    /// nightly: `.Labels[k]`, "" when there is none.
    pub fn label(v: &Value, k: &str) -> Result<Vec<Value>, Fail> {
        Ok(vec![or(field(field(v, "Labels")?, k)?, "")])
    }

    /// diff-chunk-metadata: the digest of each of `.layers`.
    pub fn layer_digests(v: &Value, out: &mut Vec<Value>) -> Result<(), Fail> {
        for l in items(field(v, "layers")?)? {
            out.push(field(l, "digest")?.clone());
        }
        Ok(())
    }

    /// rechunk-selftest: the length of `.Layers`.
    pub fn layer_count(v: &Value) -> Result<Vec<Value>, Fail> {
        Ok(vec![json!(length(field(v, "Layers")?)?)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Read = Box<dyn Fn(&Value, &mut Vec<Value>) -> Result<(), Fail>>;

    fn one(f: impl Fn(&Value) -> Result<Vec<Value>, Fail> + 'static) -> Read {
        Box::new(move |v, o| {
            o.extend(f(v)?);
            Ok(())
        })
    }

    /// name, how it prints, `exit` (jq -e, its stdout dropped), read from
    /// stdin
    fn reads() -> Vec<(&'static str, Print, bool, bool, Read)> {
        vec![
            ("layers-chunked", Print::Raw, false, false, one(|v| prog::chunked(v, "NAME"))),
            ("count", Print::Json, false, false, one(prog::count_versioned)),
            ("plen", Print::Json, false, false, one(prog::count_all)),
            ("held", Print::Json, false, false, one(|v| prog::held(v, "drv 1"))),
            ("summary", Print::Json, false, false, one(|v| prog::get(v, "summary"))),
            ("version", Print::Json, true, false, one(|v| prog::get(v, "version"))),
            ("norm", Print::Sorted, false, false, one(|v| prog::del(v, &["generated", "from", "to"]))),
            ("mnorm", Print::Sorted, false, false, one(|v| prog::del(v, &["version", "built"]))),
            ("isindex", Print::Json, true, false, one(prog::is_index)),
            ("arch", Print::Raw, false, false, Box::new(|v, o| prog::arch_digests(v, "amd64", o))),
            ("push", Print::Json, true, false, one(prog::push_ok)),
            ("auth", Print::Raw, false, false, one(prog::ghcr_auth)),
            ("label", Print::Raw, false, true, one(|v| prog::label(v, "my.label"))),
            ("layers", Print::Raw, false, true, Box::new(prog::layer_digests)),
            ("Layers", Print::Raw, false, true, one(prog::layer_count)),
        ]
    }

    /// What jq 1.8.2 printed and exited with for every read the scripts did,
    /// over the documents in tests/golden/docs (tests/golden/sites.txt, made
    /// by tests/golden/sites.sh), is what these print and exit with. jq's
    /// own messages are not kept: where it had one, there is one here.
    ///
    /// Three kinds of answer are not jq's, each listed in `differs`: a
    /// number serde_json would print differently and a string with DEL are
    /// refused where the answer is written or shown (status 5 and no
    /// output for that value), and print as serde_json prints them in the
    /// sorted text that is only ever compared.
    #[test]
    fn each_read_gives_what_jq_gave() {
        let dir = format!("{}/tests/golden", env!("CARGO_MANIFEST_DIR"));
        let want = std::fs::read_to_string(format!("{dir}/sites.txt")).unwrap();
        let want = want.split_once("\n== ").map(|(_, b)| format!("== {b}")).unwrap();
        // (document, read) -> what is printed and the status, where not jq's
        let a_sorted = |s: &str| s.replace("1.10", "1.1").replace("1E+2", "100.0").replace("-0\n", "-0.0\n");
        let differs = |doc: &str, read: &str, jq: &str| -> Option<String> {
            match (doc, read) {
                // "summary":{"added":1.10,"x":[1E2,-0]}
                ("a-full.json", "held" | "summary") => Some("rc=5\n".into()),
                ("a-full.json", "norm" | "mnorm") => Some(a_sorted(jq)),
                // "my.label":7.50
                ("b-odd.json", "held" | "label") => Some("rc=5\n".into()),
                ("b-odd.json", "norm" | "mnorm") => Some(jq.replace("7.50", "7.5")),
                // "a":"\u0000\u001f\u007f..." in the first of two values
                ("j-escapes.json", "held") => Some(jq.split_once("\n}\n").unwrap().1.to_string()),
                ("j-escapes.json", "norm" | "mnorm") => Some(jq.replace("\\u007f", "\u{7f}")),
                _ => None,
            }
        };
        let mut seen = 0;
        for section in want.split("== ").filter(|s| !s.is_empty()) {
            let (n, body) = section.split_once('\n').unwrap();
            let doc = std::fs::read(format!("{dir}/docs/{n}")).unwrap();
            let all = reads();
            let mut parts = body.split("-- ").filter(|s| !s.is_empty());
            for (p, print, exit, stdin, f) in &all {
                let (name, jq) = parts.next().unwrap().split_once('\n').unwrap();
                assert_eq!(name, *p);
                let said = jq.lines().any(|l| l.starts_with("jq: "));
                let jq: String = jq.lines().filter(|l| !l.starts_with("jq: ")).map(|l| format!("{l}\n")).collect();
                let r = run_each(&doc, if *stdin { "<stdin>" } else { n }, *print, *exit, f.as_ref());
                let mut got = if *exit { String::new() } else { String::from_utf8(r.out.clone()).unwrap() };
                got.push_str(&format!("rc={}\n", r.status));
                let changed = differs(n, p, &jq);
                assert_eq!(got, changed.clone().unwrap_or(jq), "{n} {p}");
                let refused = changed.is_some() && *print != Print::Sorted;
                assert_eq!(!r.err.is_empty(), said || refused, "{n} {p}: {}", String::from_utf8_lossy(&r.err));
                for l in String::from_utf8(r.err).unwrap().lines() {
                    assert!(l.starts_with(&format!("pulsar-release: {}: ", if *stdin { "<stdin>" } else { n })), "{l}");
                }
                seen += 1;
            }
            assert!(parts.next().is_none());
        }
        assert_eq!(seen, 10 * 15);
    }

    #[test]
    fn what_is_written_is_what_was_written() {
        let v: Value = serde_json::from_str("{\"b\":1,\"a\":{\"z\":[],\"é\":{},\"A\":[{\"y\":\"\\u0001\\t\\\"\\\\/😀\\u2028\"}]},\"b\":2}").unwrap();
        assert_eq!(
            written(&v).unwrap(),
            "{\n  \"b\": 2,\n  \"a\": {\n    \"z\": [],\n    \"é\": {},\n    \"A\": [\n      {\n        \"y\": \"\\u0001\\t\\\"\\\\/😀\u{2028}\"\n      }\n    ]\n  }\n}"
        );
        for refused in ["1.10", "1e2", "-0", "18446744073709551616", "[{\"a\":0.5}]", "\"\\u007f\"", "{\"\\u007f\":1}"] {
            let v: Value = serde_json::from_str(refused).unwrap();
            assert!(written(&v).is_err(), "{refused}");
        }
        for kept in ["0", "-1", "18446744073709551615", "-9223372036854775808"] {
            let v: Value = serde_json::from_str(kept).unwrap();
            assert_eq!(written(&v).unwrap(), kept);
        }
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_2_and_bytes_that_are_not_utf8_are_read() {
        let r = run_file(std::path::Path::new("/nonexistent/x.json"), Print::Json, false, &|v| prog::get(v, "a"));
        assert_eq!((r.status, r.out.len()), (2, 0));
        assert!(String::from_utf8_lossy(&r.err).starts_with("pulsar-release: /nonexistent/x.json: cannot open: "));
        let r = run(b"{\"a\":\"\xff\xfeb\"}", "x", Print::Raw, false, &|v| prog::get(v, "a"));
        assert_eq!((r.status, r.out.as_slice()), (0, "\u{fffd}\u{fffd}b\n".as_bytes()));
    }

    #[test]
    fn what_is_not_json_is_5_and_nothing_is_no_answer() {
        // half a surrogate pair, a control character inside a string (jq
        // 1.8.2 refuses both), and nesting past serde_json's 128 levels
        // (jq's limit was 10000)
        let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
        for doc in ["\"\\ud800x\"", "\"a\tb\"", "{\"a\":1", deep.as_str()] {
            let r = run(doc.as_bytes(), "x", Print::Json, false, &|v| Ok(vec![v.clone()]));
            assert_eq!((r.status, r.out.len()), (5, 0), "{doc}");
            assert!(String::from_utf8_lossy(&r.err).starts_with("pulsar-release: x: not JSON: "), "{doc}");
        }
        // an empty document has no values: nothing printed, 0, and 4 when
        // an answer was asked for
        for (exit, status) in [(false, 0), (true, 4)] {
            let r = run(b" \n", "x", Print::Json, exit, &|v| Ok(vec![v.clone()]));
            assert_eq!((r.status, r.out.len(), r.err.len()), (status, 0, 0));
        }
    }
}
