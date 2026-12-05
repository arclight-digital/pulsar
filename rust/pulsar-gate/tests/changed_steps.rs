//! changed-steps, the cases that need no git: what it says of its
//! arguments. What it chooses is in rust/pulsar-tests/tests/gate-steps.rs,
//! which runs it on a real checkout.

mod common;
use common::T;

#[test]
fn a_checkout_that_isnt_there_is_an_error() {
    let t = T::new("cs-fail");
    let (rc, out, err) = t.run(&["changed-steps", "--repo", "/nonexistent", "--base", "B"], ".", &[]);
    assert_eq!((rc, out.as_str(), err.as_str()), (1, "", "changed-steps: /nonexistent: No such file or directory (os error 2)\n"));
}

#[test]
fn its_arguments() {
    let t = T::new("cs-args");
    let (rc, out, err) = t.run(&["changed-steps"], ".", &[]);
    assert_eq!((rc, out.as_str()), (2, ""));
    assert_eq!(
        err,
        "error: the following required arguments were not provided:\n  --base <BASE>\n\nUsage: changed-steps --base <BASE>\n\nFor more information, try '--help'.\n"
    );
    let (rc, out, err) = t.run(&["changed-steps", "--base", "B", "--nope"], ".", &[]);
    assert_eq!((rc, out.as_str()), (2, ""));
    assert!(err.starts_with("error: unexpected argument '--nope' found\n"), "{err}");
    let (rc, out, _) = t.run(&["changed-steps", "-h"], ".", &[]);
    assert_eq!(rc, 0);
    assert!(out.contains("Usage: changed-steps [OPTIONS] --base <BASE>\n"), "{out}");
    assert!(out.contains("      --base <BASE>") && out.contains("      --repo <REPO>"), "{out}");
}
