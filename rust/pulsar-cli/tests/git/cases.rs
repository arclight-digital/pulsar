//! src/git.rs's tests (cli/lib/git.sh's helpers), each named after the
//! tests/pulsar.bats case whose fixture it builds. git.sh has no command of
//! its own, so these run the helpers in the test binary rather than the
//! `pulsar` program: they are a module of the binary's own tests, kept here
//! beside tests/cli.rs (a file under tests/git/ is not a test of its own).
//!
//! The repositories are made from files, the way git writes them, with no
//! git: the toolchain image has none. git itself is a stand-in that prints
//! the environment and arguments it was run with. The process's PATH, set
//! once for every case, is that stand-in's folder and a folder of links to
//! exactly the tools the helpers and the stand-in run (head, realpath,
//! basename, dirname, sh, cat), never /usr/bin or /bin; nothing dumps core.

use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

const TOOLS: &[&str] = &["head", "realpath", "basename", "dirname", "sh", "cat"];

/// git, stand-in: what it was run with, on stdout. A folder (-C) holding
/// `git-fails` is no repository: git's complaint and 128.
const GIT: &str = r#"#!/bin/sh
d=
[ "$1" = -C ] && d=$2
if [ -e "$d/git-fails" ]; then echo "fatal: not a git repository (stand-in)" >&2; exit 128; fi
printf 'GIT_DIR=%s\n' "${GIT_DIR-<unset>}"
printf 'GIT_COMMON_DIR=%s\n' "${GIT_COMMON_DIR-<unset>}"
printf 'GIT_WORK_TREE=%s\n' "${GIT_WORK_TREE-<unset>}"
printf 'GIT_INDEX_FILE=%s\n' "${GIT_INDEX_FILE-<unset>}"
for a; do printf 'arg=%s\n' "$a"; done
printf '\n\n'
"#;

static N: AtomicU32 = AtomicU32::new(0);

/// The stand-ins and tools, on the process's PATH, once; no core dumps.
fn base() -> &'static PathBuf {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| {
        let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) };
        let tmp = fs::canonicalize(std::env::temp_dir()).unwrap();
        let b = tmp.join(format!("pulsar-cli-git.{}", std::process::id()));
        let _ = fs::remove_dir_all(&b);
        fs::create_dir_all(b.join("stub")).unwrap();
        fs::create_dir_all(b.join("tools")).unwrap();
        for t in TOOLS {
            let p = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(t)).find(|p| p.exists());
            if let Some(p) = p {
                std::os::unix::fs::symlink(p, b.join("tools").join(t)).unwrap();
            }
        }
        let g = b.join("stub/git");
        fs::write(&g, GIT).unwrap();
        fs::set_permissions(&g, fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", format!("{}:{}", b.join("stub").display(), b.join("tools").display()));
        // gone when the test binary exits
        extern "C" fn clean() {
            if let Some(b) = B.get() {
                let _ = fs::remove_dir_all(b);
            }
        }
        unsafe { libc::atexit(clean) };
        b
    })
}

/// A folder of the case's own.
fn tmp() -> PathBuf {
    let d = base().join(format!("t{}", N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir_all(&d).unwrap();
    d
}

fn o(p: &Path) -> &OsStr {
    p.as_os_str()
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `git init`'s .git, enough to be one: a folder.
fn repo(top: &Path) {
    fs::create_dir_all(top.join(".git/refs")).unwrap();
    fs::write(top.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
}

/// `git -C main worktree add wt`: the worktree's .git file and the
/// pointers in main's .git/worktrees/<name>, as git writes them.
fn linked(main: &Path, wt: &Path, name: &str) -> PathBuf {
    let adm = main.join(".git/worktrees").join(name);
    fs::create_dir_all(&adm).unwrap();
    fs::write(adm.join("commondir"), "../..\n").unwrap();
    fs::write(adm.join("gitdir"), format!("{}/.git\n", wt.display())).unwrap();
    fs::write(adm.join("HEAD"), "ref: refs/heads/x\n").unwrap();
    fs::create_dir_all(wt).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", adm.display())).unwrap();
    adm
}

fn tab(a: &Path, b: &Path) -> OsString {
    OsString::from(format!("{}\t{}", a.display(), b.display()))
}

/// The stand-in git's record of a run: the variables, then each argument.
fn record(dir: &Path, common: &Path, work: &Path, index: &str, args: &[&str]) -> String {
    let mut r = format!(
        "GIT_DIR={}\nGIT_COMMON_DIR={}\nGIT_WORK_TREE={}\nGIT_INDEX_FILE={index}\n",
        dir.display(),
        common.display(),
        work.display()
    );
    for a in ["-C", &s(work)].iter().chain(UGIT_SAFE.iter()).chain(args.iter()) {
        r.push_str(&format!("arg={a}\n"));
    }
    r
}

fn run_git(mut c: Command) -> (i32, String) {
    let o = c.output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string() + "\n")
}

/// f() on a thread of its own: done in 20 s, or the case fails as hung.
fn within<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(20)).expect("hung")
}

#[test]
fn ugits_options_are_git_shs_word_for_word() {
    assert_eq!(
        UGIT_SAFE.join(" "),
        "-c core.fsmonitor=false -c core.hooksPath=/dev/null -c diff.external= -c diff.ignoreSubmodules=all \
         -c submodule.recurse=false -c status.submoduleSummary=false -c protocol.allow=never \
         -c core.sshCommand=false -c credential.helper= -c core.askPass=false"
    );
}

#[test]
fn agent_run_worktree_its_own_worktree_and_branch_inside_the_repo_out_of_git_status_kept_across_restarts() {
    let t = tmp();
    let main = t.join("proj");
    repo(&main);
    let wt = main.join(".worktrees/fix");
    let adm = linked(&main, &wt, "fix");
    assert_eq!(worktree_dirs(o(&wt)), Some(tab(&main.join(".git"), &adm)));
    // inside its checkout: the checkout, and the worktree's git directory
    assert_eq!(worktree_main(o(&wt)), Some(tab(&main, &adm)));
    // the checkout itself is no linked worktree, and not under itself
    assert_eq!(worktree_dirs(o(&main)), None);
    assert_eq!(worktree_main(o(&main)), None);
    // a relative gitdir: is the worktree's own folder's
    fs::write(wt.join(".git"), "gitdir: ../../.git/worktrees/fix\n").unwrap();
    assert_eq!(worktree_main(o(&wt)), Some(tab(&main, &adm)));
    // ugit runs git in the worktree, on its own and the common directory
    let (st, out) = run_git(ugit(o(&wt), ["status", "--porcelain"]).unwrap());
    assert_eq!(st, 0);
    assert_eq!(out, record(&adm, &main.join(".git"), &wt, "<unset>", &["status", "--porcelain"]));
}

#[test]
fn a_worktree_whose_pointers_were_bent_is_not_let_into_the_sandbox() {
    let t = tmp();
    let main = t.join("proj");
    repo(&main);
    let wt = main.join(".worktrees/fix");
    let adm = linked(&main, &wt, "fix");
    assert!(worktree_main(o(&wt)).is_some());
    // the bats case: .git pointed at a folder of the project's
    fs::create_dir_all(main.join("fake")).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", main.join("fake").display())).unwrap();
    assert_eq!(worktree_main(o(&wt)), None);
    assert_eq!(worktree_dirs(o(&wt)), None);
    let good = format!("gitdir: {}\n", adm.display());
    // ...at a folder that looks like one, outside the common directory's worktrees/
    let fake = main.join("fake/worktrees/fix");
    fs::create_dir_all(&fake).unwrap();
    fs::write(fake.join("commondir"), format!("{}\n", main.join(".git").display())).unwrap();
    fs::write(fake.join("gitdir"), format!("{}/.git\n", wt.display())).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", fake.display())).unwrap();
    assert_eq!(worktree_dirs(o(&wt)), None, "a git directory outside <common>/worktrees");
    // the way back names another worktree
    fs::write(wt.join(".git"), &good).unwrap();
    fs::write(adm.join("gitdir"), format!("{}/.git\n", main.join("elsewhere").display())).unwrap();
    assert_eq!(worktree_dirs(o(&wt)), None, "gitdir does not point back");
    fs::write(adm.join("gitdir"), format!("{}/.git\n", wt.display())).unwrap();
    assert!(worktree_dirs(o(&wt)).is_some());
    // commondir at a folder not named .git
    fs::create_dir_all(t.join("theirs/worktrees")).unwrap();
    fs::write(adm.join("commondir"), format!("{}\n", t.join("theirs").display())).unwrap();
    assert_eq!(worktree_dirs(o(&wt)), None, "commondir somewhere else");
    fs::write(adm.join("commondir"), "../..\n").unwrap();
    // no gitdir or commondir file
    fs::remove_file(adm.join("gitdir")).unwrap();
    assert_eq!(worktree_dirs(o(&wt)), None, "no gitdir");
    fs::write(adm.join("gitdir"), format!("{}/.git\n", wt.display())).unwrap();
    // the worktree's .git a link, or its line not a gitdir:
    fs::write(t.join("dotgit"), &good).unwrap();
    fs::remove_file(wt.join(".git")).unwrap();
    std::os::unix::fs::symlink(t.join("dotgit"), wt.join(".git")).unwrap();
    assert_eq!(worktree_dirs(o(&wt)), None, ".git a link");
    fs::remove_file(wt.join(".git")).unwrap();
    fs::write(wt.join(".git"), format!("gitdir:{}\n", adm.display())).unwrap();
    assert_eq!(worktree_dirs(o(&wt)), None, "no 'gitdir: '");
    fs::write(wt.join(".git"), &good).unwrap();
    // the main checkout's .git a link: the common directory, followed, is
    // no longer named .git
    fs::rename(main.join(".git"), t.join("real.git")).unwrap();
    std::os::unix::fs::symlink(t.join("real.git"), main.join(".git")).unwrap();
    assert_eq!(worktree_dirs(o(&wt)), None, "main .git a link");
    fs::remove_file(main.join(".git")).unwrap();
    fs::rename(t.join("real.git"), main.join(".git")).unwrap();
    assert_eq!(worktree_main(o(&wt)), Some(tab(&main, &adm)));
}

#[test]
fn machine_run_and_job_from_a_worktree_outside_its_checkout_the_work_as_it_stands_there() {
    let t = tmp();
    let r = t.join("r");
    repo(&r);
    let x = t.join("x");
    let adm = linked(&r, &x, "x");
    assert_eq!(worktree_dirs(o(&x)), Some(tab(&r.join(".git"), &adm)));
    // a worktree, but not inside its checkout: not the sandbox's kind
    assert_eq!(worktree_main(o(&x)), None);
    // nor one whose path only starts like the checkout's
    let rx = t.join("rx");
    let adm2 = linked(&r, &rx, "rx");
    assert_eq!(worktree_dirs(o(&rx)), Some(tab(&r.join(".git"), &adm2)));
    assert_eq!(worktree_main(o(&rx)), None);
    assert_eq!(ugit_dirs(o(&x)), Some((adm.clone().into_os_string(), r.join(".git").into_os_string())));
    let mut c = ugit(o(&x), ["write-tree"]).unwrap();
    c.env("GIT_INDEX_FILE", t.join("idx"));
    let (st, out) = run_git(c);
    assert_eq!(st, 0);
    assert_eq!(out, record(&adm, &r.join(".git"), &x, &s(&t.join("idx")), &["write-tree"]));
}

#[test]
fn agent_diff_undo_and_turn_snapshots_run_nothing_the_agent_could_plant_a_git_commondir_a_repository_inside_the_project_one_made_in_the_sessions_folder() {
    let t = tmp();
    let proj = t.join("proj");
    repo(&proj);
    // a repository config of the agent's, reached by .git/commondir
    repo(&t.join("theirs"));
    fs::write(proj.join(".git/commondir"), format!("{}\n", t.join("theirs/.git").display())).unwrap();
    // one inside the project, and one made in the session's folder
    repo(&proj.join("emb"));
    repo(&proj.join("sub"));
    let g = proj.join(".git");
    assert_eq!(ugit_dirs(o(&proj)), Some((g.clone().into_os_string(), g.clone().into_os_string())));
    let (st, out) = run_git(ugit(o(&proj), ["diff", "--no-ext-diff", "--stat"]).unwrap());
    assert_eq!(st, 0);
    assert_eq!(out, record(&g, &g, &proj, "<unset>", &["diff", "--no-ext-diff", "--stat"]));
    // a .git that is a link (to the agent's) is not the project's repository
    let l = t.join("linked");
    fs::create_dir_all(&l).unwrap();
    std::os::unix::fs::symlink(t.join("theirs/.git"), l.join(".git")).unwrap();
    assert_eq!(ugit_dirs(o(&l)), None);
}

#[test]
fn machine_receive_snapshots_commit_runs_nothing_the_agent_could_plant_a_git_commondir() {
    let t = tmp();
    let r = t.join("r");
    repo(&r);
    repo(&t.join("evil"));
    fs::write(r.join(".git/commondir"), format!("{}\n", t.join("evil/.git").display())).unwrap();
    let c = ugit(o(&r), ["-c", "user.name=Pulsar", "commit-tree", "abc", "-m", "msg"]).unwrap();
    let envs: Vec<(String, String)> = c
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned()).unwrap_or_default()))
        .collect();
    let g = s(&r.join(".git"));
    assert!(envs.contains(&("GIT_COMMON_DIR".into(), g.clone())), "{envs:?}");
    assert!(envs.contains(&("GIT_DIR".into(), g.clone())), "{envs:?}");
    // ugit's options before the caller's, so the caller's own -c comes after them
    let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(c.get_program(), "git");
    assert_eq!(&args[..2], &["-C".to_string(), s(&r)]);
    assert_eq!(&args[2..22], &UGIT_SAFE.map(String::from)[..]);
    assert_eq!(&args[22..], &["-c", "user.name=Pulsar", "commit-tree", "abc", "-m", "msg"]);
}

#[test]
fn a_changed_submodule_pointer_is_defused_too_and_a_planted_one_inside_git_modules() {
    let t = tmp();
    let proj = t.join("proj");
    repo(&proj);
    let m = proj.join(".git/modules/kept");
    fs::create_dir_all(&m).unwrap();
    fs::create_dir_all(proj.join("kept")).unwrap();
    // a submodule's .git: that folder alone, relative to the submodule
    fs::write(proj.join("kept/.git"), "gitdir: ../.git/modules/kept\n").unwrap();
    assert_eq!(ugit_dirs(o(&proj.join("kept"))), Some((m.clone().into_os_string(), m.clone().into_os_string())));
    let (st, out) = run_git(ugit(o(&proj.join("kept")), ["status"]).unwrap());
    assert_eq!(st, 0);
    assert_eq!(out, record(&m, &m, &proj.join("kept"), "<unset>", &["status"]));
    // a pointer to nothing, or to a file, is no repository
    fs::write(proj.join("kept/.git"), "gitdir: ../evilsub\n").unwrap();
    assert_eq!(ugit_dirs(o(&proj.join("kept"))), None);
    fs::write(proj.join("evilsub"), "x").unwrap();
    assert_eq!(ugit_dirs(o(&proj.join("kept"))), None);
    // and a line that isn't a gitdir: at all
    fs::write(proj.join("kept/.git"), "../.git/modules/kept\n").unwrap();
    assert_eq!(ugit_dirs(o(&proj.join("kept"))), None);
}

#[test]
fn a_sandboxed_sessions_end_is_not_held_by_a_fifo_the_agent_left_at_git_commondir() {
    let t = tmp();
    let p = t.join("p");
    repo(&p);
    fs::create_dir_all(p.join("sub")).unwrap();
    fs::write(p.join("sub/.git"), "gitdir: x\n").unwrap();
    let fifo = std::ffi::CString::new(s(&p.join(".git/commondir"))).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
    let (pp, sub) = (p.clone(), p.join("sub"));
    let (top, under) = within(move || (ugit_dirs(o(&pp)), ugit_dirs(o(&sub))));
    let g = p.join(".git").into_os_string();
    assert_eq!(top, Some((g.clone(), g)));
    assert_eq!(under, None);
    // a linked worktree whose commondir is a FIFO is never opened
    let main = t.join("m");
    repo(&main);
    let wt = main.join("w");
    let adm = linked(&main, &wt, "w");
    fs::remove_file(adm.join("commondir")).unwrap();
    let fifo = std::ffi::CString::new(s(&adm.join("commondir"))).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
    let w2 = wt.clone();
    assert_eq!(within(move || worktree_dirs(o(&w2))), None);
}

#[test]
fn agent_undo_nothing_to_go_back_to_outside_git_forget_drops_a_sessions_snapshots() {
    let t = tmp();
    // no .git at all: bash's fatal line and 128, and no git run
    match ugit(o(&t), ["rev-parse", "HEAD"]) {
        Err(st) => assert_eq!(st, 128),
        Ok(_) => panic!("a folder with no .git was taken for a repository"),
    }
    // undo_top: git's search, ugit's options, the top as $(...) keeps it
    let (st, top) = undo_top(o(&t));
    assert_eq!(st, 0);
    let mut want = format!("GIT_DIR=<unset>\nGIT_COMMON_DIR=<unset>\nGIT_WORK_TREE=<unset>\nGIT_INDEX_FILE=<unset>\narg=-C\narg={}\n", s(&t));
    for a in UGIT_SAFE.iter().chain(["rev-parse", "--show-toplevel"].iter()) {
        want.push_str(&format!("arg={a}\n"));
    }
    assert_eq!(top, OsString::from(want.trim_end_matches('\n')));
    // outside any repository: git's status, nothing printed
    fs::write(t.join("git-fails"), "").unwrap();
    assert_eq!(undo_top(o(&t)), (128, OsString::new()));
}

#[test]
fn a_worktree_of_a_bare_repository_beside_another_checkout_is_not_that_checkouts() {
    // x/repo.git is bare, x/w its worktree, and x has a .git of its own:
    // the common directory isn't named .git, so x is not w's checkout
    // (without that check, worktree_main would hand the sandbox x)
    let t = tmp();
    let x = t.join("x");
    repo(&x);
    let bare = x.join("repo.git");
    let adm = bare.join("worktrees/w");
    fs::create_dir_all(&adm).unwrap();
    fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(adm.join("commondir"), "../..\n").unwrap();
    fs::write(adm.join("gitdir"), format!("{}/.git\n", x.join("w").display())).unwrap();
    fs::create_dir_all(x.join("w")).unwrap();
    fs::write(x.join("w/.git"), format!("gitdir: {}\n", adm.display())).unwrap();
    assert_eq!(worktree_dirs(o(&x.join("w"))), None);
    assert_eq!(worktree_main(o(&x.join("w"))), None);
    // ugit then takes it as git does a submodule's: that folder, alone
    let a = adm.into_os_string();
    assert_eq!(ugit_dirs(o(&x.join("w"))), Some((a.clone(), a)));
}

#[test]
fn a_dot_git_that_is_a_link_to_a_gitdir_file_is_no_repository() {
    // .git a link to a file holding `gitdir: <a separate git dir>`: not the
    // project's own (a link is never followed to one)
    let t = tmp();
    let sep = t.join("sep.git");
    fs::create_dir_all(sep.join("refs")).unwrap();
    fs::write(t.join("gitfile"), format!("gitdir: {}\n", sep.display())).unwrap();
    let top = t.join("top");
    fs::create_dir_all(&top).unwrap();
    std::os::unix::fs::symlink(t.join("gitfile"), top.join(".git")).unwrap();
    assert_eq!(ugit_dirs(o(&top)), None);
    match ugit(o(&top), ["status"]) {
        Err(st) => assert_eq!(st, 128),
        Ok(_) => panic!("a .git link to a gitdir file was taken for a repository"),
    }
    // the same file, not a link, is one
    fs::remove_file(top.join(".git")).unwrap();
    fs::copy(t.join("gitfile"), top.join(".git")).unwrap();
    let s = sep.into_os_string();
    assert_eq!(ugit_dirs(o(&top)), Some((s.clone(), s)));
}

/// A helper's stderr: this test binary run again for the one case below,
/// which calls it when told to (stderr can't be told apart in-process).
fn stderr_of(helper: &str, arg: &Path) -> String {
    let o = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "git::tests::a_helper_run_alone", "--nocapture", "--test-threads=1", "-q"])
        .env("PULSAR_GIT_HELPER", helper)
        .env("PULSAR_GIT_ARG", arg)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn a_helper_run_alone() {
    // stderr_of's: nothing unless it asked
    let (Some(h), Some(a)) = (std::env::var_os("PULSAR_GIT_HELPER"), std::env::var_os("PULSAR_GIT_ARG")) else { return };
    base();
    match h.to_str() {
        Some("worktree_dirs") => drop(worktree_dirs(&a)),
        Some("ugit_dirs") => drop(ugit_dirs(&a)),
        Some("ugit_dirs_quiet") => drop(ugit_dirs_quiet(&a)),
        _ => panic!("no such helper"),
    }
}

#[test]
fn what_the_helpers_say_on_stderr_is_bashs() {
    let t = tmp();
    // a pointer to nowhere: `$(realpath -e ... 2>/dev/null)`, nothing said
    let w = t.join("dangling");
    fs::create_dir_all(&w).unwrap();
    fs::write(w.join(".git"), format!("gitdir: {}\n", t.join("nowhere").display())).unwrap();
    assert_eq!(stderr_of("worktree_dirs", &w), "");
    assert_eq!(stderr_of("ugit_dirs", &w), "");
    // a NUL in .git: `$(head -n 1 ...)` drops it, and the shell warns
    let main = t.join("m");
    repo(&main);
    let wt = main.join("w");
    let adm = linked(&main, &wt, "w");
    fs::write(wt.join(".git"), format!("gitdir: {}\0\n", adm.display())).unwrap();
    assert_eq!(worktree_dirs(o(&wt)), Some(tab(&main.join(".git"), &adm)));
    let w = "pulsar: warning: command substitution: ignored null byte in input\n";
    assert_eq!(stderr_of("worktree_dirs", &wt), w);
    assert_eq!(stderr_of("ugit_dirs", &wt), w);
    // inside a `ugit ... 2>/dev/null` (agent undo's quiet calls), none of it
    assert_eq!(stderr_of("ugit_dirs_quiet", &wt), "");
}

#[test]
fn split_tab_is_bashs_first_tab() {
    assert_eq!(split_tab(OsStr::new("a\tb\tc")), (OsString::from("a"), OsString::from("b\tc")));
    assert_eq!(split_tab(OsStr::new("ab")), (OsString::from("ab"), OsString::from("ab")));
}
