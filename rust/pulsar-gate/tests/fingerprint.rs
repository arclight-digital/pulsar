//! userland-fingerprint: the hash is the original's, byte for byte. The
//! fixtures are tar streams in three formats made with Python's tarfile and
//! one made by `podman export` of a FROM-scratch image; each .fp is what
//! the original's fingerprint() said of it (wall.png left out as an
//! ignored build output).

mod common;
use common::T;
use std::collections::HashSet;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

fn want(name: &str) -> (String, usize) {
    let t = std::fs::read_to_string(format!("{FIX}/{name}.fp")).unwrap();
    let mut w = t.split_whitespace();
    (w.next().unwrap().to_string(), w.next().unwrap().parse().unwrap())
}

#[test]
fn the_originals_hash_of_each_fixture() {
    for (name, ignored) in [
        ("pax", "usr/share/backgrounds/pulsar/wall.png"),
        ("gnu", "usr/share/backgrounds/pulsar/wall.png"),
        ("ustar", "usr/share/backgrounds/pulsar/wall.png"),
        ("podman-export", "usr/share/backgrounds/pulsar/wall.png"),
    ] {
        let data = std::fs::read(format!("{FIX}/{name}.tar")).unwrap();
        let ignored: HashSet<Vec<u8>> = [ignored.as_bytes().to_vec()].into();
        let got = pulsar_gate::fingerprint::fingerprint(&data[..], &ignored).unwrap_or_else(|_| panic!("{name}"));
        assert_eq!(got, want(name), "{name}");
    }
}

const PODMAN: &str = r#"#!/bin/sh
echo "podman $*" >> "$T/podman-calls"
case "$1" in
  build) echo built ;;
  create) echo ctr9 ;;
  export) cat "$T/export.tar"; exit "${EXPORT_RC:-0}" ;;
esac
exit 0
"#;

/// git ls-files --others --ignored: the build outputs under system_files/
const GIT: &str = r#"#!/bin/sh
echo "git $*" >> "$T/git-calls"
printf 'system_files/usr/share/backgrounds/pulsar/wall.png\n'
"#;

#[test]
fn the_cli_builds_the_userland_stage_and_prints_its_fingerprint() {
    let t = T::new("fp-cli");
    t.stub("podman", PODMAN);
    t.stub("git", GIT);
    std::fs::copy(format!("{FIX}/podman-export.tar"), t.p("export.tar")).unwrap();
    std::fs::create_dir_all(t.p("repo")).unwrap();
    let repo = t.s("repo");
    let (rc, out, err) = t.run(&["userland-fingerprint", "--repo", &repo], ".", &[]);
    assert_eq!(rc, 0, "{err}");
    assert_eq!(out, format!("{}\n", want("podman-export").0));
    assert_eq!(err, "userland-fingerprint: 19 entries (1 ignored build outputs left out)\n");
    let calls = t.read("podman-calls");
    let pid = calls.lines().next().unwrap().split(':').nth(1).unwrap().split(' ').next().unwrap().to_string();
    let tag = format!("localhost/pulsar-userland-fp:{pid}");
    assert_eq!(
        calls,
        format!(
            "podman build -q --target userland -t {tag} -f {repo}/Containerfile {repo}\npodman create {tag} true\npodman export ctr9\npodman rm -f ctr9\npodman rmi -f {tag}\n"
        )
    );
    assert_eq!(t.read("git-calls"), format!("git -C {repo} ls-files --others --ignored --exclude-standard -- system_files/\n"));
}

#[test]
fn a_failed_export_says_so_and_still_cleans_up() {
    let t = T::new("fp-fail");
    t.stub("podman", PODMAN);
    t.stub("git", GIT);
    std::fs::copy(format!("{FIX}/pax.tar"), t.p("export.tar")).unwrap();
    std::fs::create_dir_all(t.p("repo")).unwrap();
    let repo = t.s("repo");
    let (rc, out, err) = t.run(&["userland-fingerprint", "--repo", &repo], ".", &[("EXPORT_RC", "3")]);
    assert_eq!((rc, out.as_str(), err.as_str()), (1, "", "userland-fingerprint: podman export failed\n"));
    assert!(t.read("podman-calls").contains("podman rm -f ctr9\npodman rmi -f localhost/pulsar-userland-fp:"));
}
