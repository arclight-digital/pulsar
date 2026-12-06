//! pulsar agent undo and agent diff: a session's checkout against the
//! snapshots taken as it started (refs/pulsar/undo/<session>/<time>) and as
//! its agent's turns ended (refs/pulsar/turn/<session>/<time>).
//!
//! An undo restores files and deletes the ones added since; it never moves
//! a branch. Commits made since stay, and are named. What the files were
//! just before the undo is kept too (refs/pulsar/undone/<session>/...), so
//! --redo takes the undo back. So an undo never overwrites or deletes a
//! file that copy does not hold (one git ignores now, one grown over the
//! limit), and never touches a path git ignores, by today's rules or by the
//! snapshot's: it leaves those as they are, and names them. agent diff
//! compares the snapshot an undo goes back to (or the last commit, or the
//! last turn) with the files as they are now.
//!
//! Every git call on the project goes through ugit, which names the
//! repository from the files and turns off what would run a command out of
//! them (pulsar_core::git). The snapshots are taken by agent run --tmux
//! (undo_snapshot_start, here, for tmux.rs) and by agent notify
//! (undo_snapshot_turn, here). Files are copied and deleted through
//! pulsar_core::safe_fs, which never follows a symbolic link.

use crate::common::{self, die, exit, out, out_bytes};
// git's own options on every call on a project's files
use pulsar_core::git::UGIT_SAFE;
// a command's output without its last newlines and NUL bytes, and the
// same with a warning for a NUL byte
use crate::run::{self, trimmed_bytes as trimmed_b, trimmed_bytes_warn as text_warn};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::process::{Command, Stdio};

type B = Vec<u8>;

fn os(b: &[u8]) -> &OsStr {
    OsStr::from_bytes(b)
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}


const UNDO_USAGE: &str = "usage: pulsar agent undo <session> [--list | --to <n> | --redo] [--yes | --dry-run]";
const DIFF_USAGE: &str =
    "usage: pulsar agent diff <session> [--uncommitted | --last-turn] [--stat | --files --json] [-- <path>]";

// ---------------------------------------------------------------------------
// The environment, files and small tests
// ---------------------------------------------------------------------------

/// A variable of the environment as bytes; empty where it is unset.
fn env_b(name: &str) -> B {
    std::env::var_os(name).map(|v| v.into_vec()).unwrap_or_default()
}

/// A variable of the environment as bytes; the default where it is unset
/// or empty.
fn env_or_b(name: &str, default: &[u8]) -> B {
    let v = env_b(name);
    if v.is_empty() {
        default.to_vec()
    } else {
        v
    }
}

fn max_bytes() -> String {
    common::env_or("PULSAR_UNDO_MAX_BYTES", "52428800")
}

fn path(b: &[u8]) -> &Path {
    Path::new(os(b))
}

fn is_dir(b: &[u8]) -> bool {
    !b.is_empty() && std::fs::metadata(path(b)).map_or(false, |m| m.is_dir())
}

fn is_file(b: &[u8]) -> bool {
    !b.is_empty() && std::fs::metadata(path(b)).map_or(false, |m| m.is_file())
}

fn exists(b: &[u8]) -> bool {
    !b.is_empty() && std::fs::metadata(path(b)).is_ok()
}

fn is_link(b: &[u8]) -> bool {
    !b.is_empty() && std::fs::symlink_metadata(path(b)).map_or(false, |m| m.file_type().is_symlink())
}

/// Whether this user may read the path.
fn readable(b: &[u8]) -> bool {
    let Ok(c) = std::ffi::CString::new(b) else { return false };
    !b.is_empty() && unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::R_OK, libc::AT_EACCESS) == 0 }
}

/// Both are numbers, and a <= b. The first that is no number is said.
fn at_most(a: &str, b: &str) -> bool {
    let Some(x) = common::int_or_say(a) else { return false };
    common::int_or_say(b).is_some_and(|y| x <= y)
}

/// The size limit in MB; for a limit that isn't a number, a line saying
/// so and None.
fn max_mb() -> Option<i64> {
    let max = max_bytes();
    let n = common::int(&max);
    if n.is_none() {
        common::flush();
        eprintln!("pulsar: {max}: not a number");
    }
    n.map(|n| n / 1048576)
}

/// A path with HOME at its start written as ~.
fn tilde(p: &[u8]) -> B {
    let h = env_b("HOME");
    match p.strip_prefix(h.as_slice()) {
        Some(rest) => joined(&[b"~", rest]),
        None => p.to_vec(),
    }
}

/// Byte strings one after another.
fn joined(parts: &[&[u8]]) -> B {
    parts.concat()
}

/// The time now in a chrono format, as bytes.
fn time_now(fmt: &str) -> B {
    chrono::Local::now().format(fmt).to_string().into_bytes()
}

/// A scratch file removed; why on stderr when it is there and can't be.
fn discard(p: &[u8]) {
    if let Err(e) = std::fs::remove_file(path(p)) {
        if e.kind() != std::io::ErrorKind::NotFound {
            common::flush();
            eprintln!("pulsar: {}: {}", lossy(p), e);
        }
    }
}

/// A scratch file or folder that tempfile made, kept: its path. None, and
/// why on stderr, where it could not be made.
fn kept<T>(made: std::io::Result<T>, keep: impl FnOnce(T) -> Option<std::path::PathBuf>) -> Option<B> {
    use std::os::unix::ffi::OsStringExt;
    match made.map(keep) {
        Ok(Some(p)) => Some(p.into_os_string().into_vec()),
        Ok(None) => None,
        Err(e) => {
            common::flush();
            eprintln!("pulsar: no scratch file: {e}");
            None
        }
    }
}

/// die's message without its exit, for a step whose caller decides what
/// its failure ends.
fn die_note(msg: &[u8]) {
    common::flush();
    let c = common::colors();
    let m = joined(&[c.fail.as_bytes(), b"pulsar:", c.reset.as_bytes(), b" ", msg, b"\n"]);
    use std::io::Write;
    let _ = std::io::stderr().write_all(&m);
}

fn die_b(msg: &[u8]) -> ! {
    die_note(msg);
    std::process::exit(1)
}

/// A command's output as records that each end in `delim`. `read` gives
/// the next record and whether it was whole: false for a last record with
/// no delimiter after it, and false with an empty record at the end.
struct Recs<'a> {
    data: &'a [u8],
    pos: usize,
    delim: u8,
}

impl<'a> Recs<'a> {
    fn new(data: &'a [u8], delim: u8) -> Recs<'a> {
        Recs { data, pos: 0, delim }
    }
    fn read(&mut self) -> (bool, B) {
        if self.pos >= self.data.len() {
            return (false, B::new());
        }
        let rest = &self.data[self.pos..];
        match rest.iter().position(|&b| b == self.delim) {
            Some(i) => {
                self.pos += i + 1;
                (true, rest[..i].to_vec())
            }
            None => {
                self.pos = self.data.len();
                (false, rest.to_vec())
            }
        }
    }
    /// Every whole record. A last one with no delimiter is left out.
    fn all(mut self) -> Vec<B> {
        let mut v = Vec::new();
        loop {
            let (ok, r) = self.read();
            if !ok {
                return v;
            }
            v.push(r);
        }
    }
}

/// Each line of a text, the last one too when it has no newline.
fn lines_of(o: &[u8]) -> Vec<B> {
    if o.is_empty() {
        return Vec::new();
    }
    let t = o.strip_suffix(b"\n").unwrap_or(o);
    t.split(|&b| b == b'\n').map(|l| l.to_vec()).collect()
}

/// What comes before the first `c` in `e`; all of `e` when there's none.
fn before(e: &[u8], c: u8) -> &[u8] {
    match e.iter().position(|&b| b == c) {
        Some(i) => &e[..i],
        None => e,
    }
}

/// What comes after the first `c` in `e`; all of `e` when there's none.
fn after(e: &[u8], c: u8) -> &[u8] {
    match e.iter().position(|&b| b == c) {
        Some(i) => &e[i + 1..],
        None => e,
    }
}

/// The items one after another, a NUL byte after each.
fn nul_list(v: &[B]) -> B {
    let mut o = B::new();
    for p in v {
        o.extend_from_slice(p);
        o.push(0);
    }
    o
}

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------
// git on a project's files
// ---------------------------------------------------------------------------

/// One git call on the files under `top`, with environment variables of
/// its own (GIT_INDEX_FILE) where it needs them.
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
    /// Its stderr is thrown away.
    fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }
    /// git on the files, or None (and git's own words, unless quiet) for a
    /// folder that isn't a repository: status 128.
    fn cmd(&self) -> Option<Command> {
        let Some((dir, common)) = pulsar_core::git::ugit_dirs(os(self.top)) else {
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
        c.env("GIT_DIR", dir).env("GIT_COMMON_DIR", common).env("GIT_WORK_TREE", os(self.top));
        c.arg("-C").arg(os(self.top)).args(UGIT_SAFE).args(&self.args);
        if self.quiet {
            c.stderr(Stdio::null());
        }
        Some(c)
    }
    /// its status, and its output without the last newlines and NUL bytes
    fn trimmed(&self) -> (i32, B) {
        let (st, o) = self.capture(None);
        (st, trimmed_b(&o))
    }
    /// its status and the bytes it printed, given what's on its stdin
    fn capture(&self, input: Option<&[u8]>) -> (i32, B) {
        match self.cmd() {
            Some(mut c) => run::capture(&mut c, input, self.quiet),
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
    /// its status, its stdout thrown away
    fn status_no_stdout(&self) -> i32 {
        match self.cmd() {
            Some(mut c) => {
                c.stdout(Stdio::null());
                run::status(&mut c)
            }
            None => 128,
        }
    }
    /// its status, given its stdin
    fn status_in(&self, input: &[u8]) -> i32 {
        match self.cmd() {
            Some(mut c) => {
                c.stdin(Stdio::piped());
                common::flush();
                match c.spawn() {
                    Ok(mut ch) => {
                        let w = ch.stdin.take().map(|si| run::writer(si, input.to_vec()));
                        let st = ch.wait().map(run::code).unwrap_or(1);
                        if let Some(w) = w {
                            let _ = w.join();
                        }
                        st
                    }
                    Err(e) => run::not_started(c.get_program(), &e, self.quiet),
                }
            }
            None => 128,
        }
    }
}

fn o<S: AsRef<OsStr> + ?Sized>(s: &S) -> &OsStr {
    s.as_ref()
}

/// undo_top <dir>: the top of the repository a folder is in, found by
/// git's own search (with ugit's options; it runs nothing).
fn undo_top(d: &[u8]) -> Option<B> {
    match pulsar_core::git::undo_top(os(d)) {
        (0, t) => Some(t.into_vec()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Sessions: their records and their tmux server
// ---------------------------------------------------------------------------

fn agent_sessions() -> B {
    let st = env_b("XDG_STATE_HOME");
    let st = if st.is_empty() { joined(&[&env_b("HOME"), b"/.local/state"]) } else { st };
    env_or_b("PULSAR_AGENT_SESSIONS", &joined(&[&st, b"/pulsar/agents"]))
}

/// One key of a session's record. The record is key=value lines; a last
/// line with no newline is not read, and NUL bytes are dropped.
fn session_get(s: &[u8], key: &str) -> Option<B> {
    let f = joined(&[&agent_sessions(), b"/", s, b".session"]);
    if !readable(&f) {
        return None;
    }
    let data = std::fs::read(path(&f)).ok()?;
    let data: B = data.into_iter().filter(|&b| b != 0).collect();
    for l in data.split_inclusive(|&b| b == b'\n') {
        let Some(l) = l.strip_suffix(b"\n") else { break };
        let (k, mut v) = match l.iter().position(|&b| b == b'=') {
            Some(i) => (&l[..i], &l[i + 1..]),
            None => (l, &l[l.len()..]),
        };
        // the value is the rest of the line, less a trailing "=" when
        // what's left holds no other "=" ("b=" is b, "d==" stays)
        if let Some(t) = v.strip_suffix(b"=") {
            if !t.contains(&b'=') {
                v = t;
            }
        }
        if k == key.as_bytes() {
            return Some(v.to_vec());
        }
    }
    None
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

/// tmux, on the agents' server; the config only matters when this starts it
fn atmux(args: &[&OsStr]) -> Command {
    let sock = common::env_or("PULSAR_AGENT_TMUX_SOCKET", "pulsar-agents");
    let conf = env_or_b("PULSAR_AGENT_TMUX_CONF", b"/usr/share/pulsar/agents-tmux.conf");
    let mut c = Command::new("tmux");
    c.arg("-L").arg(sock);
    if readable(&conf) {
        c.arg("-f").arg(os(&conf));
    }
    c.args(args);
    c
}

/// Whether the agents' tmux server has a session of this exact name.
fn atmux_running(s: &[u8]) -> bool {
    run::status_quiet(&mut atmux(&[o("has-session"), o("-t"), os(&joined(&[b"=", s]))])) == 0
}

/// screen_key <session>: its size and a hash of its screen, as the alert
/// was marked against
fn screen_key(s: &[u8]) -> Option<B> {
    let t = joined(&[b"=", s, b":"]);
    let (st, size) =
        run::capture(&mut atmux(&[o("display"), o("-p"), o("-t"), os(&t), o("#{pane_width}x#{pane_height}")]), None, true);
    let size = trimmed_b(&size);
    if st != 0 || size.is_empty() {
        return None;
    }
    // the first 16 hex digits of the MD5 of what the pane shows
    let (_, shown) = run::capture(&mut atmux(&[o("capture-pane"), o("-p"), o("-t"), os(&t)]), None, true);
    let sum: String = <md5::Md5 as md5::Digest>::digest(&shown).iter().take(8).map(|b| format!("{b:02x}")).collect();
    Some(joined(&[&size, b":", sum.as_bytes()]))
}

/// alert_now <session>: the session's alert as it stands (tmux's stderr
/// is thrown away). A Codex or agy one lasts while the
/// screen is the one the turn ended on; a new size only moves that baseline.
fn alert_now(s: &[u8]) -> B {
    let t = joined(&[b"=", s, b":"]);
    let (st, a) = run::capture(&mut atmux(&[o("show-options"), o("-v"), o("-t"), os(&t), o("@pulsar-alert")]), None, true);
    let a = if st != 0 { B::new() } else { trimmed_b(&a) };
    if a.is_empty() {
        return B::new();
    }
    let (st, k) =
        run::capture(&mut atmux(&[o("show-options"), o("-v"), o("-t"), os(&t), o("@pulsar-alert-screen")]), None, true);
    let k = if st != 0 { B::new() } else { trimmed_b(&k) };
    if !k.is_empty() {
        if let Some(now) = screen_key(s) {
            if before(&now, b':') != before(&k, b':') {
                run::status_quiet(&mut atmux(&[
                    o("set-option"),
                    o("-t"),
                    os(&t),
                    o("@pulsar-alert-screen"),
                    os(&now),
                ]));
            } else if now != k {
                return B::new();
            }
        }
    }
    joined(&[&a, b"\n"])
}

// ---------------------------------------------------------------------------
// The snapshot of the files as they are now
// ---------------------------------------------------------------------------

/// undo_tree <top> <message>: a commit of the working files, tracked and
/// untracked alike, built on a copy of the real index (so only what changed
/// is read again, and nothing of the user's index is touched). Not in it:
/// files git ignores, repositories inside the project, and untracked files
/// over UNDO_MAX_BYTES, named in the message. None where git failed.
fn undo_tree(top: &[u8], msg: &[u8]) -> Option<B> {
    let (st, _gd) = ugit(top, &[o("rev-parse"), o("--path-format=absolute"), o("--git-dir")]).trimmed();
    if st != 0 {
        return None;
    }
    let (st, idx) = ugit(top, &[o("rev-parse"), o("--path-format=absolute"), o("--git-path"), o("index")]).trimmed();
    if st != 0 {
        return None;
    }
    // a copy of the index in a folder of the user's own, not the agent's
    let mut rt = env_b("XDG_RUNTIME_DIR");
    if rt.is_empty() {
        rt = env_or_b("TMPDIR", b"/tmp");
    }
    let tmp = kept(tempfile::Builder::new().prefix("pulsar-undo-index.").tempfile_in(path(&rt)), |f| f.keep().ok().map(|(_, p)| p))?;
    // the agent writes the index as it commits: copied as opened, never
    // through a link or from a FIFO (safe_fs)
    if pulsar_core::safe_fs::copy(os(&idx), os(&tmp)).is_err() {
        discard(&tmp);
    }
    let mut skip: Vec<B> = Vec::new();
    let mut skipped: Vec<B> = Vec::new();
    // a repository inside the project, as the index has it (a gitlink): kept
    // as it is there, never looked into, so no config of its runs anything
    let (_, ls) = ugit(top, &[o("ls-files"), o("-s"), o("-z")]).env("GIT_INDEX_FILE", os(&tmp)).quiet().capture(None);
    for f in Recs::new(&ls, 0).all() {
        if f.starts_with(b"160000 ") {
            skip.push(joined(&[b":(exclude,literal)", after(&f, b'\t')]));
        }
    }
    let (_, others) = ugit(top, &[o("ls-files"), o("-z"), o("--others"), o("--exclude-standard")]).capture(None);
    let max = max_bytes();
    for f in Recs::new(&others, 0).all() {
        // a repository inside the project that isn't in the index (git lists
        // it as a folder): its own, not looked into either
        if let Some(d) = f.strip_suffix(b"/") {
            skip.push(joined(&[b":(exclude,literal)", d]));
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(path(&joined(&[top, b"/", &f]))) else { continue };
        if at_most(&m.len().to_string(), &max) {
            continue;
        }
        skip.push(joined(&[b":(exclude,literal)", &f]));
        skipped.push(f);
    }
    let mut msg = msg.to_vec();
    if !skipped.is_empty() {
        let names: Vec<&[u8]> = skipped.iter().map(|v| v.as_slice()).collect();
        // a size limit that is no number ends this snapshot, not the run
        let Some(mb) = max_mb() else {
            discard(&tmp);
            return None;
        };
        msg.extend_from_slice(format!("\n\nNot in it (untracked, over {mb} MB):\n").as_bytes());
        msg.extend_from_slice(&names.join(&b'\n'));
    }
    let mut add: Vec<&OsStr> = vec![o("add"), o("-A"), o("--"), o(".")];
    add.extend(skip.iter().map(|s| os(s)));
    let ok = {
        let g = ugit(top, &add).env("GIT_INDEX_FILE", os(&tmp)).quiet();
        g.status_no_stdout() == 0
    };
    let tree = if ok {
        let (st, t) = ugit(top, &[o("write-tree")]).env("GIT_INDEX_FILE", os(&tmp)).trimmed();
        if st == 0 {
            Some(t)
        } else {
            None
        }
    } else {
        None
    };
    discard(&tmp);
    let tree = tree?;
    let (st, head) = ugit(top, &[o("rev-parse"), o("-q"), o("--verify"), o("HEAD")]).trimmed();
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
        .trimmed();
    if st != 0 {
        return None;
    }
    Some(c)
}

/// undo_snapshot_turn <session>: the files as a turn of its agent ended,
/// refs/pulsar/turn/<session>/<time>, for agent diff --last-turn; the last
/// UNDO_TURNS are kept. Agent notify runs it in a forked child of its
/// own: a failing trim of the old snapshots ends that child with its
/// status.
pub fn undo_snapshot_turn(s: &[u8]) {
    let Some(top) = session_top(s) else { return };
    let when = time_now("%Y-%m-%d %H:%M");
    let Some(c) = undo_tree(&top, &joined(&[b"pulsar: ", s, b" turn ended ", &when])) else { return };
    let r = joined(&[b"refs/pulsar/turn/", s, b"/", &time_now("%s%f")]);
    if ugit(&top, &[o("update-ref"), os(&r), os(&c)]).status() != 0 {
        return;
    }
    let keep = common::env_or("PULSAR_UNDO_TURNS", "3");
    let prefix = joined(&[b"refs/pulsar/turn/", s, b"/"]);
    let (_, refs) =
        ugit(&top, &[o("for-each-ref"), o("--sort=-refname"), o("--format=%(refname)"), os(&prefix)]).capture(None);
    let mut n = 0;
    for old in Recs::new(&refs, b'\n').all() {
        n += 1;
        if !at_most(&n.to_string(), &keep) {
            common::exit_unless_ok(ugit(&top, &[o("update-ref"), o("-d"), os(&old)]).status());
        }
    }
}

/// What undo_snapshot_start leaves for agent run --tmux: UNDO_SNAP_TOP and
/// UNDO_SNAP_REF (the snapshot it took, if it took one), UNDO_SNAP_BASE
/// (the start's, for the record) and UNDO_TOP (its repository, for the
/// record: session_top).
#[derive(Default)]
pub struct StartSnap {
    pub snap_top: B,
    pub snap_ref: B,
    pub snap_base: B,
    pub top: B,
}

/// undo_snapshot_start <session> <dir> <1 if this start begins the
/// session> <the snapshot of its start, from the record>. agent run
/// --tmux calls it directly: a failing trim of the old snapshots, or a
/// failing look for the oldest, ends the run with its status.
pub fn undo_snapshot_start(s: &[u8], dir: &[u8], new: bool, base: &[u8]) -> StartSnap {
    let mut r = StartSnap { snap_base: if new { B::new() } else { base.to_vec() }, ..Default::default() };
    // in the folder it ran in before: the repository found then, not one
    // an agent may have made there since
    let prev_top = (session_get(s, "dir").as_deref() == Some(dir))
        .then(|| session_get(s, "top"))
        .flatten()
        .filter(|t| is_dir(t));
    let top = match prev_top {
        Some(t) => t,
        None => undo_top(dir).unwrap_or_default(),
    };
    if top.is_empty() {
        common::flush();
        let m = joined(&[b"note: ", &tilde(dir), b" is not in a git repository, so pulsar agent undo has nothing to go back to\n"]);
        use std::io::Write;
        let _ = std::io::stderr().write_all(&m);
        return r;
    }
    r.top = top.clone();
    let what: &[u8] = if new { b"started" } else { b"restarted" };
    let Some(c) = undo_tree(&top, &joined(&[b"pulsar: ", s, b" ", what, b" ", &time_now("%Y-%m-%d %H:%M")])) else {
        common::flush();
        let m = joined(&[b"note: git could not snapshot ", &top, b"; pulsar agent undo ", s, b" has nothing new to go back to\n"]);
        use std::io::Write;
        let _ = std::io::stderr().write_all(&m);
        return r;
    };
    let rf = joined(&[b"refs/pulsar/undo/", s, b"/", &time_now("%s%f")]);
    if ugit(&top, &[o("update-ref"), os(&rf), os(&c)]).status() != 0 {
        return r;
    }
    r.snap_top = top.clone();
    r.snap_ref = rf.clone();
    let prefix = joined(&[b"refs/pulsar/undo/", s, b"/"]);
    if new {
        r.snap_base = rf;
    } else if base.is_empty()
        || ugit(&top, &[o("show-ref"), o("--verify"), o("--quiet"), os(base)]).status() != 0
    {
        // a record from before the start's snapshot was named: the oldest
        // one is the nearest there is, and is kept from now on
        let (st, oldest) = ugit(&top, &[o("for-each-ref"), o("--sort=refname"), o("--count=1"), o("--format=%(refname)"), os(&prefix)])
            .trimmed();
        common::exit_unless_ok(st);
        r.snap_base = oldest;
    }
    let keep = common::env_or("PULSAR_UNDO_KEEP", "10");
    let (_, refs) =
        ugit(&top, &[o("for-each-ref"), o("--sort=-refname"), o("--format=%(refname)"), os(&prefix)]).capture(None);
    let mut n = 0;
    for old in Recs::new(&refs, b'\n').all() {
        n += 1;
        if !at_most(&n.to_string(), &keep) && old != r.snap_base {
            common::exit_unless_ok(ugit(&top, &[o("update-ref"), o("-d"), os(&old)]).status());
        }
    }
    r
}

/// Deletes a snapshot's ref: a start tmux refused takes back the
/// snapshot it took. git's status.
pub fn undo_snapshot_drop(top: &[u8], r: &[u8]) -> i32 {
    ugit(top, &[o("update-ref"), o("-d"), os(r)]).status()
}

// ---------------------------------------------------------------------------
// What an undo does, and what it leaves
// ---------------------------------------------------------------------------

/// undo_ignored_then <top> <commit>, the paths NUL-separated: those git
/// ignored by <commit>'s rules (its own .gitignore files, with info/exclude
/// and core.excludesFile), NUL-separated, and whether git could tell.
fn undo_ignored_then(top: &[u8], c: &[u8], paths: &[u8]) -> (bool, B) {
    let (st, gd) = ugit(top, &[o("rev-parse"), o("--path-format=absolute"), o("--git-dir")]).trimmed();
    if st != 0 {
        return (false, B::new());
    }
    let Some(tmp) = kept(tempfile::tempdir(), |d| Some(d.keep())) else { return (false, B::new()) };
    let mut bad = false;
    let (_, tree) = ugit(top, &[o("ls-tree"), o("-r"), o("-z"), os(c)]).capture(None);
    for f in Recs::new(&tree, 0).all() {
        let mode = before(&f, b' ');
        let f = after(&f, b'\t');
        if mode != b"100644" && mode != b"100755" {
            continue;
        }
        if !joined(&[b"/", f]).ends_with(b"/.gitignore") {
            continue;
        }
        let dest = joined(&[&tmp, b"/", f]);
        if let Some(d) = path(&dest).parent() {
            if let Err(e) = std::fs::create_dir_all(d) {
                eprintln!("pulsar: {}: {e}", d.display());
            }
        }
        match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path(&dest)) {
            Ok(file) => {
                let spec = joined(&[c, b":", f]);
                match ugit(top, &[o("cat-file"), o("blob"), os(&spec)]).cmd() {
                    Some(mut cmd) => {
                        cmd.stdout(Stdio::from(file));
                        if run::status(&mut cmd) != 0 {
                            bad = true;
                        }
                    }
                    None => bad = true,
                }
            }
            Err(e) => {
                common::flush();
                eprintln!("pulsar: {}: {}", lossy(&dest), e);
                bad = true;
            }
        }
    }
    let (rc, outp) = if !bad {
        // host-git: ugit's options, its repository named: a scratch tree of
        // the snapshot's paths
        let mut cmd = Command::new("git");
        cmd.env("GIT_COMMON_DIR", os(&gd));
        cmd.arg("-C").arg(os(&tmp)).args(UGIT_SAFE);
        cmd.arg(os(&joined(&[b"--git-dir=", &gd]))).arg(os(&joined(&[b"--work-tree=", &tmp])));
        cmd.args(["check-ignore", "--no-index", "-z", "--stdin"]);
        run::capture(&mut cmd, Some(paths), false)
    } else {
        (2, B::new())
    };
    common::remove_inside(&lossy(&tmp), &common::env_or("TMPDIR", "/tmp"));
    (rc <= 1, outp)
}

/// What making the files match a snapshot takes, and what it must leave.
struct Plan {
    restore: Vec<B>,
    remove: Vec<B>,
    /// (path, why)
    skip: Vec<(B, String)>,
}

/// undo_plan <top> <now> <to>: <now> is the copy --redo puts back: a file
/// it does not hold is never overwritten, and a path git ignores is never
/// touched. None where git could not tell which files it ignores.
fn undo_plan(top: &[u8], now: &[u8], to: &[u8]) -> Option<Plan> {
    let mut plan = Plan { restore: Vec::new(), remove: Vec::new(), skip: Vec::new() };
    let mut added: Vec<B> = Vec::new();
    let mut gone: Vec<B> = Vec::new();
    let (st, raw) = ugit(top, &[o("diff-tree"), o("-r"), o("-z"), o("--no-renames"), o("--raw"), os(to), os(now)])
        .capture(None);
    // a snapshot git can't read is not "no difference"
    if st != 0 {
        die("git could not compare the files with that snapshot; nothing changed")
    }
    let mut r = Recs::new(&raw, 0);
    loop {
        let (ok, meta) = r.read();
        if !ok {
            break;
        }
        let (ok, p) = r.read();
        if !ok {
            break;
        }
        // gitlinks (submodules) are their own repositories
        if meta.starts_with(b":160000 ") || (meta.starts_with(b":") && contains(&meta[1..], b" 160000 ")) {
            continue;
        }
        let status = match meta.iter().rposition(|&b| b == b' ') {
            Some(i) => &meta[i + 1..],
            None => &meta[..],
        };
        match status {
            b"A" => added.push(p),     // made since: deleted
            b"D" => gone.push(p),      // not in <now>: written from <to>
            _ => plan.restore.push(p), // changed
        }
    }
    let outf = kept(tempfile::NamedTempFile::new(), |f| f.keep().ok().map(|(_, p)| p))?;
    let mut then_ign: std::collections::HashSet<B> = Default::default();
    let mut now_ign: std::collections::HashSet<B> = Default::default();
    if !added.is_empty() {
        let (ok, ign) = undo_ignored_then(top, to, &nul_list(&added));
        if !ok {
            discard(&outf);
            return None;
        }
        then_ign.extend(Recs::new(&ign, 0).all());
    }
    if !gone.is_empty() {
        let (rc, ign) = ugit(top, &[o("check-ignore"), o("-z"), o("--stdin")]).capture(Some(&nul_list(&gone)));
        if rc > 1 {
            discard(&outf);
            return None;
        }
        now_ign.extend(Recs::new(&ign, 0).all());
    }
    discard(&outf);
    let mut removing: std::collections::HashSet<B> = Default::default();
    for p in added {
        if then_ign.contains(&p) {
            plan.skip.push((p, "git ignored it then, and it is not the snapshot's to delete".into()));
        } else {
            removing.insert(p.clone());
            plan.remove.push(p);
        }
    }
    let max = max_bytes();
    for p in gone {
        let full = joined(&[top, b"/", &p]);
        // a file the agent made a folder of: back, once what's in the folder
        // (all of it made since, nothing else) is deleted
        let mut only = false;
        if is_dir(&full) && !is_link(&full) {
            only = true;
            for f in find_files(&full) {
                if !removing.contains(&joined(&[&p, b"/", &f])) {
                    only = false;
                    break;
                }
            }
        }
        if now_ign.contains(&p) {
            plan.skip.push((p, "git ignores it now".into()));
        } else if only {
            plan.restore.push(p);
        } else if exists(&full) || is_link(&full) {
            let big = is_file(&full) && {
                let size = std::fs::symlink_metadata(path(&full)).map(|m| m.len()).unwrap_or(0);
                common::int_or_say(&max).is_some_and(|m| size as i64 > m)
            };
            if big {
                // a size limit that is no number ends the run
                let Some(mb) = max_mb() else { exit(1) };
                plan.skip.push((p, format!("over {mb} MB now, too big to keep a copy of to take back")));
            } else {
                plan.skip.push((p, "no copy of it as it is now to take back".into()));
            }
        } else {
            plan.restore.push(p);
        }
    }
    Some(plan)
}

fn contains(h: &[u8], n: &[u8]) -> bool {
    h.windows(n.len()).any(|w| w == n)
}

/// Whether this user may enter `dir`: a folder with search permission.
fn searchable(dir: &[u8]) -> bool {
    let Ok(c) = std::ffi::CString::new(dir) else { return false };
    is_dir(dir) && unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::X_OK, libc::AT_EACCESS) } == 0
}

/// Every file under `dir` that is not a folder, by its path below `dir`.
/// find lists them, run in `dir`.
fn find_files(dir: &[u8]) -> Vec<B> {
    let mut c = Command::new("find");
    c.args([".", "-mindepth", "1", "!", "-type", "d", "-printf", "%P\\0"]).current_dir(path(dir));
    c.stdout(Stdio::piped());
    common::flush();
    match c.spawn() {
        Ok(mut ch) => {
            let mut o = B::new();
            if let Some(mut so) = ch.stdout.take() {
                let _ = so.read_to_end(&mut o);
            }
            let _ = ch.wait();
            Recs::new(&o, 0).all()
        }
        // Which of the two failed: with a folder that can be entered, it
        // is find that did not start; otherwise it is the folder.
        Err(e) if searchable(dir) => {
            run::not_started(o("find"), &e, false);
            Vec::new()
        }
        Err(e) => {
            eprintln!("pulsar: {}: {}", lossy(dir), e);
            Vec::new()
        }
    }
}

/// undo_unlink <top> <path>...: each file deleted, then the folders that
/// leaves empty, by a walk that never follows a symbolic link
fn undo_unlink(top: &[u8], paths: &[B]) -> bool {
    let mut all = true;
    for p in paths {
        if let Err(e) = pulsar_core::safe_fs::unlink_under(os(top), os(p)) {
            common::flush();
            eprintln!("could not delete {}: {e}", lossy(p));
            all = false;
        }
    }
    all
}

/// undo_apply <top> <to>: deletes first, so a folder that was a file (or
/// the other way) is out of the way of what's put back
fn undo_apply(top: &[u8], to: &[u8], plan: &Plan) -> bool {
    let mut ok = true;
    if !plan.remove.is_empty() && !undo_unlink(top, &plan.remove) {
        ok = false;
    }
    if !plan.restore.is_empty() {
        let src = joined(&[b"--source=", to]);
        let st = ugit(
            top,
            &[o("restore"), os(&src), o("--worktree"), o("--pathspec-from-file=-"), o("--pathspec-file-nul")],
        )
        .env("GIT_LITERAL_PATHSPECS", o("1"))
        .status_in(&nul_list(&plan.restore));
        if st != 0 {
            return false;
        }
    }
    ok
}

/// undo_busy <session> <top>: the running session, other than this one,
/// whose folder is in the checkout
fn undo_busy(s: &[u8], top: &[u8]) -> Option<B> {
    let (_, l) = run::capture(&mut atmux(&[o("list-sessions"), o("-F"), o("#{session_name}")]), None, true);
    for line in l.split(|&b| b == b'\n') {
        // a name with ~ in it is a view of a session, not a session
        if line.contains(&b'~') {
            continue;
        }
        // the name is the line's first tab-separated field
        let t: &[u8] = {
            let mut x = line;
            while let Some(r) = x.strip_prefix(b"\t") {
                x = r;
            }
            x
        };
        let n = before(t, b'\t');
        if n.is_empty() || n == s {
            continue;
        }
        if session_top(n).map_or(false, |t| t == top) {
            return Some(n.to_vec());
        }
    }
    None
}

fn print_skips(skip: &[(B, String)]) {
    if skip.is_empty() {
        return;
    }
    out(&format!("  leaves {} file(s) as they are:\n", skip.len()));
    for (i, (p, why)) in skip.iter().enumerate() {
        if i + 1 > 20 {
            out(&format!("    ... and {} more\n", skip.len() - 20));
            break;
        }
        out_bytes(&joined(&[b"  ! ", p, b"  (", why.as_bytes(), b")\n"]));
    }
}

/// Asks "Go ahead? [y/N]" on a terminal: false for anything but y, Y or
/// yes. With no terminal on stdin it ends the run saying to add --yes, and
/// end of input before a line ends the run with status 1.
fn ask() -> bool {
    if unsafe { libc::isatty(0) } != 1 {
        die("add --yes to do it without a terminal to ask on");
    }
    common::flush();
    eprint!("Go ahead? [y/N] ");
    let mut line = B::new();
    let mut got_nl = false;
    // a byte at a time, so nothing past the line is taken from stdin
    let mut b = [0u8; 1];
    loop {
        let n = unsafe { libc::read(0, b.as_mut_ptr().cast(), 1) };
        if n == 1 {
            if b[0] == b'\n' {
                got_nl = true;
                break;
            }
            if b[0] != 0 {
                line.push(b[0]);
            }
        } else if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        } else {
            break;
        }
    }
    if !got_nl {
        exit(1);
    }
    let ans: &[u8] = {
        let ws = |c: &u8| *c == b' ' || *c == b'\t' || *c == b'\n';
        let s = line.iter().position(|c| !ws(c)).unwrap_or(line.len());
        let e = line.iter().rposition(|c| !ws(c)).map_or(s, |i| i + 1);
        &line[s..e.max(s)]
    };
    matches!(ans, b"y" | b"Y" | b"yes")
}

#[derive(Clone, Copy, PartialEq)]
enum Unc {
    No,
    Commit,
    Turn,
}

fn valid_session(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The session's record, folder and repository, or the reason there's none.
fn session_checkout(s: &[u8], nothing: &str) -> B {
    let Some(dir) = session_get(s, "dir") else {
        die(&format!("no session called {} (pulsar agent sessions)", lossy(s)))
    };
    if !is_dir(&dir) {
        die_b(&joined(&[s, b" ran in ", &dir, b", which is gone"]));
    }
    match session_top(s) {
        Some(t) => t,
        None => die_b(&joined(&[&dir, b" is not in a git repository; there is nothing to ", nothing.as_bytes()])),
    }
}

/// The names of the refs under a prefix, in git's `sort` order, at most
/// `count` of them: git's status and its output.
fn refs(top: &[u8], sort: &str, count: Option<&str>, prefix: &[u8]) -> (i32, B) {
    let sort = format!("--sort={sort}");
    let mut args: Vec<&OsStr> = vec![o("for-each-ref"), o(&sort)];
    let c;
    if let Some(n) = count {
        c = format!("--count={n}");
        args.push(o(&c));
    }
    args.extend([o("--format=%(refname)"), os(prefix)]);
    ugit(top, &args).capture(None)
}

// ---------------------------------------------------------------------------
// agent undo
// ---------------------------------------------------------------------------

pub fn agent_undo(json: bool, args: &[String]) -> ! {
    let (mut s, mut list, mut to, mut yes, mut redo, mut dry, mut file, mut unc) =
        (String::new(), false, String::new(), false, false, false, String::new(), Unc::No);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--list" => list = true,
            "--to" => {
                if args.len() - i < 2 {
                    die("--to wants a number from --list");
                }
                to = args[i + 1].clone();
                i += 1;
            }
            "--yes" | "-y" => yes = true,
            "--redo" => redo = true,
            "--dry-run" => dry = true,
            "--file" => {
                if args.len() - i < 2 {
                    die("--file wants a path in the project");
                }
                file = args[i + 1].clone();
                i += 1;
            }
            "--uncommitted" | "--last-turn" => {
                if unc != Unc::No {
                    die("--uncommitted or --last-turn, not both");
                }
                unc = if a == "--uncommitted" { Unc::Commit } else { Unc::Turn };
            }
            "-h" | "--help" => {
                out("usage: pulsar agent undo <session> [--list | --to <n> | --redo | --file <path> [--uncommitted | --last-turn]] [--yes | --dry-run]\n");
                exit(0)
            }
            x if x.starts_with('-') => die(&format!("unknown option: {x} (pulsar agent undo <session> [--list | --to <n> | --redo] [--yes | --dry-run])")),
            _ => {
                if !s.is_empty() {
                    die("one session at a time");
                }
                s = a.to_string();
            }
        }
        i += 1;
    }
    if !valid_session(&s) {
        die(UNDO_USAGE);
    }
    if !to.is_empty() && (to == "0" || !to.bytes().all(|b| b.is_ascii_digit())) {
        die("--to wants a number from --list");
    }
    if json && !list {
        die("'agent undo' has --json output only with --list");
    }
    let sb = s.as_bytes();
    let top = session_checkout(sb, "undo to");
    if unc != Unc::No && file.is_empty() {
        die("--uncommitted and --last-turn go with --file <path>");
    }
    if !file.is_empty() {
        if !(!list && to.is_empty() && !redo) {
            die("--file goes alone (with --uncommitted or --last-turn, --yes or --dry-run)");
        }
        agent_undo_file(sb, &top, file.as_bytes(), unc, yes, dry)
    }
    let ns = format!("refs/pulsar/{}/{s}/", if redo { "undone" } else { "undo" });
    let (_, rl) = refs(&top, "-refname", None, ns.as_bytes());
    let refs = lines_of(&rl);
    if refs.is_empty() {
        if redo {
            die(&format!("there is no undo of {s} to take back"));
        }
        die(&format!("no snapshot of {s} yet: one is taken each time the session starts"));
    }
    // where an undo goes by default: the snapshot of the session's start
    let base = if redo { B::new() } else { session_get(sb, "base").unwrap_or_default() };
    let mut at = 0;
    for (i, r) in refs.iter().enumerate() {
        if *r == base {
            at = i + 1;
        }
    }
    if list && json {
        // newest first, numbered as --to takes them
        let mut rows: Vec<crate::jv::Value> = Vec::new();
        let mut left = 0;
        for (i, r) in refs.iter().enumerate() {
            // time <TAB> subject, a line; git's own failure comes first,
            // then a time that is no number is status 5
            let g = ugit(&top, &[o("log"), o("-1"), o("--format=%ct%x09%s"), os(r)]);
            let (mut st, o2) = if g.cmd().is_some() { g.capture(None) } else { (128, B::new()) };
            let text = String::from_utf8_lossy(&o2).into_owned();
            for l in text.lines() {
                let (t, subject) = l.split_once('\t').unwrap_or((l, ""));
                match crate::jv::tonumber(t) {
                    Some(time) => rows.push(crate::jv::json!({"n": i + 1, "time": time, "subject": subject, "start": i + 1 == at})),
                    None => {
                        st = 5;
                        break;
                    }
                }
            }
            // a failure ends the list here; the rows so far are printed
            // and its status is the command's
            if st != 0 {
                left = st;
                break;
            }
        }
        out_bytes(format!("{}\n", crate::jv::compact(&crate::jv::Value::Array(rows))).as_bytes());
        exit(left)
    }
    if list {
        for (i, r) in refs.iter().enumerate() {
            let (_, l) = ugit(&top, &[o("log"), o("-1"), o("--format=%cd  %s"), o("--date=format:%Y-%m-%d %H:%M"), os(r)])
                .trimmed();
            let mark: &[u8] = if i + 1 == at { b"  <- the session's start, where undo goes" } else { b"" };
            out_bytes(&joined(&[format!("{:>3}  ", i + 1).as_bytes(), &l, mark, b"\n"]));
        }
        exit(0)
    }
    if to.is_empty() {
        if redo {
            to = "1".into();
        } else if at > 0 {
            to = at.to_string();
        } else {
            to = refs.len().to_string();
            common::flush();
            eprintln!("note: the snapshot of when {s} started is not kept; this goes back to the oldest one there is");
        }
    }
    if !at_most(&to, &refs.len().to_string()) {
        die(&format!("there are {} snapshots of {s} (pulsar agent undo {s} --list)", refs.len()));
    }
    if common::have("tmux") {
        if atmux_running(sb) {
            die(&format!(
                "{s} is running, and its agent could write again mid-undo; end it first (pulsar agent sessions --kill {s})"
            ));
        }
        if let Some(other) = undo_busy(sb, &top) {
            let other = lossy(&other);
            die_b(&joined(&[
                other.as_bytes(),
                b" is running in this checkout (",
                &tilde(&top),
                format!("), and its agent could write here mid-undo; end it first (pulsar agent sessions --kill {other})")
                    .as_bytes(),
            ]));
        }
    }
    // the snapshot `to` names, counted from 1; a negative one from the end
    let pick = match common::int(&to) {
        Some(n) => {
            let k = n.wrapping_sub(1);
            let len = refs.len() as i64;
            let k = if k < 0 { k + len } else { k };
            if k >= 0 && k < len {
                refs[k as usize].clone()
            } else {
                B::new()
            }
        }
        None => B::new(),
    };
    let (st, target) = ugit(&top, &[o("rev-parse"), os(&pick)]).trimmed();
    common::exit_unless_ok(st);
    let msg = joined(&[format!("pulsar: {s} before an undo ").as_bytes(), &time_now("%Y-%m-%d %H:%M")]);
    let Some(now) = undo_tree(&top, &msg) else { die("git could not read the files as they are now") };
    let Some(plan) = undo_plan(&top, &now, &target) else {
        die("git could not tell which files it ignores; nothing changed")
    };
    let (st, when) = ugit(&top, &[o("log"), o("-1"), o("--format=%cr"), os(&target)]).trimmed();
    common::exit_unless_ok(st);
    let (nr, nd) = (plan.restore.len(), plan.remove.len());
    if nr + nd == 0 {
        if plan.skip.is_empty() {
            out_bytes(&joined(&[b"nothing to do: the files are as they were ", &when, b"\n"]));
        } else {
            out_bytes(&joined(&[b"nothing to do: what changed since ", &when, b" is all left as it is\n"]));
            print_skips(&plan.skip);
        }
        exit(0)
    }
    let what = if redo { b"Takes back the undo".to_vec() } else { joined(&[b"Puts ", &tilde(&top), b" back"]) };
    let (_, as_of) =
        ugit(&top, &[o("log"), o("-1"), o("--format=%cd"), o("--date=format:%Y-%m-%d %H:%M"), os(&target)]).trimmed();
    out_bytes(&joined(&[&what, b", as of ", &as_of, b" (", &when, b"):\n"]));
    if nr != 0 {
        out(&format!("  restores {nr} file(s)\n"));
    }
    if nd != 0 {
        out(&format!("  deletes {nd} file(s) made since\n"));
    }
    for (n, p) in plan.restore.iter().chain(plan.remove.iter()).enumerate() {
        let n = n + 1;
        if n > 20 {
            out(&format!("  ... and {} more\n", nr + nd - 20));
            break;
        }
        out_bytes(&joined(&[if n <= nr { b"  ~ " } else { b"  - " }, p, b"\n"]));
    }
    let (st, parent) = ugit(&top, &[o("rev-parse"), o("-q"), o("--verify"), os(&joined(&[&target, b"^"]))]).trimmed();
    let parent = if st != 0 { B::new() } else { parent };
    let (st, head) = ugit(&top, &[o("rev-parse"), o("-q"), o("--verify"), o("HEAD")]).trimmed();
    let head = if st != 0 { B::new() } else { head };
    if !parent.is_empty()
        && !head.is_empty()
        && parent != head
        && ugit(&top, &[o("merge-base"), o("--is-ancestor"), os(&parent), os(&head)]).status() == 0
    {
        let (_, count) = ugit(&top, &[o("rev-list"), o("--count"), os(&joined(&[&parent, b"..", &head]))]).trimmed();
        let (_, short) = ugit(&top, &[o("rev-parse"), o("--short"), os(&parent)]).trimmed();
        // a count git didn't print (rev-list failed) is shown as 0 with a
        // line saying so, and the run ends there, before anything is changed
        let read = std::str::from_utf8(&count).ok().and_then(common::int);
        let complaint = read.is_none().then_some(());
        if complaint.is_some() {
            common::flush();
            eprintln!("pulsar: git rev-list --count gave no number: '{}'", lossy(&count));
        }
        let count = read.unwrap_or(0);
        out_bytes(&joined(&[
            format!("  commits made since stay on the branch ({count}; git log ").as_bytes(),
            &short,
            b"..HEAD)\n",
        ]));
        if complaint.is_some() {
            exit(1);
        }
    }
    print_skips(&plan.skip);
    out("  files git ignores are left as they are\n");
    if dry {
        exit(0);
    }
    if !yes && !ask() {
        out("nothing changed\n");
        exit(0);
    }
    if !redo {
        let r = joined(&[format!("refs/pulsar/undone/{s}/").as_bytes(), &time_now("%s%f")]);
        common::exit_unless_ok(ugit(&top, &[o("update-ref"), os(&r), os(&now)]).status());
    }
    if !undo_apply(&top, &target, &plan) {
        die_b(&joined(&[b"git could not restore every file; the state before this is ", &now]));
    }
    if redo {
        common::exit_unless_ok(ugit(&top, &[o("update-ref"), o("-d"), os(&pick)]).status());
        out("done: the undo is taken back\n");
    } else {
        out(&format!("done. pulsar agent undo {s} --redo takes it back\n"));
    }
    exit(0)
}

// ---------------------------------------------------------------------------
// agent diff
// ---------------------------------------------------------------------------

/// agent_diff_base <session> <top> <unc>: what to compare with. None where
/// there is nothing to: the message is on stderr, and the caller exits 1.
fn agent_diff_base(s: &[u8], top: &[u8], unc: Unc) -> Option<B> {
    let mut unc = unc;
    if unc == Unc::Turn {
        let (_, tl) = refs(top, "-refname", Some("2"), &joined(&[b"refs/pulsar/turn/", s, b"/"]));
        let turns = lines_of(&tl);
        // working (live, not at a turn's end): since the latest turn ended;
        // else the latest ended turn, since the one before it ended
        let at = if common::have("tmux") && atmux_running(s) { trimmed_b(&alert_now(s)) } else { B::new() };
        let working = common::have("tmux") && atmux_running(s) && at != b"Stop" && at != b"Waiting";
        if working {
            if let Some(t) = turns.first() {
                return Some(t.clone());
            }
        } else if turns.len() >= 2 {
            return Some(turns[1].clone());
        }
        // no turn has ended before it: since the session started
        unc = Unc::No;
    }
    if unc == Unc::Commit {
        // no commit yet: everything is new
        let (st, mut o1) = ugit(top, &[o("rev-parse"), o("-q"), o("--verify"), o("HEAD^{commit}")]).capture(None);
        if st != 0 {
            let (_, o2) = ugit(top, &[o("hash-object"), o("-t"), o("tree"), o("/dev/null")]).capture(None);
            o1.extend_from_slice(&o2);
        }
        return Some(trimmed_b(&o1));
    }
    let mut base = session_get(s, "base").unwrap_or_default();
    if base.is_empty() || ugit(top, &[o("show-ref"), o("--verify"), o("--quiet"), os(&base)]).status() != 0 {
        base = trimmed_b(&refs(top, "refname", Some("1"), &joined(&[b"refs/pulsar/undo/", s, b"/"])).1);
    }
    if base.is_empty() {
        die_note(format!("no snapshot of {} yet: one is taken each time the session starts", lossy(s)).as_bytes());
        return None;
    }
    Some(base)
}

pub fn agent_diff(json: bool, args: &[String], raw: &[OsString]) -> ! {
    let (mut s, mut stat, mut byfile, mut unc) = (String::new(), false, false, Unc::No);
    // the path after --, as its bytes (raw: the same words, unread)
    let mut paths: Vec<OsString> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--stat" => stat = true,
            "--files" => byfile = true,
            "--uncommitted" | "--last-turn" => {
                if unc != Unc::No {
                    die("--uncommitted or --last-turn, not both");
                }
                unc = if a == "--uncommitted" { Unc::Commit } else { Unc::Turn };
            }
            "--" => {
                if args.len() - i - 1 != 1 {
                    die("one path after --");
                }
                paths = vec![raw[i + 1].clone()];
                break;
            }
            "-h" | "--help" => {
                out(&format!("{DIFF_USAGE}\n"));
                exit(0)
            }
            x if x.starts_with('-') => die(&format!("unknown option: {x} ({DIFF_USAGE})")),
            _ => {
                if !s.is_empty() {
                    die("one session at a time");
                }
                s = a.to_string();
            }
        }
        i += 1;
    }
    if !valid_session(&s) {
        die(DIFF_USAGE);
    }
    if !byfile && json {
        die("'agent diff' has --json output only with --files");
    }
    if byfile && !json {
        die("--files is for the Agents app; add --json");
    }
    let sb = s.as_bytes();
    let top = session_checkout(sb, "compare with");
    let Some(base) = agent_diff_base(sb, &top, unc) else { exit(1) };
    let msg = joined(&[format!("pulsar: {s} for a diff ").as_bytes(), &time_now("%Y-%m-%d %H:%M")]);
    let Some(now) = undo_tree(&top, &msg) else { die("git could not read the files as they are now") };
    let mut tail: Vec<&OsStr> = vec![os(&base), os(&now)];
    if let Some(p) = paths.first() {
        tail.extend([o("--"), p.as_os_str()]);
    }
    if byfile {
        let mut st_of: std::collections::HashMap<B, &str> = Default::default();
        let mut a1: Vec<&OsStr> = vec![o("diff"), o("--no-ext-diff"), o("--no-textconv"), o("-M"), o("--name-status"), o("-z")];
        a1.extend(tail.iter().copied());
        let (_, ns) = ugit(&top, &a1).capture(None);
        let mut r = Recs::new(&ns, 0);
        loop {
            let (ok, code) = r.read();
            if !ok {
                break;
            }
            let kind = match code.first() {
                Some(b'R') | Some(b'C') => {
                    r.read();
                    "renamed"
                }
                _ if code == b"A" => "added",
                _ if code == b"D" => "deleted",
                _ => "modified",
            };
            let (_, p) = r.read();
            st_of.insert(p, kind);
        }
        let mut a2: Vec<&OsStr> = vec![o("diff"), o("--no-ext-diff"), o("--no-textconv"), o("-M"), o("--numstat"), o("-z")];
        a2.extend(tail.iter().copied());
        let (_, num) = ugit(&top, &a2).capture(None);
        let mut r = Recs::new(&num, 0);
        let mut rows: Vec<crate::jv::Value> = Vec::new();
        let mut left = 0;
        loop {
            let (ok, line) = r.read();
            if !ok {
                break;
            }
            let a = before(&line, b'\t').to_vec();
            let rest = after(&line, b'\t');
            let rm = before(rest, b'\t').to_vec();
            let mut p = after(rest, b'\t').to_vec();
            // a rename: the old and new paths follow on their own
            if p.is_empty() {
                r.read();
                p = r.read().1;
            }
            let status = st_of.get(&p).copied().unwrap_or("modified");
            // "-" (a binary file) is null; anything else that is no number
            // ends the loop with status 5
            let n = |x: &[u8]| if x == b"-" { Some(crate::jv::Value::Null) } else { crate::jv::tonumber(&String::from_utf8_lossy(x)) };
            match (n(&a), n(&rm)) {
                (Some(added), Some(removed)) => {
                    rows.push(crate::jv::json!({"path": String::from_utf8_lossy(&p), "status": status, "added": added, "removed": removed}))
                }
                _ => {
                    left = 5;
                    break;
                }
            }
        }
        out_bytes(format!("{}\n", crate::jv::compact(&crate::jv::Value::Array(rows))).as_bytes());
        exit(left)
    }
    let mut a: Vec<&OsStr> = vec![o("diff"), o("--no-ext-diff"), o("--no-textconv"), o("--no-color")];
    if stat {
        a.push(o("--stat"));
    }
    a.extend(tail.iter().copied());
    exit(ugit(&top, &a).status())
}

/// agent undo <session> --file <path> [--uncommitted | --last-turn]: one
/// file back as it was when the session started (at the last commit,
/// before the agent's last turn), deleted if it was not there. Works while
/// the session runs: one file is put back whole, and what the files were
/// is kept, so --redo takes it back as it does an undo.
fn agent_undo_file(s: &[u8], top: &[u8], p: &[u8], unc: Unc, yes: bool, dry: bool) -> ! {
    let w = joined(&[b"/", p, b"/"]);
    if w.starts_with(b"//") || contains(&w, b"/../") || contains(&w, b"/./") {
        die("--file wants a path inside the project, as agent diff names it");
    }
    let sl = lossy(s);
    let Some(target) = agent_diff_base(s, top, unc) else { exit(1) };
    // a folder on the way to it that is a link now: what is through it is
    // no file of the project's (git says so in words of its own, and
    // stops), so it is said here and nothing is asked of git
    let mut at = path(top).to_path_buf();
    for part in path(p).parent().into_iter().flat_map(|d| d.components()) {
        at.push(part);
        if at.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
            let link = at.strip_prefix(path(top)).unwrap_or(&at).as_os_str().as_bytes();
            die_b(&joined(&[p, b" is through the link ", link, b", so it is no file of this project's; nothing changed"]));
        }
    }
    if ugit(top, &[o("check-ignore"), o("-q"), o("--no-index"), o("--"), os(p)]).status() == 0 {
        die_b(&joined(&[b"git ignores ", p, b"; undo leaves files git ignores as they are"]));
    }
    let msg = joined(&[format!("pulsar: {sl} before an undo of ").as_bytes(), p, b" ", &time_now("%Y-%m-%d %H:%M")]);
    let Some(now) = undo_tree(top, &msg) else { die("git could not read the files as they are now") };
    let then_spec = joined(&[&target, b":", p]);
    let now_spec = joined(&[&now, b":", p]);
    let (st, kind) = ugit(top, &[o("cat-file"), o("-t"), os(&then_spec)]).quiet().trimmed();
    let had = st == 0;
    if had && kind != b"blob" {
        die_b(&joined(&[p, format!(" was a folder then; undo it with pulsar agent undo {sl}, not --file").as_bytes()]));
    }
    let (st, kind) = ugit(top, &[o("cat-file"), o("-t"), os(&now_spec)]).quiet().trimmed();
    let has = st == 0;
    if has && kind != b"blob" {
        die_b(&joined(&[p, format!(" is a folder now; undo it with pulsar agent undo {sl}, not --file").as_bytes()]));
    }
    // there, but not in the copy just taken (too big to keep one of): it
    // would be gone for good
    let full = joined(&[top, b"/", p]);
    if !has && (exists(&full) || is_link(&full)) {
        die_b(&joined(&[p, b" is there now, but too big for a copy to take back; nothing changed"]));
    }
    if !had && !has {
        out_bytes(&joined(&[b"nothing to do: ", p, b" was not there then and is not now\n"]));
        exit(0);
    }
    // one git ignored then (an .env the agent took out of .gitignore) isn't
    // the snapshot's to delete
    if !had {
        let (_, ign) = undo_ignored_then(top, &target, &nul_list(&[p.to_vec()]));
        if !text_warn(&ign).is_empty() {
            die_b(&joined(&[b"git ignored ", p, b" then, so it is not the snapshot's to delete; nothing changed"]));
        }
    }
    if had && has {
        let (_, a) = ugit(top, &[o("rev-parse"), os(&then_spec)]).trimmed();
        let (_, b) = ugit(top, &[o("rev-parse"), os(&now_spec)]).trimmed();
        if a == b {
            out_bytes(&joined(&[b"nothing to do: ", p, b" is as it was\n"]));
            exit(0);
        }
    }
    let what = if had { joined(&[b"Puts back ", p, b" as it was"]) } else { joined(&[b"Deletes ", p, b", made since"]) };
    let when: &[u8] = match unc {
        Unc::Commit => b"at the last commit",
        Unc::Turn => b"before the agent's last turn",
        Unc::No => b"when the session started",
    };
    out_bytes(&joined(&[&what, b" ", when, b"\n"]));
    if dry {
        exit(0);
    }
    if !yes && !ask() {
        out("nothing changed\n");
        exit(0);
    }
    let r = joined(&[format!("refs/pulsar/undone/{sl}/").as_bytes(), &time_now("%s%f")]);
    common::exit_unless_ok(ugit(top, &[o("update-ref"), os(&r), os(&now)]).status());
    if had {
        let src = joined(&[b"--source=", &target]);
        let st = ugit(top, &[o("restore"), os(&src), o("--worktree"), o("--"), os(p)])
            .env("GIT_LITERAL_PATHSPECS", o("1"))
            .status();
        if st != 0 {
            die_b(&joined(&[b"git could not restore ", p, b"; the state before this is ", &now]));
        }
    } else if !undo_unlink(top, &[p.to_vec()]) {
        die_b(&joined(&[b"could not delete ", p, b"; the state before this is ", &now]));
    }
    out(&format!("done. pulsar agent undo {sl} --redo takes it back\n"));
    exit(0)
}
