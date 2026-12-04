//! tests/build-tags.bats, in Rust: the two refusals build.sh makes before it
//! touches a registry.
//!
//! Both land in the argument-validation block, ahead of the tool probe and the
//! podman store lookup, which is what makes them testable at all: no podman, no
//! skopeo, no image. That placement is deliberate in the script -- an hour into a
//! build is the wrong place to learn that the push was never going to be allowed.
//!
//! The tag array inside push() is NOT tested here. Reaching it needs a real OCI
//! layout plus a skopeo stub, and the decision that actually matters -- whether
//! the floating tags may move -- is the guard below.

#[path = "common/release.rs"]
mod release;
use release::*;

/// Every PULSAR_* but PULSAR_RUST_BIN is left out (the runs' environment is
/// only the suite's): the builder exports them, and build.sh reads four.
fn setup() -> Option<(T, String)> {
    if !need_release() {
        return None;
    }
    Some((T::new(&[]), rp("scripts/build.sh")))
}

/// A podman that exists and then refuses to answer, so a run which gets PAST the
/// guards dies at the store lookup instead of continuing. Stubbed as a SET, so
/// the path past the guards is identical everywhere.
fn stub_tools(t: &T) {
    for s in ["skopeo", "jq", "tar"] {
        t.stub(s, "#!/usr/bin/env bash\nexit 0\n");
    }
    t.stub("podman", "#!/usr/bin/env bash\necho \"stub podman: no store here\" >&2\nexit 1\n");
}

#[test]
fn push_refuses_to_move_the_floating_tags_onto_a_dev_version() {
    // A -dev version is a debugging build, given by hand. Whatever the flags
    // say, the version string itself vetoes moving the floating tags onto it.
    let Some((t, build)) = setup() else { return };
    let o = t.run(&build, &["--version", "44.20260808.0-dev", "--image", "localhost/pulsar", "--push"]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("--no-floating-tags"), "{}", o.output);
    assert!(o.has("debugging build"), "{}", o.output);
}

#[test]
fn push_accepts_a_dev_version_once_no_floating_tags_is_passed() {
    // Past the guard, so it reaches the store lookup and dies there. What it must
    // not do is exit 2 on the refusal above.
    let Some((t, build)) = setup() else { return };
    stub_tools(&t);
    let o = t.run(
        &build,
        &["--version", "44.20260808.0-dev", "--image", "localhost/pulsar", "--work", &t.p("work"), "--push", "--no-floating-tags"],
    );
    assert!(!o.has("refusing to move"), "{}", o.output);
    assert!(o.has("stub podman"), "{}", o.output);
}

#[test]
fn a_plain_version_still_pushes_the_floating_tags_without_a_flag() {
    let Some((t, build)) = setup() else { return };
    stub_tools(&t);
    let o = t.run(&build, &["--version", "44.20260808.0", "--image", "localhost/pulsar", "--work", &t.p("work"), "--push"]);
    assert!(!o.has("refusing to move"), "{}", o.output);
    assert!(o.has("stub podman"), "{}", o.output);
}

#[test]
fn push_without_version_is_refused() {
    // The stamp assertion reads the version back out of the built image, so a
    // push with nothing to assert against cannot be verified.
    let Some((t, build)) = setup() else { return };
    let o = t.run(&build, &["--image", "localhost/pulsar", "--push"]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("--push requires --version"), "{}", o.output);
}

#[test]
fn help_prints_the_whole_header_no_floating_tags_included() {
    let Some((t, build)) = setup() else { return };
    let o = t.run(&build, &["--help"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.has("--no-floating-tags"), "{}", o.output);
    assert!(o.has("--allow-existing-version"), "{}", o.output);
}
