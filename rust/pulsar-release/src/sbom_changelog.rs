//! sbom-changelog OLD.spdx.json NEW.spdx.json > changelog.json: the
//! package diff between two SPDX SBOMs, the changelog every nightly
//! publishes. Every package that appeared, vanished or moved between two
//! builds, with both versions, from the SBOMs attached to the images.
//!
//! Direction (upgraded vs downgraded) is rpmdev-vercmp's answer when it is
//! on PATH (exit 12: the second is newer, 11: older), because RPM version
//! order is neither string order nor `sort -V`; without it a change is
//! reported as "changed". FROM_REF, TO_REF, FROM_DIGEST, TO_DIGEST and
//! GENERATED (default: now, UTC) stamp provenance onto the diff.
//!
//! The JSON is serde_json's (src/json.rs): the set diff (`raw`), its
//! changes as tab-separated lines, bash's `read` of those lines into
//! rpmdev-vercmp, the lines it answered folded back into a name-to-direction
//! map (`dirs`), then the document (`document`). An SBOM whose package
//! names or versions are not strings is refused (status 5): rpm-sbom
//! writes strings, and a number would not print as it came.
//! (Port of scripts/sbom-changelog.sh.)

use crate::json::{self, Fail};
use crate::sh::{self, Cmd, Exit, Io, R};
use crate::tools;
use serde_json::{json, Map, Value};

/// `IFS=$'\t' read -r a b c` on one line: tabs are IFS white space, so runs
/// of them are one separator and none lead or trail a field; the last name
/// takes the rest of the line.
fn read_tab3(l: &[u8]) -> [Vec<u8>; 3] {
    let l: Vec<u8> = l.iter().copied().filter(|&c| c != 0).collect();
    let trim = |s: &[u8]| -> Vec<u8> {
        let a = s.iter().position(|&c| c != b'\t').unwrap_or(s.len());
        let b = s.iter().rposition(|&c| c != b'\t').map(|i| i + 1).unwrap_or(a);
        s[a..b.max(a)].to_vec()
    };
    let mut rest = trim(&l);
    let mut out: [Vec<u8>; 3] = Default::default();
    for slot in out.iter_mut().take(2) {
        match rest.iter().position(|&c| c == b'\t') {
            Some(i) => {
                *slot = rest[..i].to_vec();
                rest = trim(&rest[i..]);
            }
            None => {
                *slot = std::mem::take(&mut rest);
            }
        }
    }
    out[2] = rest;
    out
}

/// A map from name to version, in the order the names came: a name set
/// twice keeps its first place and its last version.
type Versions = Map<String, Value>;

/// An SBOM's packages by name: each of `.packages` that has a name and a
/// versionInfo (neither null). Packages that are null or not a list are
/// none; a document or a package that is not an object, a name that is not
/// a string and a version that is not one are refused.
fn pkgmap(doc: &Value) -> Result<Versions, Fail> {
    let mut m = Versions::new();
    for p in json::items(json::field(doc, "packages")?).unwrap_or_default() {
        let (name, version) = (json::field(p, "name")?, json::field(p, "versionInfo")?);
        if name.is_null() || version.is_null() {
            continue;
        }
        let Some(name) = name.as_str() else {
            return Err(Fail(format!("a package's name is not a string: {name}")));
        };
        if !version.is_string() {
            return Err(Fail(format!("the version of {name} is not a string: {version}")));
        }
        m.insert(name.to_string(), version.clone());
    }
    Ok(m)
}

/// The name of one entry of a list of changes.
fn name_of(v: &Value) -> &str {
    v["name"].as_str().unwrap_or("")
}

fn sorted(mut v: Vec<Value>) -> Value {
    // by name, in codepoint order, which is UTF-8 byte order; stable
    v.sort_by(|a, b| name_of(a).as_bytes().cmp(name_of(b).as_bytes()));
    Value::Array(v)
}

/// The set diff: `{added, removed, changed}`, each sorted by name.
fn raw(old: &Value, new: &Value) -> Result<Value, Fail> {
    let o = pkgmap(old)?;
    let n = pkgmap(new)?;
    let added = n.iter().filter(|(k, _)| !o.contains_key(*k)).map(|(k, v)| json!({"name": k, "version": v})).collect();
    let removed = o.iter().filter(|(k, _)| !n.contains_key(*k)).map(|(k, v)| json!({"name": k, "version": v})).collect();
    let changed = n
        .iter()
        .filter_map(|(k, v)| match o.get(k) {
            Some(f) if f != v => Some(json!({"name": k, "from": f, "to": v})),
            _ => None,
        })
        .collect();
    Ok(json!({"added": sorted(added), "removed": sorted(removed), "changed": sorted(changed)}))
}

/// Each change as a line: name, from and to, tab-separated.
fn lines(raw: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    for c in raw["changed"].as_array().into_iter().flatten() {
        let f = |k: &str| c[k].as_str().unwrap_or("");
        out.extend_from_slice(format!("{}\t{}\t{}\n", f("name"), f("from"), f("to")).as_bytes());
    }
    out
}

/// The answers (`name<TAB>direction` lines) as a map from name to
/// direction; a line with no tab is a name with none.
fn dirs(text: &[u8]) -> Versions {
    let text = String::from_utf8_lossy(text);
    let mut m = Versions::new();
    for l in text.split('\n').filter(|l| !l.is_empty()) {
        let mut f = l.split('\t');
        let k = f.next().unwrap_or("").to_string();
        m.insert(k, f.next().map(Value::from).unwrap_or(Value::Null));
    }
    m
}

/// The document, each change with its direction ("changed" when it has
/// none).
fn document(raw: &Value, dir: &Versions, stamp: [&str; 5]) -> Value {
    let [generated, from_ref, to_ref, from_digest, to_digest] = stamp;
    let mut changed = raw["changed"].clone();
    for c in changed.as_array_mut().into_iter().flatten() {
        let d = dir.get(name_of(c)).and_then(Value::as_str).unwrap_or("changed").to_string();
        c["direction"] = Value::from(d);
    }
    let count = |d: &str| changed.as_array().into_iter().flatten().filter(|c| c["direction"] == d).count();
    let len = |k: &str| raw[k].as_array().map_or(0, Vec::len);
    json!({
        "generated": generated,
        "from": {"ref": from_ref, "digest": from_digest},
        "to": {"ref": to_ref, "digest": to_digest},
        "summary": {
            "added": len("added"),
            "removed": len("removed"),
            "upgraded": count("upgraded"),
            "downgraded": count("downgraded"),
            "changed": count("changed"),
        },
        "added": raw["added"],
        "removed": raw["removed"],
        "changed": changed,
    })
}

/// A file's first JSON value, null when it has none. One that is not JSON
/// is said, and status 2.
fn first_value(f: &str) -> R<Value> {
    let b = std::fs::read(f).unwrap_or_default();
    let text = String::from_utf8_lossy(&b);
    match serde_json::Deserializer::from_str(&text).into_iter::<Value>().next() {
        None => Ok(Value::Null),
        Some(Ok(v)) => Ok(v),
        Some(Err(e)) => {
            let _ = sh::eecho(&format!("{}: {f}: not JSON: {e}", sh::argv0_base()));
            Err(Exit(2))
        }
    }
}

/// A read that failed, said: status 5.
fn refuse(Fail(why): Fail) -> Exit {
    let _ = sh::eecho(&format!("{}: {why}", sh::argv0_base()));
    Exit(5)
}

pub fn main(args: &[String]) -> R {
    if args.len() != 2 {
        sh::eecho(&format!("usage: {} OLD.spdx.json NEW.spdx.json", sh::argv0_base()))?;
        return Err(Exit(2));
    }
    let (old, new) = (&args[0], &args[1]);
    for f in [old, new] {
        if !sh::readable(f) {
            sh::eecho(&format!("cannot read SBOM: {f}"))?;
            return Err(Exit(1));
        }
    }
    // the script's work folder, and its trap, as it had them
    let work = tools::mktemp(true)?;
    sh::trap_rm_dir(Some(&work), 1);

    // The set diff, keyed on package name.
    let (o, n) = (first_value(old)?, first_value(new)?);
    let raw = raw(&o, &n).map_err(refuse)?;

    // Each change's direction, by rpmdev-vercmp: 12 upgraded, 11
    // downgraded, anything else (equal, or a usage error) undetermined.
    let dir = if sh::command_v("rpmdev-vercmp") {
        let text = lines(&raw);
        let mut answers: Vec<u8> = Vec::new();
        // only whole lines: read fails on a last one without its newline
        let mut rest: &[u8] = &text;
        while let Some(i) = rest.iter().position(|&c| c == b'\n') {
            let [name, from, to] = read_tab3(&rest[..i]);
            rest = &rest[i + 1..];
            let rc = Cmd::new("rpmdev-vercmp", 83)
                .arg(tools::path_of(&from).as_os_str())
                .arg(tools::path_of(&to).as_os_str())
                .stdout(Io::Null)
                .stderr(Io::Null)
                .status();
            let d = match rc {
                12 => "upgraded",
                11 => "downgraded",
                _ => "changed",
            };
            answers.extend_from_slice(&name);
            answers.push(b'\t');
            answers.extend_from_slice(d.as_bytes());
            answers.push(b'\n');
        }
        dirs(&answers)
    } else {
        sh::eecho("warning: rpmdev-vercmp not found; changes reported without direction")?;
        Versions::new()
    };

    // ${GENERATED:-$(date -u +%Y-%m-%dT%H:%M:%SZ)}: date only when it is
    // unset or empty
    let mut generated = sh::var("GENERATED");
    if generated.is_empty() {
        generated = Cmd::new("date", 97).args(["-u", "+%Y-%m-%dT%H:%M:%SZ"]).output().1;
    }
    let (fr, tr, fd, td) = (sh::var("FROM_REF"), sh::var("TO_REF"), sh::var("FROM_DIGEST"), sh::var("TO_DIGEST"));
    let doc = document(&raw, &dir, [&generated, &fr, &tr, &fd, &td]);
    match json::emit(format!("{}\n", json::written(&doc).map_err(refuse)?).as_bytes()) {
        0 => Ok(()),
        s => Err(Exit(s)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_reads() {
        let r = read_tab3(b"a\tb\tc");
        assert_eq!(r, [b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]);
        // an empty version collapses, as bash's read collapses it
        let r = read_tab3(b"a\t\tc");
        assert_eq!(r, [b"a".to_vec(), b"c".to_vec(), b"".to_vec()]);
        let r = read_tab3(b"a\tb\tc\t\td\t");
        assert_eq!(r, [b"a".to_vec(), b"b".to_vec(), b"c\t\td".to_vec()]);
    }

    fn v(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn the_diff_and_the_document() {
        // tests/golden/written: the program's own output for this pair at
        // a9e8b575 (tests/helpers.rs runs the same pair end to end)
        let g = |f: &str| std::fs::read_to_string(format!("{}/tests/golden/written/{f}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let raw = raw(&v(&g("w-old.json")), &v(&g("w-new.json"))).unwrap();
        let names = |k: &str| raw[k].as_array().unwrap().iter().map(|c| name_of(c).to_string()).collect::<Vec<_>>();
        assert_eq!(names("added"), ["Zed", "new", "newer", "nullver"]);
        assert_eq!(names("removed"), ["gone"]);
        assert_eq!(String::from_utf8(lines(&raw)).unwrap().lines().nth(3).unwrap(), "ctl\u{1}\u{1f}\ta\"b\\c/d\ta\"b\\d");
        let answers = "zsh\tupgraded\ndown\tdowngraded\nbad\n\nx\ty\tz\nzsh\tupgraded\nsep\u{2028}\u{e9}\tupgraded\n";
        let doc = document(&raw, &dirs(answers.as_bytes()), ["G", "FR", "TR", "FD", "TD"]);
        assert_eq!(format!("{}\n", json::written(&doc).unwrap()), g("w-changelog.json"));
        // an answer with nothing after its tab is a direction of "", and
        // with no answers every change is "changed"
        let d = document(&raw, &dirs(b"a-b\t\n"), ["G", "FR", "TR", "FD", "TD"]);
        assert_eq!(d["changed"][1], v(r#"{"name":"a-b","from":"1","to":"2","direction":""}"#));
        assert_eq!(d["summary"], v(r#"{"added":4,"removed":1,"upgraded":0,"downgraded":0,"changed":12}"#));
    }

    #[test]
    fn what_is_not_an_sbom_is_refused() {
        let e = |old: &str| raw(&v(old), &Value::Null).unwrap_err().0;
        assert_eq!(e(r#"{"packages":[{"name":7,"versionInfo":"1"}]}"#), "a package's name is not a string: 7");
        assert_eq!(e(r#"{"packages":[{"name":false,"versionInfo":"1"}]}"#), "a package's name is not a string: false");
        assert_eq!(e(r#"{"packages":[{"name":"n","versionInfo":1.10}]}"#), "the version of n is not a string: 1.1");
        assert_eq!(e(r#"{"packages":[{"name":"n","versionInfo":false}]}"#), "the version of n is not a string: false");
        assert_eq!(e("[1]"), "\"packages\" asked of a list");
        assert_eq!(e(r#"{"packages":["str"]}"#), "\"name\" asked of a string");
        // packages that are not a list are none
        assert_eq!(raw(&v(r#"{"packages":"str"}"#), &Value::Null).unwrap(), v(r#"{"added":[],"removed":[],"changed":[]}"#));
    }
}
