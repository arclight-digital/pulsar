//! check (check.sh), as far as it gets before it asks git anything, and its
//! list of the test programs. There is no git on the PATH here.
//!
//! What it runs in which order, what it prints and how a failure ends it
//! needs the files a checkout tracks, so those cases are in
//! rust/pulsar-tests/tests/gate-steps.rs, on checkouts the real git made.

mod common;
use common::T;

#[test]
fn rust_tests_is_every_test_of_the_crate() {
    // one program per tests/<name>.rs of rust/pulsar-tests, each listed
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../pulsar-tests/tests");
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().to_str().and_then(|n| n.strip_suffix(".rs")).map(String::from))
        .collect();
    files.sort();
    assert_eq!(files, pulsar_gate::check::RUST_TESTS);
}

#[test]
fn a_missing_tool_is_status_2() {
    // each tool it asks for is there but jq: the stand-ins write down a
    // call, and none is made
    let t = T::new("ck-missing");
    for tool in ["shellcheck", "xmllint", "python3"] {
        t.stub(tool, "#!/bin/sh\necho \"$0 $*\" >> \"$T/calls\"\n");
    }
    std::fs::create_dir_all(t.p("repo")).unwrap();
    let repo = t.s("repo");
    let (rc, out, err) = t.run(&["check"], "repo", &[("PULSAR_GATE_REPO", repo.as_str())]);
    assert_eq!((rc, out.as_str(), err.as_str()), (2, "", "missing: jq\n"));
    assert!(!t.p("calls").exists(), "{}", t.read("calls"));
    // missing shellcheck with no podman to fall back to is still status 2
    t.stub("jq", "#!/bin/sh\necho \"$0 $*\" >> \"$T/calls\"\n");
    std::fs::remove_file(t.p("bin/shellcheck")).unwrap();
    let (rc, out, err) = t.run(&["check"], "repo", &[("PULSAR_GATE_REPO", repo.as_str())]);
    assert_eq!((rc, out.as_str(), err.as_str()), (2, "", "missing: shellcheck\n"));
    assert!(!t.p("calls").exists(), "{}", t.read("calls"));
    // with shellcheck back too it goes on, to the git this PATH has none of
    t.stub("shellcheck", "#!/bin/sh\necho \"$0 $*\" >> \"$T/calls\"\n");
    let (rc, out, err) = t.run(&["check"], "repo", &[("PULSAR_GATE_REPO", repo.as_str())]);
    assert_eq!((rc, out.as_str()), (1, "\n==> shellcheck\n"), "{err}");
    assert!(err.starts_with("check: git: "), "{err}");
    assert!(!t.p("calls").exists(), "{}", t.read("calls"));
}

#[test]
fn the_floors_are_no_shell_script_and_no_python_file() {
    // floors that say "no checkout": the scripts/ entries are links and the
    // test-side shell and Python are Rust (2026-12-04); scripts/launch and
    // the theme gate's sample.py stay
    assert_eq!((pulsar_gate::check::SHELL_FLOOR, pulsar_gate::check::PY_FLOOR), (0, 0));
}
