//! pre-push, run as git runs a hook (its stdin the refs being pushed), with
//! a stand-in git: main refuses a commit with no recorded pass, the
//! userland record must exist and go with main, and nothing else is held.
//! tests/pre-push.bats runs it under a real `git push` too.

mod common;
mod dev;
use common::T;

const SHA: &str = "1111111111111111111111111111111111111111";
const SHA2: &str = "2222222222222222222222222222222222222222";
const ZERO: &str = "0000000000000000000000000000000000000000";

/// git: the common dir, a commit's Containerfile ($T/cf-<sha>) and its
/// userland note ($T/note-<sha>)
const GIT: &str = r#"#!/bin/sh
echo "git $*" >> "$T/git-calls"
case "$1" in
  rev-parse) echo .git ;;
  show) f="$T/cf-${2%%:*}"; [ -f "$f" ] || { echo "fatal: path 'Containerfile' does not exist" >&2; exit 128; }; cat "$f" ;;
  notes) [ -f "$T/note-$4" ] || { echo "error: no note found for object $4." >&2; exit 1; }; cat "$T/note-$4" ;;
esac
"#;

const USERLAND: &str = "ARG FEDORA_VERSION=45\nFROM scratch AS userland\nCOPY a /a\n";

fn setup(name: &str) -> T {
    let t = T::new(name);
    for tool in ["grep"] {
        t.link(tool);
    }
    t.stub("git", GIT);
    std::fs::create_dir_all(t.p("repo/.git")).unwrap();
    t
}

fn push(t: &T, refs: &str) -> (i32, String, String) {
    dev::run(t, "pre-push", &["origin", "../remote.git"], "repo", &[], refs.as_bytes())
}

fn passed(t: &T, file: &str, sha: &str) {
    t.write(&format!("repo/.git/{file}"), &format!("{sha} passed 2026-12-01T00:00:00+00:00 root-check\n"));
}

fn main_line(sha: &str) -> String {
    format!("refs/heads/main {sha} refs/heads/main {ZERO}\n")
}

#[test]
fn main_refuses_a_commit_nothing_has_passed() {
    let t = setup("pp-unpassed");
    let (rc, out, err) = push(&t, &main_line(SHA));
    assert_eq!(rc, 1);
    assert_eq!(out, "");
    assert_eq!(err, "pre-push: 111111111111 has not passed check.sh; main stays where it is.\n          scripts/root-check.sh 111111111111\n");
    assert_eq!(t.read("git-calls"), "git rev-parse --git-common-dir\n");
}

#[test]
fn a_root_check_or_a_builder_pass_lets_main_move() {
    for file in ["local-checks", "builder-checks"] {
        let t = setup(&format!("pp-{file}"));
        passed(&t, file, SHA);
        let (rc, out, err) = push(&t, &main_line(SHA));
        assert_eq!((rc, out.as_str(), err.as_str()), (0, "", ""), "{file}");
        // no userland stage at that commit: no note looked for
        assert_eq!(t.read("git-calls"), format!("git rev-parse --git-common-dir\ngit show {SHA}:Containerfile\n"));
    }
}

#[test]
fn a_pass_for_another_commit_or_a_failed_line_is_not_a_pass() {
    let t = setup("pp-other");
    t.write(
        "repo/.git/local-checks",
        &format!("{SHA2} passed 2026-12-01 root-check\n{SHA} failed 2026-12-01 root-check\n{SHA} passedx\n x{SHA} passed y\n"),
    );
    let (rc, _, err) = push(&t, &main_line(SHA));
    assert_eq!(rc, 1);
    assert!(err.starts_with("pre-push: 111111111111 has not passed check.sh"), "{err}");
}

#[test]
fn other_branches_and_deleting_main_need_no_pass() {
    let t = setup("pp-others");
    let refs = format!("refs/heads/topic {SHA} refs/heads/topic {ZERO}\n(delete) {ZERO} refs/heads/main {SHA}\n\n");
    let (rc, out, err) = push(&t, &refs);
    assert_eq!((rc, out.as_str(), err.as_str()), (0, "", ""));
    let (rc, _, _) = push(&t, "");
    assert_eq!(rc, 0);
}

#[test]
fn a_userland_commit_with_no_gate_record_is_refused() {
    let t = setup("pp-no-note");
    passed(&t, "local-checks", SHA);
    t.write(&format!("cf-{SHA}"), USERLAND);
    let (rc, _, err) = push(&t, &main_line(SHA));
    assert_eq!(rc, 1);
    assert_eq!(err, "pre-push: 111111111111 has no userland record; rerun scripts/root-check.sh 111111111111\n");
    assert_eq!(
        t.read("git-calls"),
        format!("git rev-parse --git-common-dir\ngit show {SHA}:Containerfile\ngit notes --ref=pulsar-userland show {SHA}\n")
    );
}

#[test]
fn the_gates_record_goes_with_main_or_main_stays() {
    let t = setup("pp-note");
    passed(&t, "local-checks", SHA);
    t.write(&format!("cf-{SHA}"), USERLAND);
    t.write(&format!("note-{SHA}"), "fp\n");
    let (rc, _, err) = push(&t, &main_line(SHA));
    assert_eq!(rc, 1);
    assert_eq!(
        err,
        "pre-push: push refs/notes/pulsar-userland with main, or tonight's build won't find the gate's record:\n          git push origin 111111111111:main refs/notes/pulsar-userland\n"
    );
    let refs = format!("{}refs/notes/pulsar-userland {SHA2} refs/notes/pulsar-userland {ZERO}\n", main_line(SHA));
    let (rc, out, err) = push(&t, &refs);
    assert_eq!((rc, out.as_str(), err.as_str()), (0, "", ""));
    // fields split on runs of blanks, as read splits them
    let refs = format!("\n  refs/heads/main\t{SHA}   refs/heads/main {ZERO} more\n");
    let (rc, _, err) = push(&t, &refs);
    assert_eq!(rc, 1);
    assert!(err.starts_with("pre-push: push refs/notes/pulsar-userland with main"), "{err}");
}

#[test]
fn nul_bytes_are_dropped_from_a_note_and_from_stdin_with_bashs_warning() {
    let t = setup("pp-note-nul");
    let me = t.s("repo/scripts/hooks/pre-push");
    passed(&t, "local-checks", SHA);
    t.write(&format!("cf-{SHA}"), USERLAND);
    // a note of NULs is empty, even with the notes ref pushed
    t.write(&format!("note-{SHA}"), "\0\0\n");
    let refs = format!("{}refs/notes/pulsar-userland {SHA2} refs/notes/pulsar-userland {ZERO}\n", main_line(SHA));
    let (rc, _, err) = push(&t, &refs);
    assert_eq!(rc, 1);
    assert_eq!(
        err,
        format!("{me}: line 32: warning: command substitution: ignored null byte in input\npre-push: 111111111111 has no userland record; rerun scripts/root-check.sh 111111111111\n")
    );
    // NULs in what git hands it on stdin
    let (rc, out, err) = push(&t, "refs/heads/x 1\0 refs/heads/x 2\n");
    assert_eq!((rc, out.as_str()), (0, ""));
    assert_eq!(err, format!("{me}: line 19: warning: command substitution: ignored null byte in input\n"));
}

/// The original pipes git show into grep -q under pipefail, and on a
/// Containerfile the size of the real one (68 KB, the userland stage near
/// the top) git usually dies of SIGPIPE first and the check is skipped
/// (273 of 300 runs). The port reads it to the end, so the record is always
/// asked for. Not run against the original, which passes this push most of
/// the time.
#[test]
fn a_large_containerfile_is_still_read_for_its_userland_stage() {
    if dev::originals().is_some() {
        return;
    }
    let t = setup("pp-large");
    passed(&t, "local-checks", SHA);
    let mut cf = USERLAND.to_string();
    while cf.len() < 300_000 {
        cf.push_str("RUN echo a line of the rest of the Containerfile, which goes on\n");
    }
    t.write(&format!("cf-{SHA}"), &cf);
    let (rc, _, err) = push(&t, &main_line(SHA));
    assert_eq!(rc, 1);
    assert!(err.contains("has no userland record"), "{err}");
}

#[test]
fn outside_a_checkout_gits_error_ends_it() {
    let t = setup("pp-no-repo");
    t.stub("git", "#!/bin/sh\necho 'fatal: not a git repository (or any of the parent directories): .git' >&2\nexit 128\n");
    let (rc, out, err) = push(&t, &main_line(SHA));
    assert_eq!((rc, out.as_str(), err.as_str()), (128, "", "fatal: not a git repository (or any of the parent directories): .git\n"));
}
