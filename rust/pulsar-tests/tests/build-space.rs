//! tests/build-space.bats, in Rust: the refusal build.sh makes when the
//! filesystem cannot hold what it is about to build.
//!
//! 2026-09-01: the build cache volume was already at zero free when the nightly
//! started, and the build spent three minutes arriving at "rpmfusion release
//! RPMs unreachable after 3 attempts", which was true of nothing. So the
//! question is asked once, up front, where the answer is still cheap.
//!
//! The refusal is AFTER the podman store lookup, because it needs to know where
//! the store is. So podman answers `info` here and refuses everything else, and
//! a run that gets past the guard dies at once instead of starting a build.

#[path = "common/release.rs"]
mod release;
use release::*;

struct S {
    t: T,
    build: String,
    store: String,
    work: String,
}

fn setup() -> Option<S> {
    if !need_release() {
        return None;
    }
    let t = T::new(&[]);
    let store = t.p("store");
    let work = t.p("work");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    // The store lookup answered, the build refused.
    for s in ["skopeo", "jq", "tar"] {
        t.stub(s, "#!/usr/bin/env bash\nexit 0\n");
    }
    t.stub(
        "podman",
        &format!(
            "#!/usr/bin/env bash
if [ \"$1\" = info ]; then
  case \"$*\" in
    *GraphRoot*)       printf '%s\\n' '{store}' ;;
    *RunRoot*)         printf '%s\\n' '{store}/run' ;;
    *GraphDriverName*) printf 'overlay\\n' ;;
  esac
  exit 0
fi
echo \"stub podman: reached $1, which this test never wants to run\" >&2
exit 1
"
        ),
    );
    Some(S { t, build: rp("scripts/build.sh"), store, work })
}

/// PULSAR_MIN_FREE_GB=<gb> build ARGS...
fn build(s: &S, gb: &str, args: &[&str]) -> Out {
    let mut a = vec!["--work", s.work.as_str()];
    a.extend_from_slice(args);
    s.t.run_env(&s.build, &a, &[("PULSAR_MIN_FREE_GB", gb)], false)
}

#[test]
fn a_build_refuses_to_start_on_a_filesystem_that_cannot_hold_it() {
    // No real full disk to test against, so the floor moves instead.
    let Some(s) = setup() else { return };
    let o = build(&s, "1000000000", &["--no-wallpapers"]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("refusing to start a build"), "{}", o.output);
}

#[test]
fn the_refusal_names_the_escape_hatch_rather_than_just_the_number() {
    let Some(s) = setup() else { return };
    let o = build(&s, "1000000000", &["--no-wallpapers"]);
    assert!(o.has("PULSAR_MIN_FREE_GB"), "{}", o.output);
    assert!(o.has("podman image prune"), "{}", o.output);
}

#[test]
fn the_free_space_is_in_the_log_on_a_build_that_passes_the_check() {
    let Some(s) = setup() else { return };
    let o = build(&s, "1", &["--no-wallpapers"]);
    assert!(o.has("GB free"), "{}", o.output);
    assert!(o.has(&s.store), "{}", o.output);
}

#[test]
fn the_check_runs_before_anything_expensive() {
    // --no-wallpapers is NOT passed here: a build that renders four 4K PNGs
    // and then refuses itself has already spent the minutes the refusal saves.
    let Some(s) = setup() else { return };
    let o = build(&s, "1000000000", &[]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("refusing to start a build"), "{}", o.output);
    assert!(!o.has("rendering wallpapers"), "{}", o.output);
}

#[test]
fn a_passing_check_hands_the_build_on_rather_than_ending_it() {
    let Some(s) = setup() else { return };
    let o = build(&s, "1", &["--no-wallpapers"]);
    assert_ne!(o.status, 0, "{}", o.output);
    assert!(o.has("reached build"), "{}", o.output);
}

#[test]
fn pulsar_min_free_gb_0_turns_the_check_off_and_says_so() {
    let Some(s) = setup() else { return };
    let o = build(&s, "0", &["--no-wallpapers"]);
    assert!(o.has("not checking free space"), "{}", o.output);
    assert!(o.has("reached build"), "{}", o.output);
}

/// The ext4 root reserve: 1024-blocks minus Used is 12.5 GB of reserve while
/// Available is 0. A check reading the first passes that night; a check
/// reading the second refuses it.
fn stub_df(t: &T) {
    t.stub(
        "df",
        "#!/usr/bin/env bash
printf '%s\\n' 'Filesystem 1024-blocks      Used Available Capacity Mounted on'
printf '%s\\n' '/dev/sda     262144000 249036800         0     100% /var/mnt'
",
    );
}

#[test]
fn free_space_is_what_a_package_manager_may_use_not_what_the_reserve_holds() {
    let Some(s) = setup() else { return };
    stub_df(&s.t);
    let o = build(&s, "10", &["--no-wallpapers"]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("0 GB free"), "{}", o.output);
    assert!(o.has("refusing to start a build"), "{}", o.output);
}
