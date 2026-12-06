//! git.rs's own tests, on repositories laid out by hand as git lays them
//! out (the toolchain image has no git): a checkout, a linked worktree
//! inside it and one outside, a submodule's .git file, and each pointer
//! bent the ways an agent could bend it. No test runs git: what ugit and
//! undo_top would run is read off the command they built (its program,
//! variables and arguments). What git then does with it is the suite's, on
//! real git (rust/pulsar-tests/tests/pulsar). The PATH is a folder of links
//! to the tools the checks run, never /usr/bin or /bin.

use super::*;
use std::fs;
use crate::tests::test_path;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

fn real(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn w(p: &Path, text: &str) {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(p, text).unwrap();
}

/// A checkout at <t>/r and a linked worktree at <wt> named <name>, laid out
/// as `git worktree add` lays them out (relative=false).
fn checkout(t: &Path) -> PathBuf {
    let r = t.join("r");
    fs::create_dir_all(r.join(".git/worktrees")).unwrap();
    w(&r.join(".git/HEAD"), "ref: refs/heads/main\n");
    r
}

fn worktree(r: &Path, wt: &Path, name: &str) -> PathBuf {
    let gd = r.join(".git/worktrees").join(name);
    fs::create_dir_all(wt).unwrap();
    w(&wt.join(".git"), &format!("gitdir: {}\n", s(&gd)));
    w(&gd.join("commondir"), "../..\n");
    w(&gd.join("gitdir"), &format!("{}\n", s(&wt.join(".git"))));
    w(&gd.join("HEAD"), "ref: refs/heads/x\n");
    gd
}

fn pair(a: &Path, b: &Path) -> Option<(OsString, OsString)> {
    Some((a.as_os_str().to_owned(), b.as_os_str().to_owned()))
}

#[test]
fn worktree_dirs_names_a_linked_worktree_wherever_it_is() {
    test_path();
    let td = tempfile::Builder::new().prefix("git-wt").tempdir().unwrap();
    let t = real(td.path());
    let r = checkout(&t);
    let inside = r.join(".worktrees/a");
    let gd = worktree(&r, &inside, "a");
    assert_eq!(worktree_dirs(&inside), pair(&r.join(".git"), &gd));
    let outside = t.join("x");
    let gd2 = worktree(&r, &outside, "x");
    assert_eq!(worktree_dirs(&outside), pair(&r.join(".git"), &gd2));
    // a relative gitdir: in .git, and a relative commondir, as git writes them
    w(&outside.join(".git"), "gitdir: ../r/.git/worktrees/x\n");
    assert_eq!(worktree_dirs(&outside), pair(&r.join(".git"), &gd2));
    // the checkout itself is not a linked worktree, nor a plain folder
    assert_eq!(worktree_dirs(&r), None);
    assert_eq!(worktree_dirs(&t), None);
}

#[test]
fn worktree_dirs_takes_no_worktree_whose_pointers_were_bent() {
    test_path();
    let td = tempfile::Builder::new().prefix("git-wt-bent").tempdir().unwrap();
    let t = real(td.path());
    let r = checkout(&t);
    let wt = t.join("x");
    let gd = worktree(&r, &wt, "x");
    assert!(worktree_dirs(&wt).is_some());
    // the back pointer names another folder
    w(&gd.join("gitdir"), &format!("{}\n", s(&t.join("elsewhere/.git"))));
    assert_eq!(worktree_dirs(&wt), None, "back pointer elsewhere");
    w(&gd.join("gitdir"), "");
    assert_eq!(worktree_dirs(&wt), None, "back pointer empty");
    w(&gd.join("gitdir"), &format!("{}\n", s(&wt.join(".git"))));
    // commondir pointed at a repository the agent made
    let evil = t.join("evil.git");
    fs::create_dir_all(evil.join("worktrees")).unwrap();
    w(&gd.join("commondir"), &format!("{}\n", s(&evil)));
    assert_eq!(worktree_dirs(&wt), None, "commondir elsewhere");
    w(&gd.join("commondir"), "../..\n");
    // the gitdir not under <common>/worktrees
    let stray = t.join("stray/worktrees/x");
    fs::create_dir_all(&stray).unwrap();
    w(&stray.join("commondir"), &format!("{}\n", s(&r.join(".git"))));
    w(&stray.join("gitdir"), &format!("{}\n", s(&wt.join(".git"))));
    w(&wt.join(".git"), &format!("gitdir: {}\n", s(&stray)));
    assert_eq!(worktree_dirs(&wt), None, "gitdir outside the common worktrees");
    w(&wt.join(".git"), &format!("gitdir: {}\n", s(&gd)));
    // .git a link to a good one
    fs::rename(wt.join(".git"), t.join("dotgit")).unwrap();
    symlink(t.join("dotgit"), wt.join(".git")).unwrap();
    assert_eq!(worktree_dirs(&wt), None, ".git a link");
    fs::remove_file(wt.join(".git")).unwrap();
    fs::rename(t.join("dotgit"), wt.join(".git")).unwrap();
    // no "gitdir: " line
    w(&wt.join(".git"), &format!("{}\n", s(&gd)));
    assert_eq!(worktree_dirs(&wt), None, "no gitdir: prefix");
    w(&wt.join(".git"), &format!("gitdir: {}\n", s(&gd)));
    // the main checkout's .git a link
    fs::rename(r.join(".git"), t.join("main-git")).unwrap();
    symlink(t.join("main-git"), r.join(".git")).unwrap();
    assert_eq!(worktree_dirs(&wt), None, "main .git a link");
    fs::remove_file(r.join(".git")).unwrap();
    fs::rename(t.join("main-git"), r.join(".git")).unwrap();
    assert_eq!(worktree_dirs(&wt), pair(&r.join(".git"), &gd));
    // named with a trailing slash, the back pointer doesn't match: as bash compares
    assert_eq!(worktree_dirs(format!("{}/", s(&wt))), None);
}

#[test]
fn worktree_main_only_for_a_worktree_inside_its_checkout() {
    test_path();
    let td = tempfile::Builder::new().prefix("git-wt-main").tempdir().unwrap();
    let t = real(td.path());
    let r = checkout(&t);
    let inside = r.join(".worktrees/a");
    let gd = worktree(&r, &inside, "a");
    assert_eq!(worktree_main(&inside), pair(&r, &gd));
    let outside = t.join("x");
    worktree(&r, &outside, "x");
    assert_eq!(worktree_main(&outside), None);
    // a sibling whose name starts with the checkout's is not inside it
    let sib = t.join("r2");
    worktree(&r, &sib, "r2");
    assert_eq!(worktree_main(&sib), None);
}

#[test]
fn ugit_dirs_names_the_repository_from_the_files() {
    test_path();
    let td = tempfile::Builder::new().prefix("git-dirs").tempdir().unwrap();
    let t = real(td.path());
    let r = checkout(&t);
    // a plain checkout: its own .git, a planted .git/commondir not followed
    let evil = t.join("evil.git");
    fs::create_dir_all(&evil).unwrap();
    w(&r.join(".git/commondir"), &format!("{}\n", s(&evil)));
    assert_eq!(ugit_dirs(&r), pair(&r.join(".git"), &r.join(".git")));
    // a linked worktree: its own git directory and the common one
    let wt = t.join("x");
    let gd = worktree(&r, &wt, "x");
    assert_eq!(ugit_dirs(&wt), pair(&gd, &r.join(".git")));
    // a submodule's .git file: that folder alone
    let sub = t.join("sub");
    let modgd = r.join(".git/modules/sub");
    fs::create_dir_all(&modgd).unwrap();
    w(&sub.join(".git"), "gitdir: ../r/.git/modules/sub\n");
    assert_eq!(ugit_dirs(&sub), pair(&modgd, &modgd));
    // .git a file naming a file, or a link, or nothing at all: none
    w(&sub.join(".git"), &format!("gitdir: {}\n", s(&r.join(".git/HEAD"))));
    assert_eq!(ugit_dirs(&sub), None);
    fs::remove_file(sub.join(".git")).unwrap();
    symlink(r.join(".git"), sub.join(".git")).unwrap();
    assert_eq!(ugit_dirs(&sub), None, ".git a link to a repository");
    assert_eq!(ugit_dirs(t.join("none")), None);
    // a sub-folder's own .git is not taken for the project's
    fs::create_dir_all(t.join("p/inner/.git")).unwrap();
    assert_eq!(ugit_dirs(t.join("p")), None);
}

/// What a command would run: git, the three variables as the command sets
/// them (unset: empty), then its arguments, one a line. Nothing is run.
fn built(c: &Command) -> Vec<String> {
    assert_eq!(c.get_program(), "git");
    let var = |k: &str| {
        c.get_envs().find(|(n, _)| *n == OsStr::new(k)).and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned())).unwrap_or_default()
    };
    let mut r: Vec<String> = ["GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE"].iter().map(|k| format!("{k}={}", var(k))).collect();
    r.extend(c.get_args().map(|a| a.to_string_lossy().into_owned()));
    r
}

#[test]
fn ugit_builds_git_with_the_repository_named_and_everything_that_runs_a_command_off() {
    test_path();
    let td = tempfile::Builder::new().prefix("git-ugit").tempdir().unwrap();
    let t = real(td.path());
    let r = checkout(&t);
    let c = ugit(&r, ["status", "--porcelain"]).unwrap();
    let mut want = vec![
        format!("GIT_DIR={}", s(&r.join(".git"))),
        format!("GIT_COMMON_DIR={}", s(&r.join(".git"))),
        format!("GIT_WORK_TREE={}", s(&r)),
        "-C".into(),
        s(&r),
    ];
    want.extend(UGIT_SAFE.iter().map(|a| a.to_string()));
    want.extend(["status".into(), "--porcelain".into()]);
    assert_eq!(built(&c), want);
    assert!(UGIT_SAFE.windows(2).any(|p| p == ["-c", "core.fsmonitor=false"]));
    assert!(UGIT_SAFE.windows(2).any(|p| p == ["-c", "core.hooksPath=/dev/null"]));
    assert_eq!(UGIT_SAFE.len(), 20);
    // no repository: no command, 128
    assert_eq!(ugit(t.join("none"), ["status"]).err(), Some(128));
    assert_eq!(not_a_repository("/x y"), "fatal: not a git repository: /x y\n");
}

#[test]
fn undo_top_asks_git_with_ugits_options_and_names_no_repository_for_it() {
    let c = undo_top_git(OsStr::new("/some/dir"));
    let mut want = vec!["GIT_DIR=".to_string(), "GIT_COMMON_DIR=".into(), "GIT_WORK_TREE=".into(), "-C".into(), "/some/dir".into()];
    want.extend(UGIT_SAFE.iter().map(|a| a.to_string()));
    want.extend(["rev-parse".into(), "--show-toplevel".into()]);
    assert_eq!(built(&c), want);
}
