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
//! The checks run as the original's did: realpath and head by name with the
//! same arguments (so a stand-in on PATH sees the same calls), `[ -f ]`,
//! `[ -d ]` and `[ -L ]` as bash tests them, and paths as byte strings
//! joined as bash joins them.
//!
//! (Port of cli/lib/git.sh: worktree_dirs, worktree_main, UGIT_SAFE,
//! ugit_dirs, ugit and undo_top.)

use crate::sh::{basename_b, cat, dirname_b, head1, is_dir, is_file, is_link, subst};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::process::{Command, Stdio};

/// What ugit turns off, as `git -c` options: fsmonitor, hooks, an external
/// diff, submodule recursion and summaries, every transport, ssh, the
/// credential helper and askpass.
pub const UGIT_SAFE: &[&str] = &[
    "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "diff.external=", "-c", "diff.ignoreSubmodules=all",
    "-c", "submodule.recurse=false", "-c", "status.submoduleSummary=false", "-c", "protocol.allow=never",
    "-c", "core.sshCommand=false", "-c", "credential.helper=", "-c", "core.askPass=false",
];

/// `${line#gitdir: }`, and whether it took anything off
fn gitdir_of(line: &[u8]) -> Option<&[u8]> {
    line.strip_prefix(b"gitdir: ")
}

/// `case "$p" in /*) ;; *) p="${base}/${p}" ;; esac`
fn under(base: &[u8], p: &[u8]) -> Vec<u8> {
    if p.first() == Some(&b'/') {
        p.to_vec()
    } else {
        cat(&[base, b"/", p])
    }
}

/// `$(realpath -e "$p" 2>/dev/null)`, None when it fails
fn realpath_e(p: &[u8]) -> Option<Vec<u8>> {
    let (ok, out) = subst("realpath", &[b"-e", p], true);
    ok.then_some(out)
}

/// The line worktree_dirs prints, "common <TAB> its own git directory",
/// without its newline.
fn worktree_line(wt: &[u8]) -> Option<Vec<u8>> {
    let dotgit = cat(&[wt, b"/.git"]);
    if !(is_file(&dotgit) && !is_link(&dotgit)) {
        return None;
    }
    let line = head1(&dotgit);
    let gd = gitdir_of(&line)?;
    let gd = realpath_e(&under(wt, gd))?;
    if !(is_file(&cat(&[&gd, b"/commondir"])) && is_file(&cat(&[&gd, b"/gitdir"]))) {
        return None;
    }
    let common = head1(&cat(&[&gd, b"/commondir"]));
    let common = realpath_e(&under(&gd, &common))?;
    if !(basename_b(&common) == b".git" && dirname_b(&gd) == cat(&[&common, b"/worktrees"])) {
        return None;
    }
    let back = head1(&cat(&[&gd, b"/gitdir"]));
    // $(realpath -m "$back"), its complaint (an empty line) on stderr
    if subst("realpath", &[b"-m", &back], false).1 != dotgit {
        return None;
    }
    let main = dirname_b(&common);
    let main_git = cat(&[&main, b"/.git"]);
    if !(is_dir(&main_git) && !is_link(&main_git)) {
        return None;
    }
    Some(cat(&[&common, b"\t", &gd]))
}

/// `${m%%$'\t'*}` and `${m#*$'\t'}`: before the first tab, and after it
fn split_tab(m: &[u8]) -> (Vec<u8>, Vec<u8>) {
    match m.iter().position(|&c| c == b'\t') {
        Some(i) => (m[..i].to_vec(), m[i + 1..].to_vec()),
        None => (m.to_vec(), m.to_vec()),
    }
}

fn os(v: Vec<u8>) -> OsString {
    OsString::from_vec(v)
}

/// worktree_dirs <wt>: (the common git directory, its own git directory),
/// when wt is a linked worktree (git worktree add), wherever it is. Read
/// from the files, not by asking git, and every link checked both ways: a
/// worktree whose pointers have been bent is not one.
pub fn worktree_dirs(wt: impl AsRef<OsStr>) -> Option<(OsString, OsString)> {
    let (c, g) = split_tab(&worktree_line(wt.as_ref().as_bytes())?);
    Some((os(c), os(g)))
}

/// worktree_main <wt>: (the main checkout, the git directory), when wt is a
/// linked worktree that lives INSIDE its main checkout (where `agent run
/// --worktree` puts them), so the sandbox can show that checkout and start
/// the agent in the worktree.
pub fn worktree_main(wt: impl AsRef<OsStr>) -> Option<(OsString, OsString)> {
    let wt = wt.as_ref().as_bytes();
    let m = worktree_line(wt)?;
    let (common, gd) = split_tab(&m);
    let main = dirname_b(&common);
    // case "${1}/" in "${main}/"?*)
    let w = cat(&[wt, b"/"]);
    let pre = cat(&[&main, b"/"]);
    (w.len() > pre.len() && w.starts_with(&pre)).then(|| (os(main), os(gd)))
}

/// ugit_dirs <top>: (UGIT_DIR, UGIT_COMMON), the repository of a project
/// named from its files: <top>/.git itself; a linked worktree's, checked
/// both ways (worktree_dirs); a submodule's or --separate-git-dir's folder,
/// alone. Never git's search, never a .git/commondir followed.
pub fn ugit_dirs(top: impl AsRef<OsStr>) -> Option<(OsString, OsString)> {
    let top = top.as_ref().as_bytes();
    let dotgit = cat(&[top, b"/.git"]);
    if is_dir(&dotgit) && !is_link(&dotgit) {
        return Some((os(dotgit.clone()), os(dotgit)));
    }
    if let Some(m) = worktree_line(top) {
        // a linked worktree, inside its main checkout or not
        let (common, gd) = split_tab(&m);
        return Some((os(gd), os(common)));
    }
    if is_file(&dotgit) && !is_link(&dotgit) {
        // a submodule's or --separate-git-dir's: that folder, alone
        let line = head1(&dotgit);
        let gd = gitdir_of(&line)?;
        let gd = realpath_e(&under(top, gd))?;
        if !is_dir(&gd) {
            return None;
        }
        return Some((os(gd.clone()), os(gd)));
    }
    None
}

/// What ugit says, on stderr, of a folder that is no repository it takes.
pub fn not_a_repository(top: impl AsRef<OsStr>) -> String {
    format!("fatal: not a git repository: {}\n", String::from_utf8_lossy(top.as_ref().as_bytes()))
}

/// ugit <top> <git args>: git on a project's files from the host, while an
/// agent (sandboxed or not, maybe running) can write them: the command,
/// ready to run, with GIT_DIR, GIT_COMMON_DIR and GIT_WORK_TREE set for it
/// alone and UGIT_SAFE before the arguments. Nothing it would take from
/// the repository's own files runs a command. Err(128) when top is no
/// repository it takes, having said so on stderr, as the original does.
///
/// What it can't turn off by name: a clean or smudge filter. .gitattributes
/// (the agent's to write) only names a driver; the command is config's
/// (filter.<name>.clean), and config is the user's, so git-lfs's still
/// runs. commit-tree signs nothing whatever commit.gpgSign says.
pub fn ugit<I, S>(top: impl AsRef<OsStr>, args: I) -> Result<Command, i32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let top = top.as_ref();
    let Some((dir, common)) = ugit_dirs(top) else {
        eprint!("{}", not_a_repository(top));
        return Err(128);
    };
    let mut c = Command::new("git");
    c.env("GIT_DIR", dir).env("GIT_COMMON_DIR", common).env("GIT_WORK_TREE", top).arg("-C").arg(top).args(UGIT_SAFE).args(args);
    Ok(c)
}

/// undo_top <dir>: the top of the repository a folder is in, found by git's
/// own search (so not proof against a repository an agent made inside it;
/// a session keeps the one it started in), with ugit's options; it runs
/// nothing. Its status, and what it printed as `$(...)` keeps it.
pub fn undo_top(dir: impl AsRef<OsStr>) -> (i32, OsString) {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir.as_ref()).args(UGIT_SAFE).args(["rev-parse", "--show-toplevel"]).stderr(Stdio::null());
    match c.output() {
        Ok(o) => {
            use std::os::unix::process::ExitStatusExt;
            let st = o.status.code().unwrap_or_else(|| 128 + o.status.signal().unwrap_or(0));
            (st, os(crate::sh::subst_bytes(&o.stdout)))
        }
        Err(e) => (if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }, OsString::new()),
    }
}

#[cfg(test)]
mod tests;
