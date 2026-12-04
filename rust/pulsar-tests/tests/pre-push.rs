// Ported from tests/pre-push.bats.
// scripts/hooks/pre-push: main moves only to a commit with a recorded pass.
// (The hook is a link to scripts/launch, which starts rust/pulsar-launch.)
// Every push here goes to a bare repo in the test's own directory, never to a
// real remote. The hook runs scripts/pulsar-gate, which runs the build
// PULSAR_GATE_BIN names when it is set.

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;
use std::path::PathBuf;
use std::process::Command;

struct Env {
    dir: TmpDir,
    work: PathBuf,
    path: String,
    sha: String,
    common: PathBuf,
}

impl Env {
    // a git with no config of the caller's, in the work tree
    fn git(&self) -> Command {
        let mut c = clean("git", &self.path, self.dir.path());
        c.current_dir(&self.work)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
        launch_env(&mut c);
        c
    }
    fn git_ok(&self, args: &[&str]) -> String {
        let o = run(self.git().args(args));
        assert_eq!(o.status, 0, "git {args:?}: {}", o.output);
        o.output
    }
    fn push(&self, args: &[&str]) -> Out {
        let mut a = vec!["push", "-q", "origin"];
        a.extend_from_slice(args);
        run(self.git().args(&a))
    }
    fn remote_main(&self) -> String {
        let o = run(self.git().args(["--git-dir=../remote.git", "rev-parse", "-q", "--verify", "refs/heads/main"]));
        if o.status == 0 {
            o.output
        } else {
            String::new()
        }
    }
    fn record(&self, file: &str, line: &str) {
        write(&self.common.join(file), &format!("{line}\n"));
    }
    // A commit with a userland stage also needs the gate's fingerprint of it
    // (a git note), pushed with main: the nightly builds nothing without it.
    fn userland_commit(&mut self) {
        write(&self.work.join("Containerfile"), "ARG FEDORA_VERSION=45\nFROM scratch AS userland\nCOPY a /a\n");
        self.git_ok(&["add", "Containerfile"]);
        self.git_ok(&["commit", "-q", "-m", "userland"]);
        self.sha = self.git_ok(&["rev-parse", "HEAD"]);
        let f = self.common.join("local-checks");
        let mut s = read(&f);
        s.push_str(&format!("{} passed 2026-12-01T00:00:00+00:00 root-check\n", self.sha));
        write(&f, &s);
    }
}

fn setup() -> Env {
    let dir = TmpDir::new();
    let hooks = repo().join("scripts/hooks");
    let bin = dir.join("tools");
    // git, the shell the hook and scripts/pulsar-gate run in, and the tools
    // pulsar-gate's own build key reads with
    let mut tools = vec![
        "git", "bash", "sh", "env", "cat", "grep", "sed", "find", "sort", "sha256sum", "mkdir", "dirname", "basename",
        "head", "tr", "cut",
    ];
    tools.extend_from_slice(LAUNCH_TOOLS);
    links(&bin, &tools);
    let path = format!("{}", bin.display());
    let mut e = Env { work: dir.join("work"), dir, path, sha: String::new(), common: PathBuf::new() };
    let o = run(e.git().current_dir(e.dir.path()).args(["init", "-q", "--bare", "remote.git"]));
    assert_eq!(o.status, 0, "{}", o.output);
    let o = run(e.git().current_dir(e.dir.path()).args(["init", "-q", "-b", "main", "work"]));
    assert_eq!(o.status, 0, "{}", o.output);
    e.git_ok(&["config", "core.hooksPath", hooks.to_str().expect("utf-8")]);
    e.git_ok(&["remote", "add", "origin", "../remote.git"]);
    e.git_ok(&["commit", "-q", "--allow-empty", "-m", "one"]);
    e.sha = e.git_ok(&["rev-parse", "HEAD"]);
    let common = e.git_ok(&["rev-parse", "--git-common-dir"]);
    e.common = e.work.join(common);
    e
}

#[test]
fn pre_push_main_refuses_a_commit_nothing_has_passed() {
    let e = setup();
    let o = e.push(&["HEAD:main"]);
    assert_ne!(o.status, 0);
    assert!(o.has("has not passed check.sh"), "{}", o.output);
    assert!(o.has(&format!("scripts/root-check.sh {}", &e.sha[..12])), "{}", o.output);
    assert_eq!(e.remote_main(), "");
}

#[test]
fn pre_push_a_root_check_pass_lets_main_move() {
    let e = setup();
    e.record("local-checks", &format!("{} passed 2026-11-26T00:00:00+00:00 root-check", e.sha));
    let o = e.push(&["HEAD:main"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(e.remote_main(), e.sha);
}

#[test]
fn pre_push_a_builder_pass_still_counts() {
    let e = setup();
    e.record("builder-checks", &format!("{} passed 2026-11-26T00:00:00+00:00", e.sha));
    let o = e.push(&["HEAD:main"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(e.remote_main(), e.sha);
}

#[test]
fn pre_push_a_pass_for_another_commit_does_not() {
    let e = setup();
    e.record("local-checks", &format!("{} passed 2026-11-26T00:00:00+00:00 root-check", e.sha));
    e.git_ok(&["commit", "-q", "--allow-empty", "-m", "two"]);
    let o = e.push(&["HEAD:main"]);
    assert_ne!(o.status, 0);
    assert_eq!(e.remote_main(), "");
}

#[test]
fn pre_push_a_failed_line_is_not_a_pass() {
    let e = setup();
    e.record("local-checks", &format!("{} failed 2026-11-26T00:00:00+00:00 root-check", e.sha));
    let o = e.push(&["HEAD:main"]);
    assert_ne!(o.status, 0);
    assert_eq!(e.remote_main(), "");
}

#[test]
fn pre_push_other_branches_need_no_pass() {
    let e = setup();
    let o = e.push(&["HEAD:refs/heads/topic"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let o = run(e.git().args(["--git-dir=../remote.git", "rev-parse", "refs/heads/topic"]));
    assert_eq!(o.output, e.sha);
}

#[test]
fn pre_push_a_userland_commit_with_no_gate_record_is_refused() {
    let mut e = setup();
    e.userland_commit();
    let o = e.push(&["HEAD:main"]);
    assert!(o.status != 0 && o.has("has no userland record"), "{}", o.output);
    assert_eq!(e.remote_main(), "");
}

#[test]
fn pre_push_the_gate_s_record_goes_with_main_or_main_stays() {
    let mut e = setup();
    e.userland_commit();
    e.git_ok(&["notes", "--ref=pulsar-userland", "add", "-m", "fp", "HEAD"]);
    let o = e.push(&["HEAD:main"]);
    assert!(o.status != 0 && o.has("push refs/notes/pulsar-userland with main"), "{}", o.output);
    assert_eq!(e.remote_main(), "");
    let o = e.push(&["HEAD:main", "refs/notes/pulsar-userland"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(e.remote_main(), e.sha);
    let o = run(e.git().args(["--git-dir=../remote.git", "notes", "--ref=pulsar-userland", "show", &e.sha]));
    assert_eq!(o.output, "fp");
}
