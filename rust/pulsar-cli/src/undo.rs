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
//! them (git.rs, git.sh's port). The snapshots are taken by agent run, still
//! bash's (undo_snapshot_start), and by agent notify (undo_snapshot_turn,
//! here).
//!
//! (Port of cli/lib/undo.sh's agent undo, agent diff and
//! undo_snapshot_turn, with sessions.sh's AGENT_SESSIONS, session_get and
//! atmux, and alerts.sh's alert_now and screen_key, which they use;
//! safe_fs.py is run from the bash CLI's parts, as the bash runs it.)

use crate::common::{self, die, exit, out, out_bytes};
// git's own options on every call on a project's files (git.sh's UGIT_SAFE)
use crate::git::UGIT_SAFE;
// what `$(...)` keeps of output, and the same with bash's NUL warning
use crate::run::{self, subst_bytes as subst_b, subst_bytes_warn as subst_warn, Input, Output, Stage};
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

/// `a` followed by `b`, as bytes
fn cat(parts: &[&[u8]]) -> B {
    parts.concat()
}

const UNDO_USAGE: &str = "usage: pulsar agent undo <session> [--list | --to <n> | --redo] [--yes | --dry-run]";
const DIFF_USAGE: &str =
    "usage: pulsar agent diff <session> [--uncommitted | --last-turn] [--stat | --files --json] [-- <path>]";

// ---------------------------------------------------------------------------
// The environment, files and bash's own tests
// ---------------------------------------------------------------------------

/// `${NAME:-}` as bytes
fn env_b(name: &str) -> B {
    std::env::var_os(name).map(|v| v.into_vec()).unwrap_or_default()
}

/// `${NAME:-default}` as bytes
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

/// `[ -r path ]`
fn readable(b: &[u8]) -> bool {
    let Ok(c) = std::ffi::CString::new(b) else { return false };
    !b.is_empty() && unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::R_OK, libc::AT_EACCESS) == 0 }
}

/// `[ a -le b ]`
fn test_le(a: &str, b: &str) -> bool {
    match (common::test_int(a), common::test_int(b)) {
        (Some(x), Some(y)) => x <= y,
        _ => false,
    }
}

/// bash's printf %d of one argument (getintmax: strtoimax in base 0, after
/// any isspace(); 'c gives c's code): the number it prints, and printf's
/// complaint when the argument isn't wholly a number. It still prints what
/// it read, 0 for nothing, and returns 1.
fn printf_d(a: &[u8]) -> (i64, Option<String>) {
    if matches!(a.first(), Some(b'\'' | b'"')) {
        return (a.get(1).map_or(0, |&c| c as i64), None);
    }
    let mut i = 0;
    while i < a.len() && matches!(a[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let neg = a.get(i) == Some(&b'-');
    if matches!(a.get(i), Some(b'-' | b'+')) {
        i += 1;
    }
    let mut base = 10;
    if a.get(i) == Some(&b'0') {
        if matches!(a.get(i + 1), Some(b'x' | b'X')) && a.get(i + 2).is_some_and(u8::is_ascii_hexdigit) {
            base = 16;
            i += 2;
        } else {
            base = 8;
        }
    }
    let start = i;
    let mut v: i64 = 0;
    while let Some(d) = a.get(i).and_then(|&c| (c as char).to_digit(base)) {
        v = v.saturating_mul(base as i64).saturating_add(d as i64);
        i += 1;
    }
    let v = if neg { v.wrapping_neg() } else { v };
    if i > start && i == a.len() {
        return (v, None);
    }
    let shown = lossy(a);
    let what = if a.first() == Some(&b'0') && a.get(1).is_some_and(u8::is_ascii_digit) {
        "invalid octal number"
    } else if a.first() == Some(&b'0') && a.get(1) == Some(&b'x') {
        "invalid hex number"
    } else {
        "invalid number"
    };
    (if i > start { v } else { 0 }, Some(format!("{shown}: {what}")))
}

/// `$((UNDO_MAX_BYTES / 1048576))`, the value read as bash's arithmetic
/// reads it (010 octal, past 64 bits wrapped). One it stops at (08, or a
/// number test took with a \r after it): bash's message, and None, where
/// bash's shell (or the `$(...)` it is in) ends. One bash would evaluate as
/// an expression is 0 here.
fn max_mb() -> Option<i64> {
    match crate::arith::arith(max_bytes().as_bytes(), &[]) {
        crate::arith::Arith::Num(n) => Some(n / 1048576),
        crate::arith::Arith::Error(msg) => {
            common::flush();
            eprintln!("pulsar: {msg}");
            None
        }
        crate::arith::Arith::Unknown => Some(0),
    }
}

/// `${p/#"$HOME"/\~}`
fn tilde(p: &[u8]) -> B {
    let h = env_b("HOME");
    match p.strip_prefix(h.as_slice()) {
        Some(rest) => cat(&[b"~", rest]),
        None => p.to_vec(),
    }
}

/// `$(date <fmt>)`
fn date(fmt: &str) -> B {
    let (_, o) = run::capture(Command::new("date").arg(fmt), None, false);
    subst_b(&o)
}

/// rm -f
fn rm_f(p: &[u8]) {
    if let Err(e) = std::fs::remove_file(path(p)) {
        if e.kind() != std::io::ErrorKind::NotFound {
            common::flush();
            eprintln!("rm: cannot remove '{}': {}", lossy(p), common::strerror(&e));
        }
    }
}

/// `$(mktemp [template])`: the name, or None where mktemp failed.
fn mktemp(args: &[&OsStr]) -> Option<B> {
    let (st, o) = run::capture(Command::new("mktemp").args(args), None, false);
    if st != 0 {
        return None;
    }
    Some(subst_b(&o))
}

/// die's message without its exit: a die inside `$(...)`, which ends the
/// subshell only.
fn die_note(msg: &[u8]) {
    common::flush();
    let c = common::colors();
    let m = cat(&[c.fail.as_bytes(), b"pulsar:", c.reset.as_bytes(), b" ", msg, b"\n"]);
    use std::io::Write;
    let _ = std::io::stderr().write_all(&m);
}

fn die_b(msg: &[u8]) -> ! {
    die_note(msg);
    std::process::exit(1)
}

/// `IFS= read -r -d <delim> v` over a command's output: each record, the
/// status read gives it (false for the last one when it has no delimiter,
/// as a loop over read never sees it), "" at the end.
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
    /// every whole record (`while IFS= read -r -d .. v; do`)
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

/// `mapfile -t`: each line, the last one too when it has no newline
fn mapfile(o: &[u8]) -> Vec<B> {
    if o.is_empty() {
        return Vec::new();
    }
    let t = o.strip_suffix(b"\n").unwrap_or(o);
    t.split(|&b| b == b'\n').map(|l| l.to_vec()).collect()
}

/// `${e%%<c>*}` and `${e#*<c>}`: before the first c, and after it (all of
/// e when there's none)
fn before(e: &[u8], c: u8) -> &[u8] {
    match e.iter().position(|&b| b == c) {
        Some(i) => &e[..i],
        None => e,
    }
}

fn after(e: &[u8], c: u8) -> &[u8] {
    match e.iter().position(|&b| b == c) {
        Some(i) => &e[i + 1..],
        None => e,
    }
}

/// NUL-terminated, as `printf '%s\0' "${a[@]}"` writes them
fn nul_list(v: &[B]) -> B {
    let mut o = B::new();
    for p in v {
        o.extend_from_slice(p);
        o.push(0);
    }
    o
}

// ---------------------------------------------------------------------------
// safe_fs.py, from the bash CLI's parts
// ---------------------------------------------------------------------------

/// The bash CLI's parts, where it finds them: beside it (a checkout), else
/// the image's.
fn pulsar_lib() -> OsString {
    let sh = crate::front::bash_cli();
    if let Ok(real) = std::fs::canonicalize(&sh) {
        if let Some(d) = real.parent() {
            let l = d.join("lib");
            if l.is_dir() {
                return l.into_os_string();
            }
        }
    }
    "/usr/lib/pulsar/cli".into()
}

/// `python3 -I "${PULSAR_LIB}/safe_fs.py" <args>`
fn safe_fs(args: &[&OsStr]) -> Command {
    let mut c = Command::new("python3");
    let mut lib = pulsar_lib();
    lib.push("/safe_fs.py");
    c.arg("-I").arg(lib).args(args);
    c
}

// ---------------------------------------------------------------------------
// git on a project's files (git.sh)
// ---------------------------------------------------------------------------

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
        // a 2>/dev/null on ugit silences what ugit_dirs runs, too
        let dirs = if self.quiet { crate::git::ugit_dirs_quiet(os(self.top)) } else { crate::git::ugit_dirs(os(self.top)) };
        let Some((dir, common)) = dirs else {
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
    /// its status and output, `$(...)`'s way
    fn subst(&self) -> (i32, B) {
        let (st, o) = self.capture(None);
        (st, subst_b(&o))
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
    /// its output into the next stage of a pipeline: None (after git's
    /// words) where it isn't a repository
    fn stage(&self) -> Option<Stage> {
        self.cmd().map(|cmd| Stage { cmd, quiet: self.quiet })
    }
}

/// `a | b` with a ugit call first, under pipefail. A folder that isn't a
/// repository is ugit's 128, and the rest of the pipeline reads nothing.
fn ugit_pipe(g: &Ugit, rest: Vec<Stage>, output: Output) -> (i32, B) {
    match g.stage() {
        Some(st) => {
            let mut v = vec![st];
            v.extend(rest);
            run::pipeline(v, Input::Inherit, output)
        }
        None => {
            let (st, o) = run::pipeline(rest, Input::Bytes(B::new()), output);
            (if st != 0 { st } else { 128 }, o)
        }
    }
}

fn o<S: AsRef<OsStr> + ?Sized>(s: &S) -> &OsStr {
    s.as_ref()
}

/// undo_top <dir>: the top of the repository a folder is in, found by
/// git's own search (with ugit's options; it runs nothing).
fn undo_top(d: &[u8]) -> Option<B> {
    match crate::git::undo_top(os(d)) {
        (0, t) => Some(t.into_vec()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Sessions: their records and their tmux server (sessions.sh, alerts.sh)
// ---------------------------------------------------------------------------

fn agent_sessions() -> B {
    let st = env_b("XDG_STATE_HOME");
    let st = if st.is_empty() { cat(&[&env_b("HOME"), b"/.local/state"]) } else { st };
    env_or_b("PULSAR_AGENT_SESSIONS", &cat(&[&st, b"/pulsar/agents"]))
}

/// session_get <session> <key>: one key of its record, as
/// `while IFS='=' read -r k v` reads it.
fn session_get(s: &[u8], key: &str) -> Option<B> {
    let f = cat(&[&agent_sessions(), b"/", s, b".session"]);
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
        // read's last name takes the rest of the line, less a trailing "="
        // when what's left is one field ("b=" is b, "d==" stays)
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

/// `atmux has-session -t "=<s>" 2>/dev/null`
fn atmux_running(s: &[u8]) -> bool {
    run::status_quiet(&mut atmux(&[o("has-session"), o("-t"), os(&cat(&[b"=", s]))])) == 0
}

/// screen_key <session>: its size and a hash of its screen, as the alert
/// was marked against
fn screen_key(s: &[u8]) -> Option<B> {
    let t = cat(&[b"=", s, b":"]);
    let (st, size) =
        run::capture(&mut atmux(&[o("display"), o("-p"), o("-t"), os(&t), o("#{pane_width}x#{pane_height}")]), None, true);
    let size = subst_b(&size);
    if st != 0 || size.is_empty() {
        return None;
    }
    let (_, h) = run::pipeline(
        vec![
            Stage { cmd: atmux(&[o("capture-pane"), o("-p"), o("-t"), os(&t)]), quiet: true },
            Stage::new("md5sum", &[]).quiet(),
            Stage::new("cut", &["-c1-16"]).quiet(),
        ],
        Input::Inherit,
        Output::Capture,
    );
    Some(cat(&[&size, b":", &subst_b(&h)]))
}

/// alert_now <session>: the session's alert as it stands (its stderr
/// thrown away, as the caller has it). A Codex or agy one lasts while the
/// screen is the one the turn ended on; a new size only moves that baseline.
fn alert_now(s: &[u8]) -> B {
    let t = cat(&[b"=", s, b":"]);
    let (st, a) = run::capture(&mut atmux(&[o("show-options"), o("-v"), o("-t"), os(&t), o("@pulsar-alert")]), None, true);
    let a = if st != 0 { B::new() } else { subst_b(&a) };
    if a.is_empty() {
        return B::new();
    }
    let (st, k) =
        run::capture(&mut atmux(&[o("show-options"), o("-v"), o("-t"), os(&t), o("@pulsar-alert-screen")]), None, true);
    let k = if st != 0 { B::new() } else { subst_b(&k) };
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
    cat(&[&a, b"\n"])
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
    let tmp = mktemp(&[os(&cat(&[&rt, b"/pulsar-undo-index.XXXXXX"]))])?;
    // the agent writes the index as it commits: copied as opened, never
    // through a link or from a FIFO (safe_fs)
    let mut c = safe_fs(&[o("copy"), os(&idx), os(&tmp)]);
    c.stdout(Stdio::null());
    if run::status_quiet(&mut c) != 0 {
        rm_f(&tmp);
    }
    let mut skip: Vec<B> = Vec::new();
    let mut skipped: Vec<B> = Vec::new();
    // a repository inside the project, as the index has it (a gitlink): kept
    // as it is there, never looked into, so no config of its runs anything
    let (_, ls) = ugit(top, &[o("ls-files"), o("-s"), o("-z")]).env("GIT_INDEX_FILE", os(&tmp)).quiet().capture(None);
    for f in Recs::new(&ls, 0).all() {
        if f.starts_with(b"160000 ") {
            skip.push(cat(&[b":(exclude,literal)", after(&f, b'\t')]));
        }
    }
    let (_, others) = ugit(top, &[o("ls-files"), o("-z"), o("--others"), o("--exclude-standard")]).capture(None);
    let max = max_bytes();
    for f in Recs::new(&others, 0).all() {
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
        // in `now=$(undo_tree ...)`: an arithmetic error ends that subshell
        let Some(mb) = max_mb() else {
            rm_f(&tmp);
            return None;
        };
        msg.extend_from_slice(format!("\n\nNot in it (untracked, over {mb} MB):\n").as_bytes());
        msg.extend_from_slice(&names.join(&b'\n'));
    }
    let mut add: Vec<&OsStr> = vec![o("add"), o("-A"), o("--"), o(".")];
    add.extend(skip.iter().map(|s| os(s)));
    let ok = {
        let g = ugit(top, &add).env("GIT_INDEX_FILE", os(&tmp)).quiet();
        g.status_null() == 0
    };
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
    rm_f(&tmp);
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

/// undo_snapshot_turn <session>: the files as a turn of its agent ended,
/// refs/pulsar/turn/<session>/<time>, for agent diff --last-turn; the last
/// UNDO_TURNS are kept. Agent notify runs it in a subshell of its own,
/// under errexit: a failing trim of the old snapshots ends it.
pub fn undo_snapshot_turn(s: &[u8]) {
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
        ugit(&top, &[o("for-each-ref"), o("--sort=-refname"), o("--format=%(refname)"), os(&prefix)]).capture(None);
    let mut n = 0;
    for old in Recs::new(&refs, b'\n').all() {
        n += 1;
        if !test_le(&n.to_string(), &keep) {
            common::errexit(ugit(&top, &[o("update-ref"), o("-d"), os(&old)]).status());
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
/// --tmux calls it directly, under errexit: a failing trim of the old
/// snapshots, or a failing look for the oldest, ends the run.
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
        let m = cat(&[b"note: ", &tilde(dir), b" is not in a git repository, so pulsar agent undo has nothing to go back to\n"]);
        use std::io::Write;
        let _ = std::io::stderr().write_all(&m);
        return r;
    }
    r.top = top.clone();
    let what: &[u8] = if new { b"started" } else { b"restarted" };
    let Some(c) = undo_tree(&top, &cat(&[b"pulsar: ", s, b" ", what, b" ", &date("+%Y-%m-%d %H:%M")])) else {
        common::flush();
        let m = cat(&[b"note: git could not snapshot ", &top, b"; pulsar agent undo ", s, b" has nothing new to go back to\n"]);
        use std::io::Write;
        let _ = std::io::stderr().write_all(&m);
        return r;
    };
    let rf = cat(&[b"refs/pulsar/undo/", s, b"/", &date("+%s%N")]);
    if ugit(&top, &[o("update-ref"), os(&rf), os(&c)]).status() != 0 {
        return r;
    }
    r.snap_top = top.clone();
    r.snap_ref = rf.clone();
    let prefix = cat(&[b"refs/pulsar/undo/", s, b"/"]);
    if new {
        r.snap_base = rf;
    } else if base.is_empty()
        || ugit(&top, &[o("show-ref"), o("--verify"), o("--quiet"), os(base)]).status() != 0
    {
        // a record from before the start's snapshot was named: the oldest
        // one is the nearest there is, and is kept from now on
        let (st, oldest) = ugit(&top, &[o("for-each-ref"), o("--sort=refname"), o("--count=1"), o("--format=%(refname)"), os(&prefix)])
            .subst();
        common::errexit(st);
        r.snap_base = oldest;
    }
    let keep = common::env_or("PULSAR_UNDO_KEEP", "10");
    let (_, refs) =
        ugit(&top, &[o("for-each-ref"), o("--sort=-refname"), o("--format=%(refname)"), os(&prefix)]).capture(None);
    let mut n = 0;
    for old in Recs::new(&refs, b'\n').all() {
        n += 1;
        if !test_le(&n.to_string(), &keep) && old != r.snap_base {
            common::errexit(ugit(&top, &[o("update-ref"), o("-d"), os(&old)]).status());
        }
    }
    r
}

/// `ugit <top> update-ref -d <ref>`: a start tmux refused takes back the
/// snapshot it took. Its status.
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
    let (st, gd) = ugit(top, &[o("rev-parse"), o("--path-format=absolute"), o("--git-dir")]).subst();
    if st != 0 {
        return (false, B::new());
    }
    let Some(tmp) = mktemp(&[o("-d")]) else { return (false, B::new()) };
    let mut bad = false;
    let (_, tree) = ugit(top, &[o("ls-tree"), o("-r"), o("-z"), os(c)]).capture(None);
    for f in Recs::new(&tree, 0).all() {
        let mode = before(&f, b' ');
        let f = after(&f, b'\t');
        if mode != b"100644" && mode != b"100755" {
            continue;
        }
        if !cat(&[b"/", f]).ends_with(b"/.gitignore") {
            continue;
        }
        run::status(Command::new("mkdir").arg("-p").arg("--").arg(os(&cat(&[&tmp, b"/", &dirname_b(f)]))));
        let dest = cat(&[&tmp, b"/", f]);
        match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path(&dest)) {
            Ok(file) => {
                let spec = cat(&[c, b":", f]);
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
                eprintln!("pulsar: {}: {}", lossy(&dest), common::strerror(&e));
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
        cmd.arg(os(&cat(&[b"--git-dir=", &gd]))).arg(os(&cat(&[b"--work-tree=", &tmp])));
        cmd.args(["check-ignore", "--no-index", "-z", "--stdin"]);
        run::capture(&mut cmd, Some(paths), false)
    } else {
        (2, B::new())
    };
    common::rm_tree(&lossy(&tmp), &common::env_or("TMPDIR", "/tmp"));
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
    let (_, raw) = ugit(top, &[o("diff-tree"), o("-r"), o("-z"), o("--no-renames"), o("--raw"), os(to), os(now)])
        .capture(None);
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
    let outf = mktemp(&[])?;
    let mut then_ign: std::collections::HashSet<B> = Default::default();
    let mut now_ign: std::collections::HashSet<B> = Default::default();
    if !added.is_empty() {
        let (ok, ign) = undo_ignored_then(top, to, &nul_list(&added));
        if !ok {
            rm_f(&outf);
            return None;
        }
        then_ign.extend(Recs::new(&ign, 0).all());
    }
    if !gone.is_empty() {
        let (rc, ign) = ugit(top, &[o("check-ignore"), o("-z"), o("--stdin")]).capture(Some(&nul_list(&gone)));
        if rc > 1 {
            rm_f(&outf);
            return None;
        }
        now_ign.extend(Recs::new(&ign, 0).all());
    }
    rm_f(&outf);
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
        let full = cat(&[top, b"/", &p]);
        // a file the agent made a folder of: back, once what's in the folder
        // (all of it made since, nothing else) is deleted
        let mut only = false;
        if is_dir(&full) && !is_link(&full) {
            only = true;
            for f in find_files(&full) {
                if !removing.contains(&cat(&[&p, b"/", &f])) {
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
                common::test_int(&size.to_string()).zip(common::test_int(&max)).map_or(false, |(a, b)| a > b)
            };
            if big {
                // in the main shell: an arithmetic error ends the run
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

/// `(cd <dir> && find . -mindepth 1 ! -type d -printf '%P\0')`
/// Whether `cd dir` would get in: a folder this user may search.
fn searchable(dir: &[u8]) -> bool {
    let Ok(c) = std::ffi::CString::new(dir) else { return false };
    is_dir(dir) && unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::X_OK, libc::AT_EACCESS) } == 0
}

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
        // `cd "$dir" && find ...`: which of the two failed; a find that
        // isn't there is find's to say
        Err(e) if searchable(dir) => {
            run::not_started(o("find"), &e, false);
            Vec::new()
        }
        Err(e) => {
            eprintln!("pulsar: cd: {}: {}", lossy(dir), common::strerror(&e));
            Vec::new()
        }
    }
}

/// undo_unlink <top> <path>...: each file deleted, then the folders that
/// leaves empty, by a walk that never follows a symbolic link (safe_fs.py)
fn undo_unlink(top: &[u8], paths: &[B]) -> bool {
    let mut args: Vec<&OsStr> = vec![o("unlink"), os(top)];
    args.extend(paths.iter().map(|p| os(p)));
    run::status(&mut safe_fs(&args)) == 0
}

/// undo_apply <top> <to>: deletes first, so a folder that was a file (or
/// the other way) is out of the way of what's put back
fn undo_apply(top: &[u8], to: &[u8], plan: &Plan) -> bool {
    let mut ok = true;
    if !plan.remove.is_empty() && !undo_unlink(top, &plan.remove) {
        ok = false;
    }
    if !plan.restore.is_empty() {
        let src = cat(&[b"--source=", to]);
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
        // grep -v '~': a view of a session is not one
        if line.contains(&b'~') {
            continue;
        }
        // IFS=$'\t' read -r n _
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
        out_bytes(&cat(&[b"  ! ", p, b"  (", why.as_bytes(), b")\n"]));
    }
}

/// `[ -t 0 ] || die ...; read -r -p "Go ahead? [y/N] " ans`: false for
/// anything but y, Y or yes. End of input is read's failure: exit 1.
fn ask() -> bool {
    if unsafe { libc::isatty(0) } != 1 {
        die("add --yes to do it without a terminal to ask on");
    }
    common::flush();
    eprint!("Go ahead? [y/N] ");
    let mut line = B::new();
    let mut got_nl = false;
    // a byte at a time, as bash's read takes it: nothing past the line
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
        die_b(&cat(&[s, b" ran in ", &dir, b", which is gone"]));
    }
    match session_top(s) {
        Some(t) => t,
        None => die_b(&cat(&[&dir, b" is not in a git repository; there is nothing to ", nothing.as_bytes()])),
    }
}

/// `for-each-ref --sort=<sort> [--count=n] --format='%(refname)' <prefix>`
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
    let refs = mapfile(&rl);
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
        common::need("jq");
        // newest first, numbered as --to takes them
        let mut lines = B::new();
        let mut left = 0;
        for (i, r) in refs.iter().enumerate() {
            let n = (i + 1).to_string();
            let start = if i + 1 == at { "true" } else { "false" };
            let (st, o2) = ugit_pipe(
                &ugit(&top, &[o("log"), o("-1"), o("--format=%ct%x09%s"), os(r)]),
                vec![Stage::new(
                    "jq",
                    &[
                        "-cR",
                        "--argjson",
                        "n",
                        &n,
                        "--argjson",
                        "start",
                        start,
                        r#"split("\t") | {n: $n, time: (.[0] | tonumber), subject: (.[1:] | join("\t")), start: $start}"#,
                    ],
                )],
                Output::Capture,
            );
            lines.extend_from_slice(&o2);
            // the loop is a pipeline's subshell, under errexit
            if st != 0 {
                left = st;
                break;
            }
        }
        let (st, _) = run::pipeline(vec![Stage::new("jq", &["-cs", "."])], Input::Bytes(lines), Output::Inherit);
        exit(if st != 0 { st } else { left })
    }
    if list {
        for (i, r) in refs.iter().enumerate() {
            let (_, l) = ugit(&top, &[o("log"), o("-1"), o("--format=%cd  %s"), o("--date=format:%Y-%m-%d %H:%M"), os(r)])
                .subst();
            let mark: &[u8] = if i + 1 == at { b"  <- the session's start, where undo goes" } else { b"" };
            out_bytes(&cat(&[format!("{:>3}  ", i + 1).as_bytes(), &l, mark, b"\n"]));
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
    if !test_le(&to, &refs.len().to_string()) {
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
            die_b(&cat(&[
                other.as_bytes(),
                b" is running in this checkout (",
                &tilde(&top),
                format!("), and its agent could write here mid-undo; end it first (pulsar agent sessions --kill {other})")
                    .as_bytes(),
            ]));
        }
    }
    // ${refs[$((to - 1))]}: bash's arithmetic (a leading 0 is octal), a
    // negative index counted from the end
    // (past the -le test it is a decimal number, which 08 is not to
    // arithmetic: bash stops there)
    let pick = match crate::arith::num_or_exit(to.as_bytes(), &["s", "to"]) {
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
    let (st, target) = ugit(&top, &[o("rev-parse"), os(&pick)]).subst();
    common::errexit(st);
    let msg = cat(&[format!("pulsar: {s} before an undo ").as_bytes(), &date("+%Y-%m-%d %H:%M")]);
    let Some(now) = undo_tree(&top, &msg) else { die("git could not read the files as they are now") };
    let Some(plan) = undo_plan(&top, &now, &target) else {
        die("git could not tell which files it ignores; nothing changed")
    };
    let (st, when) = ugit(&top, &[o("log"), o("-1"), o("--format=%cr"), os(&target)]).subst();
    common::errexit(st);
    let (nr, nd) = (plan.restore.len(), plan.remove.len());
    if nr + nd == 0 {
        if plan.skip.is_empty() {
            out_bytes(&cat(&[b"nothing to do: the files are as they were ", &when, b"\n"]));
        } else {
            out_bytes(&cat(&[b"nothing to do: what changed since ", &when, b" is all left as it is\n"]));
            print_skips(&plan.skip);
        }
        exit(0)
    }
    let what = if redo { b"Takes back the undo".to_vec() } else { cat(&[b"Puts ", &tilde(&top), b" back"]) };
    let (_, as_of) =
        ugit(&top, &[o("log"), o("-1"), o("--format=%cd"), o("--date=format:%Y-%m-%d %H:%M"), os(&target)]).subst();
    out_bytes(&cat(&[&what, b", as of ", &as_of, b" (", &when, b"):\n"]));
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
        out_bytes(&cat(&[if n <= nr { b"  ~ " } else { b"  - " }, p, b"\n"]));
    }
    let (st, parent) = ugit(&top, &[o("rev-parse"), o("-q"), o("--verify"), os(&cat(&[&target, b"^"]))]).subst();
    let parent = if st != 0 { B::new() } else { parent };
    let (st, head) = ugit(&top, &[o("rev-parse"), o("-q"), o("--verify"), o("HEAD")]).subst();
    let head = if st != 0 { B::new() } else { head };
    if !parent.is_empty()
        && !head.is_empty()
        && parent != head
        && ugit(&top, &[o("merge-base"), o("--is-ancestor"), os(&parent), os(&head)]).status() == 0
    {
        let (_, count) = ugit(&top, &[o("rev-list"), o("--count"), os(&cat(&[&parent, b"..", &head]))]).subst();
        let (_, short) = ugit(&top, &[o("rev-parse"), o("--short"), os(&parent)]).subst();
        // printf's %d: a count git didn't print (rev-list failed) is printed
        // as 0 with printf's complaint, and printf's status 1 ends the run
        // there under errexit, before anything is changed
        let (count, complaint) = printf_d(&count);
        if let Some(m) = &complaint {
            common::flush();
            eprintln!("pulsar: printf: {m}");
        }
        out_bytes(&cat(&[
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
        let r = cat(&[format!("refs/pulsar/undone/{s}/").as_bytes(), &date("+%s%N")]);
        common::errexit(ugit(&top, &[o("update-ref"), os(&r), os(&now)]).status());
    }
    if !undo_apply(&top, &target, &plan) {
        die_b(&cat(&[b"git could not restore every file; the state before this is ", &now]));
    }
    if redo {
        common::errexit(ugit(&top, &[o("update-ref"), o("-d"), os(&pick)]).status());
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
/// it died (a die in `$(...)`: the message, and the caller exits 1).
fn agent_diff_base(s: &[u8], top: &[u8], unc: Unc) -> Option<B> {
    let mut unc = unc;
    if unc == Unc::Turn {
        let (_, tl) = refs(top, "-refname", Some("2"), &cat(&[b"refs/pulsar/turn/", s, b"/"]));
        let turns = mapfile(&tl);
        // working (live, not at a turn's end): since the latest turn ended;
        // else the latest ended turn, since the one before it ended
        let at = if common::have("tmux") && atmux_running(s) { subst_b(&alert_now(s)) } else { B::new() };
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
        return Some(subst_b(&o1));
    }
    let mut base = session_get(s, "base").unwrap_or_default();
    if base.is_empty() || ugit(top, &[o("show-ref"), o("--verify"), o("--quiet"), os(&base)]).status() != 0 {
        base = subst_b(&refs(top, "refname", Some("1"), &cat(&[b"refs/pulsar/undo/", s, b"/"])).1);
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
    let msg = cat(&[format!("pulsar: {s} for a diff ").as_bytes(), &date("+%Y-%m-%d %H:%M")]);
    let Some(now) = undo_tree(&top, &msg) else { die("git could not read the files as they are now") };
    let mut tail: Vec<&OsStr> = vec![os(&base), os(&now)];
    if let Some(p) = paths.first() {
        tail.extend([o("--"), p.as_os_str()]);
    }
    if byfile {
        common::need("jq");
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
        let mut rows = B::new();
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
            let mut c = Command::new("jq");
            c.args(["-nc", "--arg", "p"]).arg(os(&p)).args(["--arg", "s", status, "--arg", "a"]).arg(os(&a));
            c.args(["--arg", "r"]).arg(os(&rm)).arg(
                "def n: if . == \"-\" then null else tonumber end;\n                 {path: $p, status: $s, added: ($a | n), removed: ($r | n)}",
            );
            let (st, row) = run::capture(&mut c, None, false);
            rows.extend_from_slice(&row);
            // the loop is a pipeline's subshell, under errexit
            if st != 0 {
                left = st;
                break;
            }
        }
        let (st, _) = run::pipeline(vec![Stage::new("jq", &["-cs", "."])], Input::Bytes(rows), Output::Inherit);
        exit(if st != 0 { st } else { left })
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
    let w = cat(&[b"/", p, b"/"]);
    if w.starts_with(b"//") || contains(&w, b"/../") || contains(&w, b"/./") {
        die("--file wants a path inside the project, as agent diff names it");
    }
    let sl = lossy(s);
    let Some(target) = agent_diff_base(s, top, unc) else { exit(1) };
    if ugit(top, &[o("check-ignore"), o("-q"), o("--no-index"), o("--"), os(p)]).status() == 0 {
        die_b(&cat(&[b"git ignores ", p, b"; undo leaves files git ignores as they are"]));
    }
    let msg = cat(&[format!("pulsar: {sl} before an undo of ").as_bytes(), p, b" ", &date("+%Y-%m-%d %H:%M")]);
    let Some(now) = undo_tree(top, &msg) else { die("git could not read the files as they are now") };
    let then_spec = cat(&[&target, b":", p]);
    let now_spec = cat(&[&now, b":", p]);
    let (st, kind) = ugit(top, &[o("cat-file"), o("-t"), os(&then_spec)]).quiet().subst();
    let had = st == 0;
    if had && kind != b"blob" {
        die_b(&cat(&[p, format!(" was a folder then; undo it with pulsar agent undo {sl}, not --file").as_bytes()]));
    }
    let (st, kind) = ugit(top, &[o("cat-file"), o("-t"), os(&now_spec)]).quiet().subst();
    let has = st == 0;
    if has && kind != b"blob" {
        die_b(&cat(&[p, format!(" is a folder now; undo it with pulsar agent undo {sl}, not --file").as_bytes()]));
    }
    // there, but not in the copy just taken (too big to keep one of): it
    // would be gone for good
    let full = cat(&[top, b"/", p]);
    if !has && (exists(&full) || is_link(&full)) {
        die_b(&cat(&[p, b" is there now, but too big for a copy to take back; nothing changed"]));
    }
    if !had && !has {
        out_bytes(&cat(&[b"nothing to do: ", p, b" was not there then and is not now\n"]));
        exit(0);
    }
    // one git ignored then (an .env the agent took out of .gitignore) isn't
    // the snapshot's to delete
    if !had {
        let (_, ign) = undo_ignored_then(top, &target, &nul_list(&[p.to_vec()]));
        if !subst_warn(&ign).is_empty() {
            die_b(&cat(&[b"git ignored ", p, b" then, so it is not the snapshot's to delete; nothing changed"]));
        }
    }
    if had && has {
        let (_, a) = ugit(top, &[o("rev-parse"), os(&then_spec)]).subst();
        let (_, b) = ugit(top, &[o("rev-parse"), os(&now_spec)]).subst();
        if a == b {
            out_bytes(&cat(&[b"nothing to do: ", p, b" is as it was\n"]));
            exit(0);
        }
    }
    let what = if had { cat(&[b"Puts back ", p, b" as it was"]) } else { cat(&[b"Deletes ", p, b", made since"]) };
    let when: &[u8] = match unc {
        Unc::Commit => b"at the last commit",
        Unc::Turn => b"before the agent's last turn",
        Unc::No => b"when the session started",
    };
    out_bytes(&cat(&[&what, b" ", when, b"\n"]));
    if dry {
        exit(0);
    }
    if !yes && !ask() {
        out("nothing changed\n");
        exit(0);
    }
    let r = cat(&[format!("refs/pulsar/undone/{sl}/").as_bytes(), &date("+%s%N")]);
    common::errexit(ugit(top, &[o("update-ref"), os(&r), os(&now)]).status());
    if had {
        let src = cat(&[b"--source=", &target]);
        let st = ugit(top, &[o("restore"), os(&src), o("--worktree"), o("--"), os(p)])
            .env("GIT_LITERAL_PATHSPECS", o("1"))
            .status();
        if st != 0 {
            die_b(&cat(&[b"git could not restore ", p, b"; the state before this is ", &now]));
        }
    } else if !undo_unlink(top, &[p.to_vec()]) {
        die_b(&cat(&[b"could not delete ", p, b"; the state before this is ", &now]));
    }
    out(&format!("done. pulsar agent undo {sl} --redo takes it back\n"));
    exit(0)
}
