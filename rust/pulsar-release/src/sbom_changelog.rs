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
//! Exit: 0 with the changelog on standard output; 1 an SBOM that cannot be
//! opened; 2 usage, or an SBOM that is not one JSON document; 5 an SBOM of
//! another shape (rpm-sbom writes an object whose `packages` is a list of
//! objects with a string `name` and `versionInfo`), or a name or version
//! with DEL in it, which the published files have always escaped and
//! serde_json would not. Nothing is printed unless both were read whole.

use crate::run::{self, fail, R};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::process::Stdio;

#[derive(Deserialize)]
struct Sbom {
    /// A null in the list is a package with no name.
    packages: Option<Vec<Option<Package>>>,
}

#[derive(Deserialize)]
struct Package {
    name: Option<String>,
    #[serde(rename = "versionInfo")]
    version: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct Changelog {
    pub generated: String,
    /// Only on the first build's, which has nothing to diff against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<bool>,
    pub from: Side,
    pub to: Side,
    pub summary: Summary,
    pub added: Vec<Listed>,
    pub removed: Vec<Listed>,
    pub changed: Vec<Changed>,
    /// Why a variant did not move, when one was held back (publish adds it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<Held>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct Held {
    pub nvidia: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
pub struct Side {
    #[serde(rename = "ref")]
    pub reference: String,
    pub digest: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
pub struct Summary {
    pub added: u64,
    pub removed: u64,
    pub upgraded: u64,
    pub downgraded: u64,
    pub changed: u64,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct Listed {
    pub name: String,
    pub version: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct Changed {
    pub name: String,
    pub from: String,
    pub to: String,
    pub direction: String,
}

/// A changelog as its file has it: two-space indent, one newline after.
pub fn written(c: &Changelog) -> String {
    format!("{}\n", serde_json::to_string_pretty(c).expect("a changelog is strings and counts"))
}

/// An SBOM's packages, version by name: each package that has both. A name
/// listed twice keeps its last version. The error is the status and why.
fn versions(text: &[u8]) -> Result<BTreeMap<String, String>, (i32, String)> {
    let doc: serde_json::Value = serde_json::from_slice(text).map_err(|e| (2, format!("not JSON: {e}")))?;
    if !doc.is_object() {
        return Err((5, "not an SBOM: not an object".into()));
    }
    let sbom: Sbom = serde_json::from_value(doc).map_err(|e| (5, format!("not an SBOM: {e}")))?;
    let mut by_name = BTreeMap::new();
    for p in sbom.packages.unwrap_or_default().into_iter().flatten() {
        if let (Some(name), Some(version)) = (p.name, p.version) {
            if name.contains('\u{7f}') || version.contains('\u{7f}') {
                return Err((5, format!("the package {name:?} ({version:?}) has DEL in it")));
            }
            by_name.insert(name, version);
        }
    }
    Ok(by_name)
}

/// The diff of two SBOMs, each list by name. `direction` answers for a
/// version that moved.
fn diff(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    mut direction: impl FnMut(&str, &str) -> &'static str,
    stamp: [String; 5],
) -> Changelog {
    let listed = |(name, version): (&String, &String)| Listed { name: name.clone(), version: version.clone() };
    let added: Vec<Listed> = new.iter().filter(|(k, _)| !old.contains_key(*k)).map(listed).collect();
    let removed: Vec<Listed> = old.iter().filter(|(k, _)| !new.contains_key(*k)).map(listed).collect();
    let mut changed = Vec::new();
    for (name, to) in new {
        match old.get(name) {
            Some(from) if from != to => {
                changed.push(Changed { name: name.clone(), from: from.clone(), to: to.clone(), direction: direction(from, to).into() })
            }
            _ => {}
        }
    }
    let count = |d: &str| changed.iter().filter(|c| c.direction == d).count() as u64;
    let [generated, from_ref, to_ref, from_digest, to_digest] = stamp;
    Changelog {
        generated,
        baseline: None,
        from: Side { reference: from_ref, digest: from_digest },
        to: Side { reference: to_ref, digest: to_digest },
        summary: Summary {
            added: added.len() as u64,
            removed: removed.len() as u64,
            upgraded: count("upgraded"),
            downgraded: count("downgraded"),
            changed: count("changed"),
        },
        added,
        removed,
        changed,
        held: None,
    }
}

pub fn main(args: &[String]) -> R {
    let [old, new] = args else {
        return fail(2, "usage: sbom-changelog.sh OLD.spdx.json NEW.spdx.json");
    };
    let mut read = Vec::new();
    for f in [old, new] {
        let Ok(text) = std::fs::read(f) else {
            return fail(1, &format!("cannot read SBOM: {f}"));
        };
        match versions(&text) {
            Ok(v) => read.push(v),
            Err((status, why)) => return fail(status, &format!("{f}: {why}")),
        }
    }

    // Each change's direction, by rpmdev-vercmp: 12 upgraded, 11
    // downgraded, anything else (equal, or a usage error) undetermined.
    let vercmp = which::which("rpmdev-vercmp").is_ok();
    if !vercmp {
        run::note("warning: rpmdev-vercmp not found; changes reported without direction");
    }
    let direction = |from: &str, to: &str| {
        if !vercmp {
            return "changed";
        }
        match run::status(run::cmd("rpmdev-vercmp").args([from, to]).stdout(Stdio::null()).stderr(Stdio::null())) {
            12 => "upgraded",
            11 => "downgraded",
            _ => "changed",
        }
    };

    let generated = match run::var("GENERATED") {
        g if g.is_empty() => chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        g => g,
    };
    let stamp = [generated, run::var("FROM_REF"), run::var("TO_REF"), run::var("FROM_DIGEST"), run::var("TO_DIGEST")];
    run::out(&written(&diff(&read[0], &read[1], direction, stamp)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn golden(f: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/golden/written/{f}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn stamp() -> [String; 5] {
        ["G", "FR", "TR", "FD", "TD"].map(String::from)
    }

    #[test]
    fn the_diff_is_byte_for_byte_the_published_changelog() {
        // tests/golden/written: what was written for this pair at a9e8b575
        // (tests/helpers.rs runs the same pair end to end)
        let (old, new) = (versions(&golden("w-old.json")).unwrap(), versions(&golden("w-new.json")).unwrap());
        let direction = |from: &str, _: &str| match from {
            "5.9-1" | "1:2.0~rc1^git-3" => "upgraded",
            "3.0-1.5" => "downgraded",
            _ => "changed",
        };
        let c = diff(&old, &new, direction, stamp());
        assert_eq!(written(&c), String::from_utf8(golden("w-changelog.json")).unwrap());
        assert_eq!(c.added.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Zed", "new", "newer", "nullver"]);
        assert_eq!(c.removed.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["gone"]);
        // and it reads back as itself
        assert_eq!(serde_json::from_str::<Changelog>(&written(&c)).unwrap(), c);
    }

    #[test]
    fn each_change_is_counted_under_its_direction() {
        let v = |s: &str| versions(s.as_bytes()).unwrap();
        let old = v(r#"{"packages":[{"name":"a","versionInfo":"1"},{"name":"b","versionInfo":"1"},{"name":"c","versionInfo":"1"},{"name":"same","versionInfo":"1"}]}"#);
        let new = v(r#"{"packages":[{"name":"a","versionInfo":"2"},{"name":"b","versionInfo":"0"},{"name":"c","versionInfo":"x"},{"name":"same","versionInfo":"1"}]}"#);
        let c = diff(&old, &new, |_, to| match to {
            "2" => "upgraded",
            "0" => "downgraded",
            _ => "changed",
        }, stamp());
        assert_eq!(c.summary, Summary { added: 0, removed: 0, upgraded: 1, downgraded: 1, changed: 1 });
        assert_eq!(c.changed[1], Changed { name: "b".into(), from: "1".into(), to: "0".into(), direction: "downgraded".into() });
    }

    #[test]
    fn a_package_needs_a_name_and_a_version_and_the_last_listing_wins() {
        let v = versions(br#"{"spdxVersion":"SPDX-2.3","packages":[{"name":"a","versionInfo":"1"},{"name":"n"},{"versionInfo":"2"},{"name":null,"versionInfo":"3"},{"name":"a","versionInfo":"4","x":[1.5]}]}"#).unwrap();
        assert_eq!(v.into_iter().collect::<Vec<_>>(), [("a".to_string(), "4".to_string())]);
        assert!(versions(br#"{"packages":null}"#).unwrap().is_empty());
        assert!(versions(b"{}").unwrap().is_empty());
    }

    #[test]
    fn what_is_not_an_sbom_is_refused_with_its_status() {
        let status = |s: &str| versions(s.as_bytes()).unwrap_err().0;
        assert_eq!(status(r#"{"packages":[{"name":7,"versionInfo":"1"}]}"#), 5);
        assert_eq!(status(r#"{"packages":[{"name":"n","versionInfo":1.10}]}"#), 5);
        assert_eq!(status(r#"{"packages":[{"name":"n","versionInfo":false}]}"#), 5);
        assert_eq!(status(r#"{"packages":["str"]}"#), 5);
        assert_eq!(status(r#"{"packages":"str"}"#), 5);
        assert_eq!(status("[1]"), 5);
        assert_eq!(status("null"), 5);
        assert_eq!(status("{\"packages\":[{\"name\":\"a\\u007f\",\"versionInfo\":\"1\"}]}"), 5);
        assert_eq!(status("{\"packages\":[{\"name\":\"a\",\"versionInfo\":\"1\\u007f\"}]}"), 5);
        // not one JSON document
        assert_eq!(status(""), 2);
        assert_eq!(status(r#"{"packages":["#), 2);
        assert_eq!(status("{} {}"), 2);
    }
}
