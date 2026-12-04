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
//! The script's four jq programs are done here (src/json.rs), each the
//! same transformation with jq 1.8's output byte for byte: the set diff
//! (`raw`), its changes as tab-separated lines, bash's `read` of those
//! lines into rpmdev-vercmp, and the lines it answered folded back into a
//! name-to-direction map (`dirs`), then the document (`document`). No jq
//! runs, so none has to be installed. (Port of scripts/sbom-changelog.sh.)

use crate::json::{self, Fail, J};
use crate::sh::{self, Cmd, Exit, Io, R};
use crate::tools;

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

/// jq 1.8's `from_entries` of `{key: K, value: V}` pairs: a later entry
/// for a key replaces the value in the first one's place, and a key that
/// is not a string is an error (false falls through to the other key
/// names, none of which these entries have, so it is null).
fn from_entries(e: Vec<(J, J)>) -> Result<Vec<(String, J)>, Fail> {
    let mut m = Vec::new();
    for (k, v) in e {
        match k {
            J::Str(s) => json::set(&mut m, s, v),
            J::Bool(false) => return Err(Fail { msg: "Cannot use null (null) as object key".into(), status: 5 }),
            k => return Err(Fail { msg: format!("Cannot use {}{} as object key", k.kind(), k.shown()), status: 5 }),
        }
    }
    Ok(m)
}

/// pkgmap: `[ .packages[]? | select(.versionInfo != null and .name != null)
/// | {key: .name, value: .versionInfo} ] | from_entries`.
fn pkgmap(doc: &J) -> Result<Vec<(String, J)>, Fail> {
    // `?` covers the iteration alone: packages that are null or not a
    // list give none, but `.packages` of what is not an object fails
    let pkgs = doc.get("packages")?.iter().unwrap_or_default();
    let mut e = Vec::new();
    for p in pkgs {
        if p.get("versionInfo")? == J::Null || p.get("name")? == J::Null {
            continue;
        }
        e.push((p.get("name")?, p.get("versionInfo")?));
    }
    from_entries(e)
}

fn lookup<'a>(m: &'a [(String, J)], k: &str) -> Option<&'a J> {
    m.iter().find(|(x, _)| x == k).map(|(_, v)| v)
}

fn sorted(mut v: Vec<J>) -> Vec<J> {
    // sort_by(.name): every name here is a string, in codepoint order,
    // which is UTF-8 byte order; stable
    v.sort_by(|a, b| a.get("name").unwrap_or(J::Null).tostring().into_bytes().cmp(&b.get("name").unwrap_or(J::Null).tostring().into_bytes()));
    v
}

fn obj(kv: Vec<(&str, J)>) -> J {
    J::Obj(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// sbom-raw.jq: `{added, removed, changed}`, each sorted by name.
fn raw(old: &J, new: &J) -> Result<J, Fail> {
    let o = pkgmap(old)?;
    let n = pkgmap(new)?;
    let gone = |m: &[(String, J)], k: &str| lookup(m, k).is_none_or(|v| *v == J::Null);
    let added = n
        .iter()
        .filter(|(k, _)| gone(&o, k))
        .map(|(k, v)| obj(vec![("name", J::Str(k.clone())), ("version", v.clone())]))
        .collect();
    let removed = o
        .iter()
        .filter(|(k, _)| gone(&n, k))
        .map(|(k, v)| obj(vec![("name", J::Str(k.clone())), ("version", v.clone())]))
        .collect();
    let changed = n
        .iter()
        .filter_map(|(k, v)| match lookup(&o, k) {
            Some(f) if *f != J::Null && !f.same(v) => {
                Some(obj(vec![("name", J::Str(k.clone())), ("from", f.clone()), ("to", v.clone())]))
            }
            _ => None,
        })
        .collect();
    Ok(obj(vec![
        ("added", J::Arr(sorted(added))),
        ("removed", J::Arr(sorted(removed))),
        ("changed", J::Arr(sorted(changed))),
    ]))
}

/// sbom-lines.jq under -r: `.changed[] | "\(.name)\t\(.from)\t\(.to)"`.
fn lines(raw: &J) -> Vec<u8> {
    let mut out = Vec::new();
    for c in raw.get("changed").and_then(|c| c.iter()).unwrap_or_default() {
        let f = |k: &str| c.get(k).unwrap_or(J::Null).tostring();
        out.extend_from_slice(format!("{}\t{}\t{}\n", f("name"), f("from"), f("to")).as_bytes());
    }
    out
}

/// sbom-dir.jq under -R -s: `split("\n") | map(select(length > 0) |
/// split("\t")) | map({key: .[0], value: .[1]}) | from_entries`.
fn dirs(text: &[u8]) -> Vec<(String, J)> {
    let text = String::from_utf8_lossy(text);
    let mut m = Vec::new();
    for l in text.split('\n').filter(|l| !l.is_empty()) {
        let mut f = l.split('\t');
        let k = f.next().unwrap_or("").to_string();
        let v = f.next().map(|s| J::Str(s.to_string())).unwrap_or(J::Null);
        json::set(&mut m, k, v);
    }
    m
}

/// sbom-out.jq: the document, each change with its direction.
fn document(raw: &J, dir: &[(String, J)], stamp: [&str; 5]) -> J {
    let [generated, from_ref, to_ref, from_digest, to_digest] = stamp;
    let list = |k: &str| raw.get(k).unwrap_or(J::Null);
    let changed: Vec<J> = list("changed")
        .iter()
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            // `$dir[.name] // "changed"`
            let d = match lookup(dir, &c.get("name").unwrap_or(J::Null).tostring()) {
                Some(d) if d.truthy() => d.clone(),
                _ => J::Str("changed".into()),
            };
            match c {
                J::Obj(mut kv) => {
                    json::set(&mut kv, "direction".into(), d);
                    J::Obj(kv)
                }
                other => other,
            }
        })
        .collect();
    let count = |d: &str| {
        json::int(changed.iter().filter(|c| c.get("direction").unwrap_or(J::Null) == J::Str(d.into())).count())
    };
    let s = |v: &str| J::Str(v.to_string());
    obj(vec![
        ("generated", s(generated)),
        ("from", obj(vec![("ref", s(from_ref)), ("digest", s(from_digest))])),
        ("to", obj(vec![("ref", s(to_ref)), ("digest", s(to_digest))])),
        (
            "summary",
            obj(vec![
                ("added", list("added").length().unwrap_or(json::int(0))),
                ("removed", list("removed").length().unwrap_or(json::int(0))),
                ("upgraded", count("upgraded")),
                ("downgraded", count("downgraded")),
                ("changed", count("changed")),
            ]),
        ),
        ("added", list("added")),
        ("removed", list("removed")),
        ("changed", J::Arr(changed)),
    ])
}

/// `--slurpfile NAME FILE`'s first value: jq's own words for a file that
/// is not JSON, and its status.
fn slurp_first(name: &str, f: &str) -> R<J> {
    let b = std::fs::read(f).unwrap_or_default();
    json::first(&b).map_err(|m| {
        let _ = sh::eecho(&format!("jq: Bad JSON in --slurpfile {name} {f}: {m}"));
        Exit(2)
    })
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
    let (o, n) = (slurp_first("old", old)?, slurp_first("new", new)?);
    let raw = raw(&o, &n).map_err(|e| {
        let _ = sh::eecho(&format!("jq: error (at <unknown>): {}", e.msg));
        Exit(e.status)
    })?;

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
        Vec::new()
    };

    // ${GENERATED:-$(date -u +%Y-%m-%dT%H:%M:%SZ)}: date only when it is
    // unset or empty, its messages under the jq command's first line
    let mut generated = sh::var("GENERATED");
    if generated.is_empty() {
        generated = Cmd::new("date", 97).args(["-u", "+%Y-%m-%dT%H:%M:%SZ"]).output().1;
    }
    let (fr, tr, fd, td) = (sh::var("FROM_REF"), sh::var("TO_REF"), sh::var("FROM_DIGEST"), sh::var("TO_DIGEST"));
    let doc = document(&raw, &dir, [&generated, &fr, &tr, &fd, &td]);
    match json::emit(format!("{}\n", doc.pretty(false)).as_bytes()) {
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

    fn doc(old: &[u8], new: &[u8], answers: &[u8]) -> String {
        let raw = raw(&json::first(old).unwrap(), &json::first(new).unwrap()).unwrap();
        let mut s = String::from_utf8(lines(&raw)).unwrap();
        s.push_str(&document(&raw, &dirs(answers), ["G", "FR", "TR", "FD", "TD"]).pretty(false));
        s
    }

    #[test]
    fn the_programs_give_what_jq_gave() {
        // jq 1.8.2's own output for these documents (the old sbom-raw,
        // sbom-lines, sbom-dir and sbom-out programs), kept in
        // tests/golden/
        let g = |f: &str| std::fs::read(format!("{}/tests/golden/{f}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let got = doc(&g("old.json"), &g("new.json"), &g("answers.txt"));
        let mut want = String::from_utf8(g("lines.txt")).unwrap();
        want.push_str(&String::from_utf8(g("out.json")).unwrap());
        assert_eq!(got, want.trim_end_matches('\n'));
        let raw = raw(&json::first(&g("old.json")).unwrap(), &json::first(&g("new.json")).unwrap()).unwrap();
        assert_eq!(format!("{}\n", raw.pretty(false)).as_bytes(), g("raw.json"));
        assert_eq!(format!("{}\n", J::Obj(dirs(&g("answers.txt"))).compact()).as_bytes(), g("dir.json"));
        let nodir = document(&raw, &[], ["G", "FR", "TR", "FD", "TD"]);
        assert_eq!(format!("{}\n", nodir.pretty(false)).as_bytes(), g("out-nodir.json"));
    }

    #[test]
    fn what_jq_refused_is_refused_in_its_words() {
        // jq 1.8.2: from_entries takes string keys only; `.packages` of
        // what is not an object fails; packages that are not a list are
        // none
        let e = |old: &str| raw(&json::first(old.as_bytes()).unwrap(), &J::Null).unwrap_err().msg;
        assert_eq!(e(r#"{"packages":[{"name":7,"versionInfo":"1"}]}"#), "Cannot use number (7) as object key");
        assert_eq!(e(r#"{"packages":[{"name":true,"versionInfo":"1"}]}"#), "Cannot use boolean (true) as object key");
        assert_eq!(e(r#"{"packages":[{"name":false,"versionInfo":"1"}]}"#), "Cannot use null (null) as object key");
        assert_eq!(e("[1]"), "Cannot index array with string (\"packages\")");
        assert_eq!(e(r#"{"packages":["str"]}"#), "Cannot index string with string (\"versionInfo\")");
        assert!(raw(&json::first(br#"{"packages":"str"}"#).unwrap(), &J::Null).is_ok());
    }
}
