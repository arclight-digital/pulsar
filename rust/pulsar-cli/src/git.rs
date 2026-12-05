//! git on a project's files from the host.
//!
//! An agent writes the project while Pulsar runs git on it: snapshots at
//! every turn, diffs for the Agents app, the work handed to another machine.
//! git runs commands out of a repository's own files (a hook,
//! core.fsmonitor, an external diff, a submodule's config), and finds the
//! repository by searching up from a folder, where an agent can make one of
//! its own or point .git/commondir somewhere else. So every such call goes
//! through ugit, which names the repository from the files and turns those
//! off.
//!
//! The group has no command of its own: these are the helpers its callers
//! use, agent undo, diff and the turn snapshots (undo.rs) in the front,
//! and sessions, sandbox, machine and messages still in bash. Each runs
//! what the bash ran, by the same name and with the same arguments (head
//! -n 1, realpath -e and -m, basename, dirname, git), stderr shown or
//! thrown away as there, and works on the paths' bytes: these are paths an
//! agent can name, checked both ways, and two that differ must never read
//! as one.
//!
//! (Port of cli/lib/git.sh.)

use crate::run;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::process::Command;

/// ugit's options: no fsmonitor, hooks, external diff, submodule recursion
/// or summary, no transport, ssh, credential helper or askpass. In order,
/// two with empty values.
pub const UGIT_SAFE: [&str; 20] = [
    "-c", "core.fsmonitor=false",
    "-c", "core.hooksPath=/dev/null",
    "-c", "diff.external=",
    "-c", "diff.ignoreSubmodules=all",
    "-c", "submodule.recurse=false",
    "-c", "status.submoduleSummary=false",
    "-c", "protocol.allow=never",
    "-c", "core.sshCommand=false",
    "-c", "credential.helper=",
    "-c", "core.askPass=false",
];

fn os(b: Vec<u8>) -> OsString {
    OsString::from_vec(b)
}

/// "a" "b": the two joined, as "${a}${b}" is.
fn cat(a: &[u8], b: &[u8]) -> OsString {
    let mut v = a.to_vec();
    v.extend_from_slice(b);
    os(v)
}

/// "${a}${b}${c}"
fn cat3(a: &[u8], b: &[u8], c: &[u8]) -> OsString {
    cat(cat(a, b).as_bytes(), c)
}

/// `[ -f p ]`: a regular file, a link followed (never opened: a FIFO is not one).
fn is_file(p: &OsStr) -> bool {
    !p.is_empty() && std::fs::metadata(Path::new(p)).map_or(false, |m| m.is_file())
}

/// `[ -d p ]`
fn is_dir(p: &OsStr) -> bool {
    !p.is_empty() && std::fs::metadata(Path::new(p)).map_or(false, |m| m.is_dir())
}

/// `[ -L p ]`
fn is_link(p: &OsStr) -> bool {
    !p.is_empty() && std::fs::symlink_metadata(Path::new(p)).map_or(false, |m| m.file_type().is_symlink())
}

thread_local! {
    /// Inside a call whose stderr went to /dev/null (`ugit ... 2>/dev/null`
    /// silences the whole function): the helpers' commands and the shell's
    /// own NUL warning say nothing.
    static SILENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `$(cmd)` on bytes: the status, and the output with every trailing
/// newline gone and any NUL dropped, which bash warns about.
fn subst(c: &mut Command, quiet: bool) -> (i32, Vec<u8>) {
    let silent = SILENT.with(|s| s.get());
    let (st, out) = run::capture(c, None, quiet || silent);
    (st, if silent { run::subst_bytes(&out) } else { run::subst_bytes_warn(&out) })
}

/// `$(head -n 1 path)`, its complaint (a file it can't read) on stderr.
fn head1(p: &OsStr) -> Vec<u8> {
    subst(std::process::Command::new("head").arg("-n").arg("1").arg(p), false).1
}

/// `$(realpath -e path 2>/dev/null)`, when it succeeds.
fn realpath_e(p: &OsStr) -> Option<Vec<u8>> {
    match subst(Command::new("realpath").arg("-e").arg(p), true) {
        (0, v) => Some(v),
        _ => None,
    }
}

/// `$(basename p)`
fn basename(p: &OsStr) -> Vec<u8> {
    crate::common::basename_cmd(&[p.as_bytes()], SILENT.with(|s| s.get())).1
}

/// `$(dirname p)`
fn dirname(p: &OsStr) -> Vec<u8> {
    subst(Command::new("dirname").arg(p), false).1
}

/// `${line#gitdir: }`, when it was there to take.
fn gitdir_of(line: &[u8]) -> Option<&[u8]> {
    line.strip_prefix(b"gitdir: ")
}

/// `${m%%$'\t'*}` and `${m#*$'\t'}`: before and after the first tab.
pub fn split_tab(m: &OsStr) -> (OsString, OsString) {
    let b = m.as_bytes();
    match b.iter().position(|&c| c == b'\t') {
        Some(i) => (os(b[..i].to_vec()), os(b[i + 1..].to_vec())),
        None => (m.to_os_string(), m.to_os_string()),
    }
}

/// worktree_dirs <wt>: "common git directory <TAB> its own git directory",
/// when wt is a linked worktree (git worktree add), wherever it is. Read
/// from the files, not by asking git, and every link checked both ways: a
/// worktree whose pointers have been bent is not one.
pub fn worktree_dirs(wt: &OsStr) -> Option<OsString> {
    let w = wt.as_bytes();
    let dotgit = cat(w, b"/.git");
    if !(is_file(&dotgit) && !is_link(&dotgit)) {
        return None;
    }
    let line = head1(&dotgit);
    let gd = gitdir_of(&line)?;
    let gd = if gd.starts_with(b"/") { os(gd.to_vec()) } else { cat3(w, b"/", gd) };
    let gd = os(realpath_e(&gd)?);
    let commondir = cat(gd.as_bytes(), b"/commondir");
    let gitdir = cat(gd.as_bytes(), b"/gitdir");
    if !(is_file(&commondir) && is_file(&gitdir)) {
        return None;
    }
    let common = head1(&commondir);
    let common = if common.starts_with(b"/") { os(common) } else { cat3(gd.as_bytes(), b"/", &common) };
    let common = os(realpath_e(&common)?);
    if basename(&common) != b".git" || dirname(&gd) != cat(common.as_bytes(), b"/worktrees").as_bytes() {
        return None;
    }
    let back = head1(&gitdir);
    // `$(realpath -m "$back")`: no --, its complaint shown, its status not asked
    let (_, real_back) = subst(Command::new("realpath").arg("-m").arg(os(back)), false);
    if real_back != dotgit.as_bytes() {
        return None;
    }
    let main = dirname(&common);
    let main_git = cat(&main, b"/.git");
    if !(is_dir(&main_git) && !is_link(&main_git)) {
        return None;
    }
    Some(cat3(common.as_bytes(), b"\t", gd.as_bytes()))
}

/// worktree_main <wt>: "main checkout <TAB> git directory", when wt is a
/// linked worktree that lives INSIDE its main checkout (where `agent run
/// --worktree` puts them), so the sandbox can show that checkout and start
/// the agent in the worktree; and agent run --worktree's check of one.
pub fn worktree_main(wt: &OsStr) -> Option<OsString> {
    let m = worktree_dirs(wt)?;
    let (common, gd) = split_tab(&m);
    let main = dirname(&common);
    // case "${1}/" in "${main}/"?*): strictly under it
    let w = cat(wt.as_bytes(), b"/");
    let pre = cat(&main, b"/");
    if w.as_bytes().starts_with(pre.as_bytes()) && w.len() > pre.len() {
        Some(cat3(&main, b"\t", gd.as_bytes()))
    } else {
        None
    }
}

/// ugit_dirs for a `ugit ... 2>/dev/null`: what its commands and the shell
/// would say goes nowhere.
pub fn ugit_dirs_quiet(top: &OsStr) -> Option<(OsString, OsString)> {
    SILENT.with(|s| s.set(true));
    let r = ugit_dirs(top);
    SILENT.with(|s| s.set(false));
    r
}

/// ugit_dirs <top>: (UGIT_DIR, UGIT_COMMON), the repository of a project
/// named from its files: <top>/.git itself; a linked worktree's, checked
/// both ways (worktree_dirs); or a submodule's or --separate-git-dir's
/// folder, alone. A .git/commondir there is not followed, a sub-folder's
/// .git is not taken for it.
pub fn ugit_dirs(top: &OsStr) -> Option<(OsString, OsString)> {
    let t = top.as_bytes();
    let dotgit = cat(t, b"/.git");
    if is_dir(&dotgit) && !is_link(&dotgit) {
        return Some((dotgit.clone(), dotgit));
    }
    if let Some(m) = worktree_dirs(top) {
        // a linked worktree, inside its main checkout or not
        let (common, gd) = split_tab(&m);
        return Some((gd, common));
    }
    if is_file(&dotgit) && !is_link(&dotgit) {
        // a submodule's or --separate-git-dir's: that folder, alone
        let line = head1(&dotgit);
        let gd = gitdir_of(&line)?;
        let gd = if gd.starts_with(b"/") { os(gd.to_vec()) } else { cat3(t, b"/", gd) };
        let gd = os(realpath_e(&gd)?);
        if !is_dir(&gd) {
            return None;
        }
        return Some((gd.clone(), gd));
    }
    None
}

/// ugit <top> <git args>: git on a project's files from the host, while an
/// agent (sandboxed or not, maybe running) can write them. Nothing it would
/// take from the repository's own files runs a command: the repository is
/// named by ugit_dirs, and UGIT_SAFE turns off fsmonitor, hooks, external
/// diff and submodule recursion. With .git/config read-only in the sandbox,
/// the config git reads is the user's.
///
/// What it can't turn off by name: a clean or smudge filter. .gitattributes
/// (the agent's to write) only names a driver; the command is config's
/// (filter.<name>.clean), and config is the user's, so git-lfs's still runs.
/// commit-tree signs nothing whatever commit.gpgSign says.
///
/// The git command, ready to run (a caller adds GIT_INDEX_FILE, stdin or a
/// pipe as the bash put them before `ugit`); or, for a folder that isn't a
/// repository, bash's "fatal: not a git repository: <top>" on stderr and
/// the status 128. (undo.rs builds its calls on ugit_dirs, with stderr
/// thrown away where the bash's was; this is for the ports of the callers
/// still in bash.)
pub fn ugit<I, S>(top: &OsStr, args: I) -> Result<Command, i32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let Some((dir, common)) = ugit_dirs(top) else {
        crate::common::flush();
        let mut e = b"fatal: not a git repository: ".to_vec();
        e.extend_from_slice(top.as_bytes());
        e.push(b'\n');
        use std::io::Write;
        let _ = std::io::stderr().write_all(&e);
        return Err(128);
    };
    // host-git: the wrapper itself
    let mut c = Command::new("git");
    c.env("GIT_DIR", dir).env("GIT_COMMON_DIR", common).env("GIT_WORK_TREE", top);
    c.arg("-C").arg(top).args(UGIT_SAFE).args(args);
    Ok(c)
}

/// undo_top <dir>: `$(undo_top dir)`, the top of the repository a folder
/// is in, found by git's own search (so not proof against a repository an
/// agent made inside it; session_top keeps the one a session started in).
/// git's status, and what it printed as $(...) keeps it; its stderr thrown
/// away.
// host-git: git's search, with ugit's options; runs nothing
pub fn undo_top(dir: &OsStr) -> (i32, OsString) {
    let (st, out) = subst(&mut undo_top_git(dir), true);
    (st, os(out))
}

/// The git command undo_top runs.
fn undo_top_git(dir: &OsStr) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(UGIT_SAFE).args(["rev-parse", "--show-toplevel"]);
    c
}

#[cfg(test)]
#[path = "../tests/git/cases.rs"]
mod tests;
