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
//! The checks read the files through std::fs and std::path and run no
//! command. A folder's `.git` is the folder's name as given with "/.git"
//! after it, so a folder given with a trailing slash is not the one a
//! worktree's gitdir file names.

use std::ffi::{OsStr, OsString};
use std::io::BufRead;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What ugit turns off, as `git -c` options: fsmonitor, hooks, an external
/// diff, submodule recursion and summaries, every transport, ssh, the
/// credential helper and askpass.
pub const UGIT_SAFE: &[&str] = &[
    "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "diff.external=", "-c", "diff.ignoreSubmodules=all",
    "-c", "submodule.recurse=false", "-c", "status.submoduleSummary=false", "-c", "protocol.allow=never",
    "-c", "core.sshCommand=false", "-c", "credential.helper=", "-c", "core.askPass=false",
];

/// `name` after `base` and a slash, as text: base as given, not normalized.
fn slash(base: &OsStr, name: &str) -> PathBuf {
    let mut p = base.to_os_string();
    p.push("/");
    p.push(name);
    PathBuf::from(p)
}

/// A regular file (a link to one counts).
fn is_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// A folder (a link to one counts).
fn is_dir(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_dir())
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// A file's first line, without its newline; nothing when it can't be read.
fn first_line(p: &Path) -> Vec<u8> {
    let mut line = Vec::new();
    if let Ok(f) = std::fs::File::open(p) {
        if std::io::BufReader::new(f).read_until(b'\n', &mut line).is_err() {
            line.clear();
        }
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    line
}

/// The path a `.git` file names: its first line after "gitdir: ", under
/// `base` when it is relative. None when the line doesn't start so.
fn gitdir_of(dotgit: &Path, base: &Path) -> Option<PathBuf> {
    let line = first_line(dotgit);
    let gd = line.strip_prefix(b"gitdir: ")?;
    Some(base.join(OsStr::from_bytes(gd)))
}

/// The path with every link followed, when all of it exists.
fn real(p: &Path) -> Option<PathBuf> {
    if p.as_os_str().is_empty() {
        return None;
    }
    std::fs::canonicalize(p).ok()
}

/// (the common git directory, its own git directory) of a linked worktree.
fn worktree_pair(wt: &OsStr) -> Option<(PathBuf, PathBuf)> {
    let dotgit = slash(wt, ".git");
    if !(is_file(&dotgit) && !is_link(&dotgit)) {
        return None;
    }
    let gd = real(&gitdir_of(&dotgit, Path::new(wt))?)?;
    if !(is_file(&gd.join("commondir")) && is_file(&gd.join("gitdir"))) {
        return None;
    }
    let common = first_line(&gd.join("commondir"));
    let common = real(&gd.join(OsStr::from_bytes(&common)))?;
    if !(common.file_name() == Some(OsStr::new(".git")) && gd.parent() == Some(common.join("worktrees").as_path())) {
        return None;
    }
    // the worktree's gitdir file names this very .git, as it was given
    let back = first_line(&gd.join("gitdir"));
    if real(Path::new(OsStr::from_bytes(&back)))?.as_os_str() != dotgit.as_os_str() {
        return None;
    }
    let main_git = common.parent()?.join(".git");
    if !(is_dir(&main_git) && !is_link(&main_git)) {
        return None;
    }
    Some((common, gd))
}

/// worktree_dirs <wt>: (the common git directory, its own git directory),
/// when wt is a linked worktree (git worktree add), wherever it is. Read
/// from the files, not by asking git, and every link checked both ways: a
/// worktree whose pointers have been bent is not one.
pub fn worktree_dirs(wt: impl AsRef<OsStr>) -> Option<(OsString, OsString)> {
    let (c, g) = worktree_pair(wt.as_ref())?;
    Some((c.into_os_string(), g.into_os_string()))
}

/// worktree_main <wt>: (the main checkout, the git directory), when wt is a
/// linked worktree that lives INSIDE its main checkout (where `agent run
/// --worktree` puts them), so the sandbox can show that checkout and start
/// the agent in the worktree.
pub fn worktree_main(wt: impl AsRef<OsStr>) -> Option<(OsString, OsString)> {
    let wt = wt.as_ref();
    let (common, gd) = worktree_pair(wt)?;
    let main = common.parent()?;
    // wt as given starts with the main checkout and a slash, and goes on
    let pre = [main.as_os_str().as_bytes(), b"/"].concat();
    let w = wt.as_bytes();
    w.starts_with(&pre).then(|| (main.as_os_str().to_os_string(), gd.into_os_string()))
}

/// ugit_dirs <top>: (UGIT_DIR, UGIT_COMMON), the repository of a project
/// named from its files: <top>/.git itself; a linked worktree's, checked
/// both ways (worktree_dirs); a submodule's or --separate-git-dir's folder,
/// alone. Never git's search, never a .git/commondir followed.
pub fn ugit_dirs(top: impl AsRef<OsStr>) -> Option<(OsString, OsString)> {
    let top = top.as_ref();
    let dotgit = slash(top, ".git");
    if is_dir(&dotgit) && !is_link(&dotgit) {
        let d = dotgit.into_os_string();
        return Some((d.clone(), d));
    }
    if let Some((common, gd)) = worktree_pair(top) {
        // a linked worktree, inside its main checkout or not
        return Some((gd.into_os_string(), common.into_os_string()));
    }
    if is_file(&dotgit) && !is_link(&dotgit) {
        // a submodule's or --separate-git-dir's: that folder, alone
        let gd = real(&gitdir_of(&dotgit, Path::new(top))?)?;
        if !is_dir(&gd) {
            return None;
        }
        let d = gd.into_os_string();
        return Some((d.clone(), d));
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
/// repository it takes, having said so on stderr.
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
/// nothing. Its status, and the path it printed, without the newline.
pub fn undo_top(dir: impl AsRef<OsStr>) -> (i32, OsString) {
    match undo_top_git(dir.as_ref()).output() {
        Ok(o) => {
            use std::os::unix::process::ExitStatusExt;
            let st = o.status.code().unwrap_or_else(|| 128 + o.status.signal().unwrap_or(0));
            let mut top = o.stdout;
            while top.last() == Some(&b'\n') {
                top.pop();
            }
            (st, OsString::from_vec(top))
        }
        Err(e) => (if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }, OsString::new()),
    }
}

/// The git command undo_top runs.
fn undo_top_git(dir: &OsStr) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(UGIT_SAFE).args(["rev-parse", "--show-toplevel"]).stderr(Stdio::null());
    c
}

#[cfg(test)]
mod tests;
