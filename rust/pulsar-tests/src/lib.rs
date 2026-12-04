//! Pulsar's tests of its programs and the image's files, ported from
//! tests/*.bats: one test program per bats file, tests/<name>.rs, with the
//! helpers each group of them shares under tests/common/. This library is
//! what all of them share: where the checkout is, and how a case skips.
//!
//! The test programs read the checkout (the image's files, the scripts, the
//! programs' sources), so none of them runs in a plain `cargo test`: each is
//! `test = false` in Cargo.toml, and scripts/rust-tests builds them for the
//! gates, which run them with the programs under test named by the bats
//! files' variables (PULSAR_CLI, PULSAR_RUST_BIN and the rest).

use std::path::{Path, PathBuf};

/// The checkout the tests read: PULSAR_TESTS_REPO (a build run against
/// another copy of it, as the gates mount it), else the one this crate was
/// built in.
pub fn repo() -> PathBuf {
    let r = match std::env::var("PULSAR_TESTS_REPO") {
        Ok(r) if !r.is_empty() => PathBuf::from(r),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    };
    r.canonicalize().unwrap_or(r)
}

/// What starts the line a skip prints for the gates, before the case's name.
pub const SKIP_MARK: &str = "pulsar-tests skip ";

/// A case that can't run here says why and returns (libtest has no skip, so
/// it counts as passed). It prints, on stderr, bats' `skip: <why>` for a
/// person, and for the gates a line of its own:
///
///   pulsar-tests skip <case>: <why>
///
/// <case> is the test's name as libtest runs it (its thread's name). The
/// gates run the programs with --nocapture, read these lines and fail a run
/// that skips where bats' skip failed it.
pub fn skip(why: &str) {
    let name = std::thread::current().name().unwrap_or("?").to_string();
    eprintln!("skip: {why}");
    eprintln!("\n{SKIP_MARK}{name}: {}", why.replace('\n', " "));
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    /// Every test file is a [[test]] in Cargo.toml (test = false), and every
    /// [[test]] a file: one left out would never run anywhere.
    #[test]
    fn every_test_file_is_a_target_and_every_target_a_file() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let files: BTreeSet<String> = std::fs::read_dir(dir.join("tests"))
            .unwrap()
            .filter_map(|e| {
                let n = e.unwrap().file_name().into_string().unwrap();
                n.strip_suffix(".rs").map(String::from)
            })
            .collect();
        let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        let mut targets = BTreeSet::new();
        let mut name = None;
        for l in manifest.lines() {
            if l.trim() == "[[test]]" {
                name = None;
            } else if let Some(v) = l.strip_prefix("name = ") {
                name = Some(v.trim_matches('"').to_string());
            } else if let Some(v) = l.strip_prefix("path = ") {
                let n = name.clone().expect("name before path");
                assert_eq!(v.trim_matches('"'), format!("tests/{n}.rs"), "{n}");
            } else if l.trim() == "test = false" {
                targets.insert(name.clone().expect("a [[test]]'s name"));
            }
        }
        assert_eq!(files, targets);
    }

    #[test]
    fn a_skip_names_the_case() {
        // the thread libtest runs a case on is named after it
        let name = std::thread::current().name().unwrap_or("").to_string();
        assert!(name.ends_with("a_skip_names_the_case"), "{name}");
    }
}
