//! tests/sbom-changelog.bats, in Rust: sbom-changelog.sh, the package diff
//! between two nightlies, from the SBOMs attached to the images. publish.sh
//! runs it before every release, so a crash here holds the night's images
//! back.
//!
//! 45.20261103.0 died here: diffed against a Fedora 44 build, nearly every
//! package changed, and the diff went to jq as one command-line argument, past
//! Linux's 128 KiB limit for one ("Argument list too long"). The big-diff test
//! below is that night's shape.
//!
//! rpmdev-vercmp is a stub with the real one's exit codes (12 when the second
//! version is newer, 11 when older), comparing only the number after the last
//! dot, so thousands of comparisons run in a moment.

#[path = "common/release.rs"]
mod release;
use release::*;
use serde_json::{json, Value};

fn setup() -> Option<(T, String)> {
    if !need_release() {
        return None;
    }
    let mut t = T::new(&["jq"]);
    t.stub(
        "rpmdev-vercmp",
        "#!/bin/sh\na=${1##*.}; b=${2##*.}\n[ \"$a\" = \"$b\" ] && exit 0\n[ \"$a\" -lt \"$b\" ] && exit 12\nexit 11\n",
    );
    t.setenv("GENERATED", "2026-11-03T04:00:00Z");
    Some((t, rp("scripts/sbom-changelog.sh")))
}

/// sbom FILE NAME=VERSION... : a minimal SPDX document with those packages
fn sbom(out: &str, pkgs: &[String]) {
    let packages: Vec<Value> = pkgs
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut s = p.split('=');
            json!({"name": s.next().unwrap(), "versionInfo": s.next()})
        })
        .collect();
    write(out, &(json!({"spdxVersion": "SPDX-2.3", "packages": packages}).to_string() + "\n"));
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_small_diff_added_removed_upgraded_and_downgraded_each_where_it_belongs() {
    let Some((t, diff)) = setup() else { return };
    sbom(&t.p("old.json"), &strs(&["bash=5.3-1.1", "gone=1.0-1.1", "up=2.0-1.1", "down=3.0-1.5"]));
    sbom(&t.p("new.json"), &strs(&["bash=5.3-1.1", "new=0.1-1.1", "up=2.0-1.2", "down=3.0-1.4"]));

    let o = t.run_sep(&diff, &[&t.p("old.json"), &t.p("new.json")]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let v: Value = serde_json::from_str(&o.output).unwrap();
    assert_eq!(v["generated"], json!("2026-11-03T04:00:00Z"));
    assert_eq!(v["added"], json!([{"name": "new", "version": "0.1-1.1"}]));
    assert_eq!(v["removed"], json!([{"name": "gone", "version": "1.0-1.1"}]));
    assert_eq!(
        v["changed"],
        json!([
            {"name": "down", "from": "3.0-1.5", "to": "3.0-1.4", "direction": "downgraded"},
            {"name": "up", "from": "2.0-1.1", "to": "2.0-1.2", "direction": "upgraded"}])
    );
    assert_eq!(v["summary"], json!({"added": 1, "removed": 1, "upgraded": 1, "downgraded": 1, "changed": 0}));
}

#[test]
fn regression_a_new_fedora_release_s_diff_thousands_of_packages_is_not_one_argument() {
    let Some((t, diff)) = setup() else { return };
    let n = 4000;
    let old: Vec<String> = (0..n).map(|i| format!("package-with-a-long-enough-name-{i:04}=1.0.0-1.fc44.1")).collect();
    let new: Vec<String> = old.iter().map(|l| l.replace("fc44.1", "fc45.2")).collect();
    sbom(&t.p("old.json"), &old);
    sbom(&t.p("new.json"), &new);

    let o = t.run_sep(&diff, &[&t.p("old.json"), &t.p("new.json")]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let v: Value = serde_json::from_str(&o.output).unwrap();
    // the diff really is past the per-argument limit, or this proves nothing
    assert!(v["changed"].to_string().len() + 1 > 131072);
    assert_eq!(v["summary"], json!({"added": 0, "removed": 0, "upgraded": n, "downgraded": 0, "changed": 0}));
    assert_eq!(
        v["changed"][0],
        json!({"name": "package-with-a-long-enough-name-0000",
               "from": "1.0.0-1.fc44.1", "to": "1.0.0-1.fc45.2", "direction": "upgraded"})
    );
}
