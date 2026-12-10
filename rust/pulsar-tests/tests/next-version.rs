//! tests/next-version.bats, in Rust: the version scheme, which is the one
//! thing in this repo with an incident history: two builds computed the same
//! tag on 2026-08-05 and again on 2026-08-07, and a hand-run build spent a
//! number in the published series on 2026-08-08. next-version.sh's header is
//! the argument; these are the assertions.
//!
//! The script's only external facts are `command -v oras`, `oras repo tags`
//! and `date -u`, so a stub on PATH is the whole harness.

#[path = "common/release.rs"]
mod release;
use release::*;

struct S {
    t: T,
    nv: String,
    day: String,
}

fn setup() -> Option<S> {
    if !need_release() {
        return None;
    }
    let mut t = T::new(&[]);
    // These fixtures are a Fedora 44 version series (45.* is the
    // other-release distractor), so the release is stated here, not inherited.
    // Every PULSAR_* is left out: the one test that wants a channel sets it
    // per run.
    t.setenv("FEDORA_VERSION", "44");
    let day = t.sh("date -u +%Y%m%d");
    Some(S { t, nv: rp("scripts/next-version.sh"), day })
}

/// `oras repo tags <image>` prints one tag per line: the listing, and the
/// exit status (a failing lookup is a case with its own required behavior).
fn stub_oras(t: &T, listing: &str, status: i32) {
    t.stub(
        "oras",
        &format!("#!/usr/bin/env bash\nif [ \"$1\" = \"repo\" ]; then\ncat <<'TAGS'\n{listing}\nTAGS\nexit {status}\nfi\nexit 0\n"),
    );
}

/// The version to stdout and the commentary to stderr, kept apart.
fn nv(s: &S, args: &[&str]) -> Out {
    s.t.run_sep(&s.nv, args)
}

/// false when the run crossed UTC midnight (the bats file skips)
fn same_day(s: &S) -> bool {
    let same = s.day == s.t.sh("date -u +%Y%m%d");
    if !same {
        pulsar_tests::skip("the run crossed UTC midnight");
    }
    same
}

/// A registry holding the series, an old -dev tag, the floating tags, another
/// day and another Fedora release.
fn mixed_tags(day: &str) -> String {
    ["latest", "44", &format!("44.{day}.0"), &format!("44.{day}.7"), &format!("44.{day}.9-dev"), "44.20260101.9", &format!("45.{day}.4")]
        .join("\n")
}

#[test]
fn scheduled_takes_max_1_of_the_series() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, &mixed_tags(&s.day), 0);
    let o = nv(&s, &["ghcr.io/example/pulsar"]);
    if !same_day(&s) {
        return;
    }
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert_eq!(o.output, format!("44.{}.8", s.day));
}

#[test]
fn manual_draws_from_the_same_series_a_manual_build_is_a_release_candidate() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, &mixed_tags(&s.day), 0);
    let o = nv(&s, &["--channel", "manual", "ghcr.io/example/pulsar"]);
    if !same_day(&s) {
        return;
    }
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert_eq!(o.output, format!("44.{}.8", s.day));
}

#[test]
fn regression_a_manual_build_carries_no_dev_so_promoting_it_is_a_retag() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, &format!("latest\n44.{}.0", s.day), 0);
    let o = nv(&s, &["--channel", "manual", "ghcr.io/example/pulsar"]);
    if !same_day(&s) {
        return;
    }
    let parts: Vec<&str> = o.output.split('.').collect();
    assert!(
        parts.len() == 3
            && parts[0] == "44"
            && parts[1].len() == 8
            && parts[1].bytes().all(|b| b.is_ascii_digit())
            && !parts[2].is_empty()
            && parts[2].bytes().all(|b| b.is_ascii_digit()),
        "{}",
        o.output
    );
    assert_eq!(o.output, format!("44.{}.1", s.day));
}

#[test]
fn an_old_dev_tag_does_not_raise_the_number() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, &format!("44.{0}.1\n44.{0}.9-dev", s.day), 0);
    let o = nv(&s, &["ghcr.io/example/pulsar"]);
    if !same_day(&s) {
        return;
    }
    assert_eq!(o.output, format!("44.{}.2", s.day));
}

#[test]
fn a_lookup_that_fails_is_fatal_and_prints_no_version() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, "Error: unexpected status: 500 Internal Server Error", 1);
    let o = s.t.run(&s.nv, &["ghcr.io/example/pulsar"]);
    assert_eq!(o.status, 3, "{}", o.output);
    assert!(o.has("refusing to guess"), "{}", o.output);
    assert!(!o.output.starts_with("44."), "{}", o.output);
}

#[test]
fn a_failed_lookup_shows_what_the_registry_said_for_the_person_who_has_to_fix_it() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, "Error: unexpected status: 500 Internal Server Error", 1);
    let o = nv(&s, &["ghcr.io/example/pulsar"]);
    assert_eq!(o.status, 3, "{}", o.stderr);
    assert!(o.output.is_empty(), "{}", o.output);
    assert!(o.err_has("refusing to guess"), "{}", o.stderr);
    assert!(o.err_has("Error: unexpected status: 500 Internal Server Error"), "{}", o.stderr);
}

#[test]
fn no_image_is_a_usage_error_and_prints_no_version() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, &mixed_tags(&s.day), 0);
    // Set the way nightly.sh sets it, which is where this ran on 2026-10-12
    // and printed a version for an image nobody named.
    let o = s.t.run_env(&s.nv, &[], &[("IMAGE", "ghcr.io/example/pulsar")], true);
    assert_ne!(o.status, 0);
    assert!(o.output.is_empty(), "{}", o.output);
    assert!(o.err_has("usage: next-version.sh [--fedora N] [--channel scheduled|manual] <image>"), "{}", o.stderr);
}

#[test]
fn with_no_oras_it_stops_as_a_config_error_not_as_a_failed_lookup() {
    let Some(s) = setup() else { return };
    let sandbox = s.t.p("sandbox");
    std::fs::create_dir_all(&sandbox).unwrap();
    std::os::unix::fs::symlink(host_tool("bash").unwrap(), format!("{sandbox}/bash")).unwrap();
    let o = s.t.run_env(&s.nv, &["ghcr.io/example/pulsar"], &[("PATH", &sandbox)], true);
    assert_eq!(o.status, 2, "{}", o.stderr);
    assert!(o.output.is_empty(), "{}", o.output);
    assert_eq!(o.stderr, "next-version: missing: oras");
}

#[test]
fn a_repository_that_does_not_exist_yet_is_the_one_narrow_exception() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, "Error: ghcr.io/example/pulsar: NAME_UNKNOWN: repository not found", 1);
    let o = nv(&s, &["ghcr.io/example/pulsar"]);
    if !same_day(&s) {
        return;
    }
    assert_eq!(o.status, 0, "{}", o.stderr);
    // Announced rather than assumed: the version on stdout, the reason on stderr.
    assert_eq!(o.output, format!("44.{}.0", s.day));
    assert!(o.err_has("first build"), "{}", o.stderr);
}

#[test]
fn an_unknown_channel_is_a_config_error_not_a_default() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, &mixed_tags(&s.day), 0);
    let o = s.t.run(&s.nv, &["--channel", "nightly", "ghcr.io/example/pulsar"]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("unknown channel"), "{}", o.output);
}

#[test]
fn pulsar_channel_is_honoured_with_no_flag() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, &mixed_tags(&s.day), 0);
    let o = s.t.run_env(&s.nv, &["ghcr.io/example/pulsar"], &[("PULSAR_CHANNEL", "manual")], true);
    if !same_day(&s) {
        return;
    }
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert_eq!(o.output, format!("44.{}.8", s.day));
    assert!(o.err_has("channel manual"), "{}", o.stderr);
}

#[test]
fn fedora_selects_the_release_and_its_own_series() {
    let Some(s) = setup() else { return };
    stub_oras(&s.t, &mixed_tags(&s.day), 0);
    let o = nv(&s, &["--fedora", "45", "ghcr.io/example/pulsar"]);
    if !same_day(&s) {
        return;
    }
    assert_eq!(o.output, format!("45.{}.5", s.day));
}

#[test]
fn help_prints_the_whole_header_examples_included() {
    let Some(s) = setup() else { return };
    let o = s.t.run(&s.nv, &["--help"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.has("--channel manual"), "{}", o.output);
    assert!(o.has("Uses Fedora's version shape"), "{}", o.output);
}
