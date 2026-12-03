//! builder-check with stand-ins for ssh, git and date: the branch pushed and
//! deleted, the unit started and followed, the retry on a builder whose
//! network never came up, and the record. Nothing reaches a host.

mod common;
use common::T;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

const GIT: &str = r#"#!/bin/sh
echo "git $*" >> "$T/git-calls"
case "$1 $2" in
  "rev-parse --verify") echo "$SHA" ;;
  "rev-parse --git-common-dir") echo .git ;;
  "diff --quiet") exit 0 ;;
  "push -q") exit "${PUSH_RC:-0}" ;;
esac
"#;

/// ssh: the unit's invocation id changes once it starts; it runs for one
/// look, then ends with $RESULT (the first run's with $FIRST, if set)
const SSH: &str = r#"#!/bin/sh
cmd=$6
echo "ssh $*" >> "$T/ssh-calls"
n=$(cat "$T/starts" 2>/dev/null || echo 0)
case "$cmd" in
  "systemctl show -p InvocationID --value "*) [ "$n" = 0 ] && echo old || echo "run$n" ;;
  "sudo -n systemctl reset-failed "*) echo $((n + 1)) > "$T/starts" ; rm -f "$T/looked" ;;
  "systemctl show -p ActiveState --value "*) if [ -f "$T/looked" ]; then echo inactive; else touch "$T/looked"; echo active; fi ;;
  "sudo -n journalctl "*) if [ "$n" = 1 ] && [ -n "${FIRST:-}" ]; then printf 'booting\nsecrets not delivered\n'; else printf 'booting\nchecks passed\n'; fi ;;
  "systemctl show -p Result --value "*) if [ "$n" = 1 ] && [ -n "${FIRST:-}" ]; then echo "$FIRST"; else echo "$RESULT"; fi ;;
esac
"#;

fn setup(name: &str) -> T {
    let t = T::new(name);
    t.stub("git", GIT);
    t.stub("ssh", SSH);
    t.stub("date", "#!/bin/sh\necho 2026-12-03T00:00:00+00:00\n");
    t.stub("sleep", "#!/bin/sh\nexit 0\n");
    t.link("mktemp");
    std::fs::create_dir_all(t.p("repo/.git")).unwrap();
    t
}

fn run(t: &T, extra: &[(&str, &str)]) -> (i32, String, String) {
    let repo = t.s("repo");
    let tt = t.s("");
    let mut env = vec![("PULSAR_GATE_REPO", repo.as_str()), ("SHA", SHA), ("T", tt.as_str()), ("HELIOS_HOST", "helios-test")];
    env.extend_from_slice(extra);
    t.run(&["builder-check"], "repo", &env)
}

#[test]
fn a_passing_builder_is_recorded_and_its_branch_deleted() {
    let t = setup("bc-pass");
    let (rc, out, err) = run(&t, &[("RESULT", "success")]);
    assert_eq!(rc, 0, "{out}{err}");
    let unit = format!("pulsar-check@{SHA}.service");
    assert_eq!(
        out,
        format!(
            "pushing 0123456789ab to check/0123456789ab, where the builder clones it from\n\
             started {unit} on helios-test; a builder takes about five minutes to boot\n\
             booting\nchecks passed\nbuilder check: 0123456789ab PASSED\n"
        )
    );
    assert_eq!(err, "");
    assert_eq!(t.read("repo/.git/builder-checks"), format!("{SHA} passed 2026-12-03T00:00:00+00:00\n"));
    assert_eq!(
        t.read("git-calls"),
        format!(
            "git rev-parse --verify HEAD^{{commit}}\ngit rev-parse --git-common-dir\ngit diff --quiet HEAD\n\
             git push -q origin {SHA}:refs/heads/check/0123456789ab\ngit push -q origin :refs/heads/check/0123456789ab\n"
        )
    );
    let ssh = t.read("ssh-calls");
    assert!(ssh.starts_with(&format!(
        "ssh -o BatchMode=yes -o ConnectTimeout=15 helios-test systemctl show -p InvocationID --value {unit}\n\
         ssh -o BatchMode=yes -o ConnectTimeout=15 helios-test sudo -n systemctl reset-failed {unit} 2>/dev/null; sudo -n systemctl start --no-block {unit}\n"
    )), "{ssh}");
    assert!(ssh.contains("sudo -n journalctl -q -o cat _SYSTEMD_INVOCATION_ID=run1\n"), "{ssh}");
}

#[test]
fn a_builder_whose_network_never_came_up_is_tried_once_more() {
    let t = setup("bc-retry");
    let (rc, out, err) = run(&t, &[("RESULT", "success"), ("FIRST", "exit-code")]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains("the builder never came up on the network; trying once more on a fresh one\n"), "{out}");
    assert!(t.read("ssh-calls").contains("_SYSTEMD_INVOCATION_ID=run2"));
}

#[test]
fn a_failed_builder_fails_and_records_nothing() {
    let t = setup("bc-fail");
    let (rc, _, err) = run(&t, &[("RESULT", "exit-code")]);
    assert_eq!((rc, err.as_str()), (1, "builder check: 0123456789ab FAILED (exit-code)\n"));
    assert_eq!(t.read("repo/.git/builder-checks"), "");
    assert!(t.read("git-calls").ends_with("git push -q origin :refs/heads/check/0123456789ab\n"));
}

#[test]
fn a_push_that_fails_could_not_run_and_leaves_no_branch_to_delete() {
    let t = setup("bc-push");
    let (rc, _, err) = run(&t, &[("RESULT", "success"), ("PUSH_RC", "1")]);
    assert_eq!((rc, err.as_str()), (2, "could not push check/0123456789ab\n"));
    assert_eq!(t.read("git-calls").matches("git push").count(), 1);
}
