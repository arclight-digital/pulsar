//! setup (the mirror and what it pins) and hook (the policy in the
//! mirror's pre-receive), against a stand-in git. The bats file's cases
//! with real git: tests/agent-gate.bats.

mod common;
use common::*;
use std::os::unix::fs::PermissionsExt;

const ZERO: &str = "0000000000000000000000000000000000000000";

#[test]
fn usage() {
    let e = Env::new("usage");
    for args in [&[][..], &["serve", "x"], &["frob"], &["setup", "a", "b"], &["gh"]] {
        let r = e.run(e.cmd(args, &e.dir), "");
        assert_eq!(r.code, 2, "{args:?}");
        assert_eq!(
            r.stderr,
            "usage: pulsar-agent-gate serve <socket> <mirror> | connect <socket> <service> <remote> | setup <mirror> <project> <hook-cmd> | hook\n"
        );
    }
}

#[test]
fn setup_pins_the_remotes_that_are_safe_and_writes_the_hook() {
    let e = Env::new("setup");
    let t = e.dir.display().to_string();
    add_config(&e.project, "remote.origin.url", "/up.git");
    add_config(&e.project, &format!("remote.--upload-pack=touch {t}/pwned1.url"), "/u2.git");
    add_config(&e.project, "remote.second.url", "--upload-pack=touch x;");
    add_config(&e.project, "remote.third.url", "ext::sh -c touch% x");
    add_config(&e.project, "remote.fourth.url", "fd::7");
    e.file("ls-remote", "ref: refs/heads/main\tHEAD\n1234\tHEAD\n");
    let mirror = e.dir.join("gates/deep/m.git");
    let r = e.run(e.cmd(&["setup", mirror.to_str().unwrap(), e.project.to_str().unwrap(), "/usr/libexec/gate"], &e.dir), "");
    assert_eq!(r.code, 0, "{}", r.stderr);
    let refused = |n: &str| {
        format!("pulsar-agent-gate: not pinning the remote '{n}': its name or URL could be taken for an option or a command\n")
    };
    // a subsection with a space in it is cut at the space
    assert_eq!(r.stderr, [refused("--upload-pack=touch"), refused("second"), refused("third"), refused("fourth")].concat());
    assert_eq!(
        config(&mirror),
        format!(
            "pulsar.project\t{}\npulsar.push\ton\nremote.origin.url\t/up.git\npulsar.defaultBranch.origin\tmain\n",
            e.project.display()
        )
    );
    // only the pinned remote is ever asked anything
    let calls = e.calls();
    assert_eq!(calls.matches("ls-remote").count(), 1, "{calls}");
    assert!(calls.contains("ls-remote --symref -- /up.git HEAD\n"), "{calls}");
    let hook = mirror.join("hooks/pre-receive");
    assert_eq!(std::fs::read_to_string(&hook).unwrap(), "#!/bin/sh\nexec /usr/libexec/gate hook\n");
    assert_eq!(std::fs::metadata(&hook).unwrap().permissions().mode() & 0o777, 0o755);
    // the folder the mirror is made in is the user's alone
    assert_eq!(std::fs::metadata(e.dir.join("gates/deep")).unwrap().permissions().mode() & 0o777, 0o700);
}

#[test]
fn setup_leaves_a_mirror_that_is_there_alone() {
    let e = Env::new("setup-again");
    e.mirror_with(&[("remote.origin.url", "/up.git")]);
    add_config(&e.project, "remote.origin.url", "/elsewhere.git");
    let r = e.run(e.cmd(&["setup", e.mirror.to_str().unwrap(), e.project.to_str().unwrap(), "g"], &e.dir), "");
    assert_eq!(r.code, 0);
    assert_eq!(e.calls(), "");
    assert_eq!(config(&e.mirror), "remote.origin.url\t/up.git\n");
}

#[test]
fn setup_says_when_there_is_nothing_to_push_to() {
    let e = Env::new("setup-none");
    let r = e.run(e.cmd(&["setup", e.mirror.to_str().unwrap(), e.project.to_str().unwrap(), "g"], &e.dir), "");
    assert_eq!(r.code, 0);
    assert_eq!(r.stderr, format!("pulsar-agent-gate: {} has no remotes; nothing to push to\n", e.project.display()));
}

#[test]
fn setup_that_git_fails_exits_1() {
    let e = Env::new("setup-fail");
    // a mirror path whose folder can't be made
    std::fs::write(e.dir.join("file"), "").unwrap();
    let r = e.run(e.cmd(&["setup", e.dir.join("file/m.git").to_str().unwrap(), e.project.to_str().unwrap(), "g"], &e.dir), "");
    assert_eq!(r.code, 1);
    assert!(!e.calls().contains("init"));
    // the folder mkdir failed on
    assert!(
        r.stderr.ends_with(&format!("\n{}: File exists (os error 17)\n", e.dir.join("file").display())),
        "{}",
        r.stderr
    );
}

#[test]
fn what_setup_could_not_do_is_said_in_one_line() {
    let e = Env::new("setup-crash");
    let setup = |mirror: &str, project: &str| {
        e.run(e.cmd(&["setup", mirror, project, "g"], &e.dir), "")
    };
    let m = e.dir.join("m.git");
    // a project folder that isn't there names the folder, not git
    let r = setup(m.to_str().unwrap(), "/nonexistent-pag");
    assert_eq!((r.code, r.stderr.as_str()), (1, "/nonexistent-pag: No such file or directory (os error 2)\n"));
    // a mirror with no folder part
    let r = setup("m2.git", e.project.to_str().unwrap());
    assert_eq!(r.stderr, "pulsar-agent-gate: ".to_string() + e.project.to_str().unwrap() + " has no remotes; nothing to push to\nm2.git: a mirror needs a folder to go in\n");
    // a git that fails where its exit is checked
    let real = e.stub.join("stub-git");
    std::fs::rename(e.stub.join("bin/git"), &real).unwrap();
    std::fs::write(e.stub.join("bin/git"), format!("#!/bin/sh\n[ \"$1\" = init ] && exit 3\nexec {} \"$@\"\n", real.display()))
        .unwrap();
    std::fs::set_permissions(e.stub.join("bin/git"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let r = setup(m.to_str().unwrap(), e.project.to_str().unwrap());
    assert_eq!(r.code, 1);
    assert!(
        r.stderr.ends_with(&format!(
            "\ngit init --quiet --bare {}: exit status 3\n",
            m.display()
        )),
        "{}",
        r.stderr
    );
    // and git that isn't there at all (the PATH holds the stand-ins only)
    std::fs::remove_file(e.stub.join("bin/git")).unwrap();
    let r = setup(m.to_str().unwrap(), e.project.to_str().unwrap());
    assert_eq!((r.code, r.stderr.as_str()), (1, "git config --get-regexp ^remote\\..*\\.url$: No such file or directory (os error 2)\n"));
}

fn hook(e: &Env, policy: Option<&str>, default: Option<&str>, lines: &str) -> Run {
    let mut cfg = vec![("remote.origin.url", "/up.git")];
    if let Some(p) = policy {
        cfg.push(("pulsar.push", p));
    }
    if let Some(d) = default {
        cfg.push(("pulsar.defaultBranch.origin", d));
    }
    e.mirror_with(&cfg);
    let mut c = e.cmd(&["hook"], &e.mirror);
    c.env("PULSAR_GATE_REMOTE", "origin")
        .env("PULSAR_GATE_PUSHED", e.dir.join("pushed"))
        .env("GIT_QUARANTINE_PATH", "/quarantine");
    e.run(c, lines)
}

fn pushed(e: &Env) -> String {
    std::fs::read_to_string(e.dir.join("pushed")).unwrap_or_default()
}

#[test]
fn a_fast_forward_goes_upstream_as_the_user_and_is_noted() {
    let e = Env::new("hook-ff");
    let r = hook(&e, None, Some("main"), "aaaa bbbb refs/heads/main\n0000 cccc refs/heads/new\n");
    assert_eq!(r.code, 0, "{}", r.stderr);
    let calls = e.calls();
    assert!(calls.contains("merge-base --is-ancestor aaaa bbbb\n"), "{calls}");
    // a new branch (old all zeros) has nothing to be an ancestor of
    assert!(!calls.contains("merge-base --is-ancestor 0000"), "{calls}");
    assert!(calls.contains("push --atomic --no-verify -- origin bbbb:refs/heads/main cccc:refs/heads/new\nquarantine=unset\n"), "{calls}");
    assert_eq!(r.stderr, "pulsar gate: To upstream\npulsar gate:  * [new branch] pushed\n");
    assert_eq!(pushed(&e), "origin\trefs/heads/main\norigin\trefs/heads/new\n");
}

#[test]
fn force_push_delete_and_tags_are_refused_and_nothing_goes() {
    let e = Env::new("hook-refuse");
    e.file("not-ancestor", "");
    let r = hook(
        &e,
        None,
        Some("main"),
        &format!("aaaa bbbb refs/heads/main\naaaa {ZERO} refs/heads/gone\n{ZERO} cccc refs/tags/v1\n{ZERO} dddd refs/heads/ok\n"),
    );
    assert_eq!(r.code, 1);
    assert_eq!(
        r.stderr,
        "pulsar gate: refs/heads/main: force-push is not allowed from the sandbox\n\
         pulsar gate: refs/heads/gone: deleting a branch is not allowed from the sandbox\n\
         pulsar gate: refs/tags/v1: only branches can be pushed from the sandbox, not tags\n"
    );
    assert!(!e.calls().contains("push --atomic"));
    assert_eq!(pushed(&e), "");
}

#[test]
fn push_off_refuses_everything_and_says_how_to_turn_it_on() {
    let e = Env::new("hook-off");
    let r = hook(&e, Some("off"), Some("main"), "aaaa bbbb refs/heads/work\n");
    assert_eq!(r.code, 1);
    assert_eq!(
        r.stderr,
        "pulsar gate: refs/heads/work: pushing is off for this project (on the host: pulsar agent sandbox push on)\n"
    );
    assert!(!e.calls().contains("push --atomic"));
}

#[test]
fn push_branches_keeps_the_default_branch_for_the_user() {
    let e = Env::new("hook-branches");
    let r = hook(&e, Some("branches"), Some("main"), "aaaa bbbb refs/heads/main\n");
    assert_eq!(r.code, 1);
    assert_eq!(r.stderr, "pulsar gate: refs/heads/main: this project only allows pushing to other branches (push = branches)\n");
    let e = Env::new("hook-branches-ok");
    let r = hook(&e, Some("branches"), Some("main"), "aaaa bbbb refs/heads/work\n");
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(pushed(&e), "origin\trefs/heads/work\n");
}

#[test]
fn push_branches_without_a_known_default_asks_the_remote_and_holds_everything_until_it_answers() {
    let e = Env::new("hook-nodefault");
    let r = hook(&e, Some("branches"), None, "aaaa bbbb refs/heads/work\n");
    assert_eq!(r.code, 1);
    assert_eq!(
        r.stderr,
        "pulsar gate: refs/heads/work: push = branches, and the remote's default branch couldn't be found to keep it safe; nothing was pushed\n"
    );
    assert!(e.calls().contains("ls-remote --symref -- /up.git HEAD\n"));
    assert!(!e.calls().contains("push --atomic"));

    let e = Env::new("hook-asked");
    e.file("ls-remote", "ref: refs/heads/trunk\tHEAD\n");
    let r = hook(&e, Some("branches"), None, "aaaa bbbb refs/heads/trunk\n");
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("only allows pushing to other branches"), "{}", r.stderr);
    assert!(config(&e.mirror).ends_with("pulsar.defaultBranch.origin\ttrunk\n"));
}

#[test]
fn a_failed_upstream_push_passes_its_status_through_and_notes_nothing() {
    let e = Env::new("hook-fail");
    e.file("push-status", "1");
    let r = hook(&e, None, Some("main"), "aaaa bbbb refs/heads/work\n");
    assert_eq!(r.code, 1);
    assert_eq!(pushed(&e), "");
}

#[test]
fn a_ref_line_that_is_not_three_words_stops_the_push() {
    let e = Env::new("hook-bad");
    let r = hook(&e, None, Some("main"), "aaaa bbbb refs/heads/a\naaaa refs/heads/b\n");
    assert_eq!(r.code, 1);
    assert!(!e.calls().contains("push --atomic"));
    assert_eq!(r.stderr, "pulsar gate: not a ref update as git writes one: aaaa refs/heads/b\n");
    // more words, a blank line, two spaces, a tab, or a name with any kind
    // of space in it: the same, and nothing is pushed
    for line in ["a b c d", "", " bbbb refs/heads/a", "aaaa  bbbb refs/heads/a", "aaaa bbbb\trefs/heads/a", "aaaa bbbb refs/heads/a\u{a0}b", "aaaa bbbb refs/heads/a\u{2028}b"] {
        let r = hook(&e, None, Some("main"), &format!("{line}\n"));
        assert_eq!((r.code, r.stderr), (1, format!("pulsar gate: not a ref update as git writes one: {line}\n")), "{line:?}");
        assert!(!e.calls().contains("push --atomic"), "{line:?}");
    }
}

#[test]
fn a_branch_name_that_is_not_utf8_is_not_recorded_as_pushed() {
    use std::io::Write;
    use std::process::Stdio;
    let e = Env::new("hook-bytes");
    e.mirror_with(&[("remote.origin.url", "/up.git"), ("pulsar.defaultBranch.origin", "main")]);
    let mut c = e.cmd(&["hook"], &e.mirror);
    c.env("PULSAR_GATE_REMOTE", "origin").env("PULSAR_GATE_PUSHED", e.dir.join("pushed"));
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"0000 cccc refs/heads/caf\xe9\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).ends_with("pulsar gate: refs/heads/caf\u{fffd} is not UTF-8, so it is not recorded as pushed\n"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(pushed(&e), "");
}

#[test]
fn nothing_to_push_is_fine() {
    let e = Env::new("hook-empty");
    let r = hook(&e, None, Some("main"), "");
    assert_eq!(r.code, 0);
    assert!(!e.calls().contains("push --atomic"));
}
