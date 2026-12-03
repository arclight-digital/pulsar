//! The snapshot of a session's files as its agent's turn ended,
//! refs/pulsar/turn/<session>/<time>, for agent diff --last-turn. Taken by
//! agent notify at each turn's end (Claude's Stop, Pulsar's turn-end hooks
//! for Codex and agy), in the background; the last UNDO_TURNS are kept.
//!
//! Every git call on the project goes through ugit, which names the
//! repository from the files and turns off what would run a command out of
//! them.
//!
//! (Port of cli/lib/undo.sh's undo_snapshot_turn, with what it uses:
//! undo.sh's undo_tree and session_top, git.sh's ugit, ugit_dirs,
//! worktree_dirs, undo_top and UGIT_SAFE, and common.sh's safe_fs. The
//! same code as the front's agent undo and diff port has, kept here until
//! the two meet.)

use super::*;

/// git's own options on every call on a project's files: nothing it would
/// take from the repository's files runs a command (git.sh's UGIT_SAFE).
const UGIT_SAFE: [&str; 20] = [
    "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "diff.external=", "-c",
    "diff.ignoreSubmodules=all", "-c", "submodule.recurse=false", "-c", "status.submoduleSummary=false", "-c",
    "protocol.allow=never", "-c", "core.sshCommand=false", "-c", "credential.helper=", "-c", "core.askPass=false",
];

fn max_bytes() -> String {
    common::env_or("PULSAR_UNDO_MAX_BYTES", "52428800")
}

/// A number in bash's arithmetic: 0x.. hexadecimal, 0.. octal, else
/// decimal (0 for what isn't one).
fn arith(s: &str) -> i64 {
    let t = s.trim();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).unwrap_or(0)
    } else if t.len() > 1 && t.starts_with('0') {
        i64::from_str_radix(&t[1..], 8).unwrap_or(0)
    } else {
        t.parse::<i64>().unwrap_or(0)
    };
    if neg {
        -v
    } else {
        v
    }
}

/// `$(date <fmt>)`
fn date(fmt: &str) -> B {
    let (_, o) = run::capture(Command::new("date").arg(fmt), None, false);
    subst_b(&o)
}

/// `$(mktemp <template>)`: the name, or None where mktemp failed.
fn mktemp(template: &[u8]) -> Option<B> {
    let (st, o) = run::capture(Command::new("mktemp").arg(os(template)), None, false);
    if st != 0 {
        return None;
    }
    Some(subst_b(&o))
}

/// `IFS= read -r -d <delim> v` over a command's output: every whole record
/// (a last one with no delimiter is never seen by the loop).
fn records(data: &[u8], delim: u8) -> Vec<B> {
    let mut v = Vec::new();
    let mut rest = data;
    while let Some(i) = rest.iter().position(|&b| b == delim) {
        v.push(rest[..i].to_vec());
        rest = &rest[i + 1..];
    }
    v
}

/// `${e#*<c>}`: after the first c (all of e when there's none)
fn after(e: &[u8], c: u8) -> &[u8] {
    match e.iter().position(|&b| b == c) {
        Some(i) => &e[i + 1..],
        None => e,
    }
}

/// coreutils' dirname, of bytes
fn dirname_b(p: &[u8]) -> B {
    let mut t = p;
    while t.len() > 1 && t.ends_with(b"/") {
        t = &t[..t.len() - 1];
    }
    match t.iter().rposition(|&b| b == b'/') {
        None => b".".to_vec(),
        Some(i) => {
            let mut d = &t[..i];
            while d.ends_with(b"/") {
                d = &d[..d.len() - 1];
            }
            if d.is_empty() {
                b"/".to_vec()
            } else {
                d.to_vec()
            }
        }
    }
}

/// coreutils' basename, of bytes
fn basename_b(p: &[u8]) -> B {
    let mut t = p;
    while t.len() > 1 && t.ends_with(b"/") {
        t = &t[..t.len() - 1];
    }
    if t == b"/" {
        return t.to_vec();
    }
    match t.iter().rposition(|&b| b == b'/') {
        None => t.to_vec(),
        Some(i) => t[i + 1..].to_vec(),
    }
}

/// `$(head -n 1 file)`
fn head1(p: &[u8]) -> B {
    match std::fs::read(path(p)) {
        Ok(d) => {
            let l = match d.iter().position(|&b| b == b'\n') {
                Some(i) => &d[..i],
                None => &d[..],
            };
            subst_b(l)
        }
        Err(e) => {
            common::flush();
            eprintln!("head: cannot open '{}' for reading: {}", lossy(p), common::strerror(&e));
            B::new()
        }
    }
}

/// `$(realpath -e p 2>/dev/null)`, None where it fails
fn realpath_e(p: &[u8]) -> Option<B> {
    let (st, o) = run::capture(Command::new("realpath").arg("-e").arg(os(p)), None, true);
    if st != 0 {
        return None;
    }
    Some(subst_b(&o))
}

/// `$(realpath -m p)`
fn realpath_m(p: &[u8]) -> B {
    let (_, o) = run::capture(Command::new("realpath").arg("-m").arg(os(p)), None, false);
    subst_b(&o)
}

/// `gitdir: <path>` from a .git file, relative to its folder: None when
/// the line isn't one.
fn gitdir_line(dir: &[u8], line: &[u8]) -> Option<B> {
    let gd = line.strip_prefix(b"gitdir: ")?;
    Some(if gd.starts_with(b"/") { gd.to_vec() } else { cat(&[dir, b"/", gd]) })
}

/// worktree_dirs <wt>: (common git directory, its own git directory), when
/// wt is a linked worktree, wherever it is. Read from the files, not by
/// asking git, and every link checked both ways: a worktree whose pointers
/// have been bent is not one.
fn worktree_dirs(wt: &[u8]) -> Option<(B, B)> {
    let dotgit = cat(&[wt, b"/.git"]);
    if !(is_file(&dotgit) && !is_link(&dotgit)) {
        return None;
    }
    let gd = gitdir_line(wt, &head1(&dotgit))?;
    let gd = realpath_e(&gd)?;
    if !(is_file(&cat(&[&gd, b"/commondir"])) && is_file(&cat(&[&gd, b"/gitdir"]))) {
        return None;
    }
    let common = head1(&cat(&[&gd, b"/commondir"]));
    let common = if common.starts_with(b"/") { common } else { cat(&[&gd, b"/", &common]) };
    let common = realpath_e(&common)?;
    if !(basename_b(&common) == b".git" && dirname_b(&gd) == cat(&[&common, b"/worktrees"])) {
        return None;
    }
    let back = head1(&cat(&[&gd, b"/gitdir"]));
    if realpath_m(&back) != dotgit {
        return None;
    }
    let mg = cat(&[&dirname_b(&common), b"/.git"]);
    if !(is_dir(&mg) && !is_link(&mg)) {
        return None;
    }
    Some((common, gd))
}

/// The repository for a project's files: (GIT_DIR, GIT_COMMON_DIR), from
/// the files, never git's search.
fn ugit_dirs(top: &[u8]) -> Option<(B, B)> {
    let dotgit = cat(&[top, b"/.git"]);
    if is_dir(&dotgit) && !is_link(&dotgit) {
        return Some((dotgit.clone(), dotgit));
    }
    if let Some((common, gd)) = worktree_dirs(top) {
        // a linked worktree, inside its main checkout or not
        return Some((gd, common));
    }
    if is_file(&dotgit) && !is_link(&dotgit) {
        // a submodule's or --separate-git-dir's: that folder, alone
        let gd = gitdir_line(top, &head1(&dotgit))?;
        let gd = realpath_e(&gd)?;
        if !is_dir(&gd) {
            return None;
        }
        return Some((gd.clone(), gd));
    }
    None
}

/// One ugit call: `ugit <top> <args>`, with variables of its own in front
/// (GIT_INDEX_FILE=... ugit ...).
struct Ugit<'a> {
    top: &'a [u8],
    args: Vec<OsString>,
    env: Vec<(&'static str, OsString)>,
    quiet: bool,
}

fn ugit<'a>(top: &'a [u8], args: &[&OsStr]) -> Ugit<'a> {
    Ugit { top, args: args.iter().map(|a| a.to_os_string()).collect(), env: Vec::new(), quiet: false }
}

impl<'a> Ugit<'a> {
    fn env(mut self, k: &'static str, v: &OsStr) -> Self {
        self.env.push((k, v.to_os_string()));
        self
    }
    /// `2>/dev/null`
    fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }
    /// git on the files, or None (and git's own words, unless quiet) for a
    /// folder that isn't a repository: status 128.
    fn cmd(&self) -> Option<Command> {
        let Some((dir, common)) = ugit_dirs(self.top) else {
            if !self.quiet {
                common::flush();
                eprintln!("fatal: not a git repository: {}", lossy(self.top));
            }
            return None;
        };
        let mut c = Command::new("git");
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.env("GIT_DIR", os(&dir)).env("GIT_COMMON_DIR", os(&common)).env("GIT_WORK_TREE", os(self.top));
        c.arg("-C").arg(os(self.top)).args(UGIT_SAFE).args(&self.args);
        if self.quiet {
            c.stderr(Stdio::null());
        }
        Some(c)
    }
    /// its status and output, `$(...)`'s way
    fn subst(&self) -> (i32, B) {
        let (st, o) = self.capture();
        (st, subst_b(&o))
    }
    /// its status and the bytes it printed
    fn capture(&self) -> (i32, B) {
        match self.cmd() {
            Some(mut c) => run::capture(&mut c, None, self.quiet),
            None => (128, B::new()),
        }
    }
    /// its status, its output where the caller's goes
    fn status(&self) -> i32 {
        match self.cmd() {
            Some(mut c) => run::status(&mut c),
            None => 128,
        }
    }
    /// its status, its stdout thrown away (`>/dev/null`)
    fn status_null(&self) -> i32 {
        match self.cmd() {
            Some(mut c) => {
                c.stdout(Stdio::null());
                run::status(&mut c)
            }
            None => 128,
        }
    }
}

/// undo_top <dir>: the top of the repository a folder is in, found by
/// git's own search (with ugit's options; it runs nothing).
fn undo_top(d: &[u8]) -> Option<B> {
    let mut c = Command::new("git");
    c.arg("-C").arg(os(d)).args(UGIT_SAFE).args(["rev-parse", "--show-toplevel"]);
    let (st, o) = run::capture(&mut c, None, true);
    if st != 0 {
        return None;
    }
    Some(subst_b(&o))
}

/// session_top <session>: the repository a session's snapshots live in, as
/// its start found it (top= in its record), not found again: an agent could
/// make a repository of its own in the session's folder since. A record
/// from before that was kept: found from its folder.
fn session_top(s: &[u8]) -> Option<B> {
    if let Some(t) = session_get(s, "top") {
        if !t.is_empty() {
            return if is_dir(&t) { Some(t) } else { None };
        }
    }
    let d = session_get(s, "dir")?;
    if !is_dir(&d) {
        return None;
    }
    undo_top(&d)
}

/// undo_tree <top> <message>: a commit of the working files, tracked and
/// untracked alike, built on a copy of the real index (so only what changed
/// is read again, and nothing of the user's index is touched). Not in it:
/// files git ignores, repositories inside the project, and untracked files
/// over UNDO_MAX_BYTES, named in the message. None where git failed.
fn undo_tree(top: &[u8], msg: &[u8]) -> Option<B> {
    let (st, _gd) = ugit(top, &[o("rev-parse"), o("--path-format=absolute"), o("--git-dir")]).subst();
    if st != 0 {
        return None;
    }
    let (st, idx) = ugit(top, &[o("rev-parse"), o("--path-format=absolute"), o("--git-path"), o("index")]).subst();
    if st != 0 {
        return None;
    }
    // a copy of the index in a folder of the user's own, not the agent's
    let mut rt = env_b("XDG_RUNTIME_DIR");
    if rt.is_empty() {
        rt = env_or_b("TMPDIR", b"/tmp");
    }
    let tmp = mktemp(&cat(&[&rt, b"/pulsar-undo-index.XXXXXX"]))?;
    // the agent writes the index as it commits: copied as opened, never
    // through a link or from a FIFO (safe_fs)
    let mut c = safe_fs(None, &[o("copy"), os(&idx), os(&tmp)]);
    if run::status_quiet(&mut c) != 0 {
        rm_f(&[&tmp]);
    }
    let mut skip: Vec<B> = Vec::new();
    let mut skipped: Vec<B> = Vec::new();
    // a repository inside the project, as the index has it (a gitlink): kept
    // as it is there, never looked into, so no config of its runs anything
    let (_, ls) = ugit(top, &[o("ls-files"), o("-s"), o("-z")]).env("GIT_INDEX_FILE", os(&tmp)).quiet().capture();
    for f in records(&ls, 0) {
        if f.starts_with(b"160000 ") {
            skip.push(cat(&[b":(exclude,literal)", after(&f, b'\t')]));
        }
    }
    let (_, others) = ugit(top, &[o("ls-files"), o("-z"), o("--others"), o("--exclude-standard")]).capture();
    let max = max_bytes();
    for f in records(&others, 0) {
        // a repository inside the project that isn't in the index (git lists
        // it as a folder): its own, not looked into either
        if let Some(d) = f.strip_suffix(b"/") {
            skip.push(cat(&[b":(exclude,literal)", d]));
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(path(&cat(&[top, b"/", &f]))) else { continue };
        if test_le(&m.len().to_string(), &max) {
            continue;
        }
        skip.push(cat(&[b":(exclude,literal)", &f]));
        skipped.push(f);
    }
    let mut msg = msg.to_vec();
    if !skipped.is_empty() {
        let names: Vec<&[u8]> = skipped.iter().map(|v| v.as_slice()).collect();
        msg.extend_from_slice(format!("\n\nNot in it (untracked, over {} MB):\n", arith(&max) / 1048576).as_bytes());
        msg.extend_from_slice(&names.join(&b'\n'));
    }
    let mut add: Vec<&OsStr> = vec![o("add"), o("-A"), o("--"), o(".")];
    add.extend(skip.iter().map(|s| os(s)));
    let ok = ugit(top, &add).env("GIT_INDEX_FILE", os(&tmp)).quiet().status_null() == 0;
    let tree = if ok {
        let (st, t) = ugit(top, &[o("write-tree")]).env("GIT_INDEX_FILE", os(&tmp)).subst();
        if st == 0 {
            Some(t)
        } else {
            None
        }
    } else {
        None
    };
    rm_f(&[&tmp]);
    let tree = tree?;
    let (st, head) = ugit(top, &[o("rev-parse"), o("-q"), o("--verify"), o("HEAD")]).subst();
    let head = if st != 0 { B::new() } else { head };
    let mut args: Vec<&OsStr> = vec![o("commit-tree"), os(&tree)];
    if !head.is_empty() {
        args.extend([o("-p"), os(&head)]);
    }
    args.extend([o("-m"), os(&msg)]);
    let (st, c) = ugit(top, &args)
        .env("GIT_AUTHOR_NAME", o("Pulsar"))
        .env("GIT_AUTHOR_EMAIL", o("pulsar@localhost"))
        .env("GIT_COMMITTER_NAME", o("Pulsar"))
        .env("GIT_COMMITTER_EMAIL", o("pulsar@localhost"))
        .subst();
    if st != 0 {
        return None;
    }
    Some(c)
}

/// undo_snapshot_turn <session>, run in a subshell of its own under
/// errexit: a failing trim of the old snapshots ends it.
pub(super) fn undo_snapshot_turn(s: &[u8]) {
    let Some(top) = session_top(s) else { return };
    let when = date("+%Y-%m-%d %H:%M");
    let Some(c) = undo_tree(&top, &cat(&[b"pulsar: ", s, b" turn ended ", &when])) else { return };
    let r = cat(&[b"refs/pulsar/turn/", s, b"/", &date("+%s%N")]);
    if ugit(&top, &[o("update-ref"), os(&r), os(&c)]).status() != 0 {
        return;
    }
    let keep = common::env_or("PULSAR_UNDO_TURNS", "3");
    let prefix = cat(&[b"refs/pulsar/turn/", s, b"/"]);
    let (_, refs) =
        ugit(&top, &[o("for-each-ref"), o("--sort=-refname"), o("--format=%(refname)"), os(&prefix)]).capture();
    let mut n = 0;
    for old in records(&refs, b'\n') {
        n += 1;
        if !test_le(&n.to_string(), &keep) {
            errexit(ugit(&top, &[o("update-ref"), o("-d"), os(&old)]).status());
        }
    }
}
