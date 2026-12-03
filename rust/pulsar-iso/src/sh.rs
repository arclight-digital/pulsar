//! What bash did for the originals, done the same way: finding a command on
//! PATH, running it and its pipelines (pipefail: the rightmost failure is
//! the pipeline's status), redirections, command substitution (trailing
//! newlines stripped), errexit as an early return with the failing status,
//! the EXIT trap, and what a non-interactive bash does with SIGTERM, SIGHUP
//! and SIGINT while it waits for a command.
//!
//! The originals' error lines that bash wrote itself ("command not found",
//! a redirection that couldn't open, `${2:?}`) carry the script's line
//! number, so every command is given the line it was on in the original.

use std::ffi::{CStr, OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// How a run ends early: `exit N` (or errexit with a command's status), or
/// a fatal signal bash would have died of after its EXIT trap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal(i32),
}

pub type R<T> = Result<T, Exit>;

static PENDING: AtomicU32 = AtomicU32::new(0);
static IN_TRAP: AtomicBool = AtomicBool::new(false);
static INHERITED: std::sync::OnceLock<Vec<OsString>> = std::sync::OnceLock::new();

fn inherited(name: &str) -> bool {
    INHERITED.get().is_some_and(|v| v.iter().any(|k| k == name))
}

/// `NAME=value` in the original. A variable the script was handed in its
/// environment stays exported, so the commands it runs afterwards see the
/// new value; any other is the script's own and they never see it.
pub fn setv(name: &str, value: impl AsRef<OsStr>) {
    if inherited(name) {
        std::env::set_var(name, value);
    }
}

/// `NAME=(...)` or `mapfile -t NAME`: an array, which bash does not export,
/// so an inherited variable of that name leaves the commands' environment.
pub fn seta(name: &str) {
    if inherited(name) {
        std::env::remove_var(name);
    }
}

/// `local NAME=value` in a function: the same, until the function returns.
/// `local NAME` with no value (or `local NAME=(...)`) leaves what the
/// commands see as it was until the function assigns the name.
pub struct Local(&'static str, Option<OsString>);

pub fn local(name: &'static str, value: Option<&OsStr>) -> Option<Local> {
    if !inherited(name) {
        return None;
    }
    let old = std::env::var_os(name);
    if let Some(v) = value {
        std::env::set_var(name, v);
    }
    Some(Local(name, old))
}

/// SHLVL one down, as bash sets it for a command it runs without forking
/// (`exec`, or the one command of a `$(...)`).
pub fn shlvl_down() -> Option<String> {
    std::env::var("SHLVL").ok().and_then(|s| s.parse::<i64>().ok()).map(|l| (l - 1).to_string())
}

impl Drop for Local {
    fn drop(&mut self) {
        match &self.1 {
            Some(v) => std::env::set_var(self.0, v),
            None => std::env::remove_var(self.0),
        }
    }
}

extern "C" fn on_signal(sig: libc::c_int) {
    PENDING.fetch_or(1 << sig, Ordering::SeqCst);
}

/// The signals that were ignored when the program started (one bit each),
/// read before Rust's runtime sets SIGPIPE to ignored for itself: a
/// constructor in .init_array runs before main's runtime setup does.
static IGNORED_AT_ENTRY: AtomicU32 = AtomicU32::new(0);

extern "C" fn note_entry_dispositions() {
    for sig in [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGPIPE] {
        // SAFETY: a query (no new action) into a zeroed struct of our own.
        unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN {
                IGNORED_AT_ENTRY.fetch_or(1 << sig, Ordering::SeqCst);
            }
        }
    }
}

#[used]
#[link_section = ".init_array"]
static NOTE_ENTRY_DISPOSITIONS: extern "C" fn() = note_entry_dispositions;

/// Whether `sig` was ignored when the program started. bash keeps such a
/// signal ignored: it can't be trapped, and every command it runs starts
/// with it ignored too (a script under nohup, one a script started with &,
/// one a service started with SIGPIPE ignored).
pub fn ignored_at_entry(sig: i32) -> bool {
    IGNORED_AT_ENTRY.load(Ordering::SeqCst) & (1 << sig) != 0
}

/// What a command starts with, as bash's commands did: the dispositions
/// the program was started with. A signal it handles goes back to the
/// default at exec by itself; SIGPIPE, which std's spawn sets back to the
/// default, is ignored again when it was ignored at the start.
pub fn child_signals(c: &mut Command) {
    let pipe_ignored = ignored_at_entry(libc::SIGPIPE);
    // SAFETY: signal(2) is async-signal-safe, as pre_exec requires.
    unsafe {
        c.pre_exec(move || {
            if pipe_ignored {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            }
            Ok(())
        });
    }
}

/// SIGPIPE as the program started with it (bash leaves it alone: the
/// default, so a write to a closed pipe ends the program, unless it was
/// started ignored), and TERM, HUP and INT noted rather than fatal, so the
/// EXIT trap can run first, each only when it wasn't ignored at the start
/// (bash can't trap a signal ignored on entry, and leaves it ignored). No
/// SA_RESTART: waitpid returns EINTR and the wait sees the flag.
pub fn init_signals() {
    // keeps the constructor's object in the link
    std::hint::black_box(&NOTE_ENTRY_DISPOSITIONS);
    unsafe {
        let pipe = if ignored_at_entry(libc::SIGPIPE) { libc::SIG_IGN } else { libc::SIG_DFL };
        libc::signal(libc::SIGPIPE, pipe);
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            if ignored_at_entry(sig) {
                continue;
            }
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
            libc::sigemptyset(&mut sa.sa_mask);
            sa.sa_flags = 0;
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

fn pending(sig: i32) -> bool {
    PENDING.load(Ordering::SeqCst) & (1 << sig) != 0
}

fn clear(sig: i32) {
    PENDING.fetch_and(!(1 << sig), Ordering::SeqCst);
}

/// A TERM, HUP or INT that has arrived since the last command: bash acts on
/// it before it starts the next one.
pub fn check_signals() -> R<()> {
    if IN_TRAP.load(Ordering::SeqCst) {
        return Ok(());
    }
    for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        if pending(sig) {
            return Err(Exit::Signal(sig));
        }
    }
    Ok(())
}

/// Block the three signals in this thread (a reader or writer thread), so
/// they reach the thread that is waiting for the command; and SIGPIPE, so
/// a reader gone early fails the write (the pipeline's printf, 141) rather
/// than ending the program as it never ended bash.
fn block_signals_here() {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT, libc::SIGPIPE] {
            libc::sigaddset(&mut set, sig);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
}

/// The C library's text for an errno, as the coreutils and bash print it.
pub fn strerror(errno: i32) -> String {
    unsafe { CStr::from_ptr(libc::strerror(errno)).to_string_lossy().into_owned() }
}

fn write_fd(fd: i32, mut data: &[u8]) -> std::io::Result<()> {
    while !data.is_empty() {
        let n = unsafe { libc::write(fd, data.as_ptr().cast(), data.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        data = &data[n as usize..];
    }
    Ok(())
}

/// The program as it was started: $0 for bash's own messages and for the
/// paths the originals found from their own location.
pub struct Sh {
    pub argv0: OsString,
}

impl Sh {
    /// bash's $0 for a script: the path it was started by, or, for a bare
    /// name found on PATH, the path bash found it at.
    pub fn new() -> Sh {
        init_signals();
        let mut argv0 = std::env::args_os().next().unwrap_or_default();
        if !argv0.as_bytes().contains(&b'/') {
            if let Found::Exec(p) = lookup(&argv0) {
                argv0 = p.into_os_string();
            }
        }
        // What a bash script's commands find in their environment besides
        // what it was given: PWD, SHLVL one up, and (per command, see
        // pipeline) `_`, the path of the command.
        let names: Vec<OsString> = std::env::vars_os().map(|(k, _)| k).collect();
        let _ = INHERITED.set(names);
        let pwd = logical_abs(Path::new("."));
        std::env::set_var("PWD", &pwd);
        let level = std::env::var("SHLVL")
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .map_or(1, |n| if n < 0 { 0 } else { n + 1 });
        std::env::set_var("SHLVL", level.to_string());
        Sh { argv0 }
    }

    /// `cd DIR`: the folder, and PWD and OLDPWD as bash exports them.
    pub fn cd(&self, line: u32, dir: &Path) -> R<()> {
        let old = std::env::var_os("PWD");
        let new = logical_abs(dir);
        if let Err(e) = std::env::set_current_dir(dir) {
            self.bash_err(line, cat(&[b"cd: ", bytes(dir), b": ", strerror(e.raw_os_error().unwrap_or(0)).as_bytes()]));
            return Err(Exit::Code(1));
        }
        if let Some(o) = old {
            std::env::set_var("OLDPWD", o);
        }
        std::env::set_var("PWD", new);
        Ok(())
    }

    /// A line on stdout (echo, printf). A write that fails other than on a
    /// closed pipe (which ends the program, as it ended bash) is the
    /// builtin's failure, which errexit makes the program's.
    pub fn out(&self, data: impl AsRef<[u8]>) -> R<()> {
        self.write(1, data.as_ref())
    }

    pub fn err(&self, data: impl AsRef<[u8]>) -> R<()> {
        self.write(2, data.as_ref())
    }

    fn write(&self, fd: i32, data: &[u8]) -> R<()> {
        match write_fd(fd, data) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = write_fd(2, format!("write error: {}\n", strerror(e.raw_os_error().unwrap_or(0))).as_bytes());
                Err(Exit::Code(1))
            }
        }
    }

    /// `echo "$*" >&2; exit N`
    pub fn die(&self, code: i32, msg: impl AsRef<[u8]>) -> R<()> {
        let mut m = msg.as_ref().to_vec();
        m.push(b'\n');
        self.err(m)?;
        Err(Exit::Code(code))
    }

    /// bash's own error line: "<$0>: line N: <text>"
    pub fn bash_err(&self, line: u32, text: impl AsRef<[u8]>) {
        let mut m = self.argv0.as_bytes().to_vec();
        m.extend_from_slice(format!(": line {line}: ").as_bytes());
        m.extend_from_slice(text.as_ref());
        m.push(b'\n');
        let _ = write_fd(2, &m);
    }

    /// The folder holding the program, as `dirname "$0"` (or
    /// `dirname "${BASH_SOURCE[0]}"`) gives it: "." for a bare name.
    pub fn dirname0(&self) -> OsString {
        dirname(&self.argv0)
    }

    /// `REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"`: the folder
    /// above the program's, made absolute and with `..` taken off the path
    /// as written, as cd and pwd do (the logical path: a link to the program
    /// counts where the link is).
    pub fn repo(&self) -> PathBuf {
        let mut p = self.dirname0();
        p.push("/..");
        logical_abs(Path::new(&p))
    }
}

impl Default for Sh {
    fn default() -> Self {
        Sh::new()
    }
}

/// `dirname`: "." for a name with no slash, "/" for one under the root.
pub fn dirname(p: &OsStr) -> OsString {
    let b = p.as_bytes();
    let mut end = b.len();
    while end > 1 && b[end - 1] == b'/' {
        end -= 1;
    }
    let b = &b[..end];
    match b.iter().rposition(|&c| c == b'/') {
        None => OsString::from("."),
        Some(i) => {
            let mut j = i;
            while j > 0 && b[j - 1] == b'/' {
                j -= 1;
            }
            if j == 0 {
                OsString::from("/")
            } else {
                OsString::from_vec(b[..j].to_vec())
            }
        }
    }
}

/// `basename NAME [SUFFIX]`
pub fn basename(p: &[u8], suffix: &[u8]) -> Vec<u8> {
    let mut end = p.len();
    while end > 1 && p[end - 1] == b'/' {
        end -= 1;
    }
    let p = &p[..end];
    let start = p.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
    let name = if p == b"/" { p } else { &p[start..] };
    if !suffix.is_empty() && name.len() > suffix.len() && name.ends_with(suffix) {
        name[..name.len() - suffix.len()].to_vec()
    } else {
        name.to_vec()
    }
}

/// An absolute path with `.` and `..` resolved on the path as written, as
/// bash's cd does by default (`..` takes off the component before it).
pub fn logical_abs(p: &Path) -> PathBuf {
    let base = if p.is_absolute() {
        PathBuf::from("/")
    } else {
        std::env::var_os("PWD")
            .map(PathBuf::from)
            .filter(|d| d.is_absolute() && same_dir(d, Path::new(".")))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"))
    };
    let mut parts: Vec<OsString> = base.components().filter_map(|c| match c {
        std::path::Component::Normal(s) => Some(s.to_os_string()),
        _ => None,
    }).collect();
    for c in p.components() {
        match c {
            std::path::Component::Normal(s) => parts.push(s.to_os_string()),
            std::path::Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    let mut out = PathBuf::from("/");
    for s in parts {
        out.push(s);
    }
    out
}

fn same_dir(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

/// `[ -r PATH ]`, `[ -w ]`, `[ -x ]`: access(2), as test does.
pub fn access(p: &Path, mode: i32) -> bool {
    let c = match std::ffi::CString::new(p.as_os_str().as_bytes()) {
        Ok(c) => c,
        Err(_) => return false,
    };
    unsafe { libc::access(c.as_ptr(), mode) == 0 }
}

pub fn readable(p: &Path) -> bool {
    access(p, libc::R_OK)
}

pub fn executable(p: &Path) -> bool {
    access(p, libc::X_OK)
}

/// `[ -f PATH ]`: a regular file, through links.
pub fn is_file(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

/// `[ -d PATH ]`
pub fn is_dir(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// `[ -s PATH ]`: exists and is not empty.
pub fn nonempty(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
}

/// `${VAR:-}`: unset and empty are the same.
pub fn var(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

pub fn var_or(name: &str, default: &str) -> OsString {
    var(name).unwrap_or_else(|| OsString::from(default))
}

/// What a lookup of a command name found.
pub enum Found {
    Exec(PathBuf),
    /// a file of that name, but none that may be run: bash runs it and
    /// fails with "Permission denied"
    NotExec(PathBuf),
    Missing,
}

impl Found {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Found::Exec(p) => Some(p),
            _ => None,
        }
    }
}

/// bash's search: a name with a slash is itself; otherwise the first
/// executable regular file of that name in PATH's folders, in order (an
/// empty entry is the current folder).
pub fn lookup(name: &OsStr) -> Found {
    if name.as_bytes().contains(&b'/') {
        return Found::Exec(PathBuf::from(name));
    }
    if name.is_empty() {
        return Found::Missing;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut first_file = None;
    for dir in path.as_bytes().split(|&c| c == b':') {
        let d = if dir.is_empty() { Path::new(".") } else { Path::new(OsStr::from_bytes(dir)) };
        let cand = d.join(name);
        if let Ok(m) = std::fs::metadata(&cand) {
            if m.is_dir() {
                continue;
            }
            if executable(&cand) {
                return Found::Exec(cand);
            }
            if first_file.is_none() {
                first_file = Some(cand);
            }
        }
    }
    match first_file {
        Some(p) => Found::NotExec(p),
        None => Found::Missing,
    }
}

/// `command -v NAME >/dev/null`
pub fn command_v(name: &str) -> bool {
    matches!(lookup(OsStr::new(name)), Found::Exec(_))
}

/// Where a command's input comes from.
pub enum In {
    Inherit,
    /// a here-string or a pipe from printf: these bytes, then end of file
    Bytes(Vec<u8>),
    /// `< FILE`
    File(PathBuf),
}

/// Where its output goes.
#[derive(Clone)]
pub enum Out {
    Inherit,
    /// `$(...)`
    Capture,
    /// `> FILE`, or `>> FILE` when append
    File(PathBuf, bool),
    Null,
}

/// Where a stage's stderr goes.
#[derive(Clone)]
pub enum Err2 {
    Inherit,
    Null,
    File(PathBuf, bool),
    /// `2>&1`
    Stdout,
}

/// One command of a pipeline, with the line it was on in the original.
pub struct Cmd {
    pub line: u32,
    pub name: OsString,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub stderr: Err2,
    /// the whole of a `$(...)` in the original
    pub subst: bool,
}

pub fn cmd(line: u32, name: impl AsRef<OsStr>) -> Cmd {
    Cmd { line, name: name.as_ref().to_os_string(), args: Vec::new(), cwd: None, stderr: Err2::Inherit, subst: false }
}

impl Cmd {
    /// This command was the whole of a `$(...)` in the original.
    pub fn whole_subst(mut self) -> Cmd {
        self.subst = true;
        self
    }
    pub fn arg(mut self, a: impl AsRef<OsStr>) -> Cmd {
        self.args.push(a.as_ref().to_os_string());
        self
    }
    pub fn args<I, S>(mut self, a: I) -> Cmd
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for x in a {
            self.args.push(x.as_ref().to_os_string());
        }
        self
    }
    pub fn cwd(mut self, d: impl Into<PathBuf>) -> Cmd {
        self.cwd = Some(d.into());
        self
    }
    pub fn stderr(mut self, e: Err2) -> Cmd {
        self.stderr = e;
        self
    }
}

/// What a pipeline did: each command's status (exit code, or 128 + the
/// signal that ended it), and the output a substitution captured.
pub struct Done {
    pub statuses: Vec<i32>,
    pub out: Vec<u8>,
}

impl Done {
    /// pipefail: the rightmost command that failed, else 0
    pub fn status(&self) -> i32 {
        self.statuses.iter().rev().copied().find(|&s| s != 0).unwrap_or(0)
    }
    pub fn ok(&self) -> bool {
        self.status() == 0
    }
    /// `$(...)`: the output with its trailing newlines taken off (and any
    /// NUL bytes, which bash drops)
    pub fn text(&self) -> Vec<u8> {
        subst_text(&self.out)
    }
    /// errexit: a failure ends the program with its status
    pub fn check(self) -> R<Done> {
        match self.status() {
            0 => Ok(self),
            s => Err(Exit::Code(s)),
        }
    }
}

pub fn subst_text(b: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = b.iter().copied().filter(|&c| c != 0).collect();
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

fn open_out(path: &Path, append: bool) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create(true).mode(0o666);
    if append {
        o.append(true);
    } else {
        o.truncate(true);
    }
    o.open(path)
}

fn pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0; 2];
    let r = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    assert_eq!(r, 0, "pipe2");
    unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
}

fn dup(fd: i32) -> OwnedFd {
    let n = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    assert!(n >= 0, "dup");
    unsafe { OwnedFd::from_raw_fd(n) }
}

fn devnull(write: bool) -> std::io::Result<File> {
    OpenOptions::new().read(!write).write(write).open("/dev/null")
}

/// Wait for a child as bash does: a TERM or HUP ends the wait at once (bash
/// runs its trap and dies, leaving the command running); an INT is acted on
/// only if the command died of one too, as bash assumes a command that
/// survived ^C handled it.
fn wait_child(pid: i32) -> R<i32> {
    let mut st: libc::c_int = 0;
    loop {
        if !IN_TRAP.load(Ordering::SeqCst) && (pending(libc::SIGTERM) || pending(libc::SIGHUP)) {
            return Err(Exit::Signal(if pending(libc::SIGTERM) { libc::SIGTERM } else { libc::SIGHUP }));
        }
        let r = unsafe { libc::waitpid(pid, &mut st, 0) };
        if r == pid {
            break;
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return Ok(127);
    }
    let status = if libc::WIFEXITED(st) {
        libc::WEXITSTATUS(st)
    } else if libc::WIFSIGNALED(st) {
        128 + libc::WTERMSIG(st)
    } else {
        1
    };
    if !IN_TRAP.load(Ordering::SeqCst) && pending(libc::SIGINT) {
        if libc::WIFSIGNALED(st) && libc::WTERMSIG(st) == libc::SIGINT {
            return Err(Exit::Signal(libc::SIGINT));
        }
        clear(libc::SIGINT);
    }
    Ok(status)
}

/// Run a pipeline: `a | b | c < in > out`. A command bash couldn't find or
/// run gets bash's error line and 127 (or 126), and the rest still run.
pub fn pipeline(sh: &Sh, cmds: Vec<Cmd>, input: In, output: Out) -> R<Done> {
    check_signals()?;
    let n = cmds.len();
    let first_line = cmds.first().map_or(0, |c| c.line);
    // bash opens the redirections before it looks for the command
    let mut out_file = None;
    match &output {
        Out::File(p, append) => match open_out(p, *append) {
            Ok(f) => out_file = Some(f),
            Err(e) => {
                sh.bash_err(first_line, [p.as_os_str().as_bytes(), b": ", strerror(e.raw_os_error().unwrap_or(0)).as_bytes()].concat());
                return Ok(Done { statuses: vec![1], out: Vec::new() });
            }
        },
        Out::Null => out_file = Some(devnull(true).expect("/dev/null")),
        _ => {}
    }
    let mut in_file = None;
    if let In::File(p) = &input {
        match File::open(p) {
            Ok(f) => in_file = Some(f),
            Err(e) => {
                sh.bash_err(first_line, [p.as_os_str().as_bytes(), b": ", strerror(e.raw_os_error().unwrap_or(0)).as_bytes()].concat());
                return Ok(Done { statuses: vec![1], out: Vec::new() });
            }
        }
    }

    // `$(cmd args)`, one command and no redirection: bash runs it in the
    // substitution's subshell without another fork, and takes SHLVL back
    // down one for it first.
    let no_fork_subst = n == 1
        && cmds[0].subst
        && matches!(output, Out::Capture)
        && matches!(input, In::Inherit)
        && matches!(cmds[0].stderr, Err2::Inherit)
        && cmds[0].cwd.is_none();
    let shlvl = if no_fork_subst { shlvl_down() } else { None };

    let mut statuses = vec![0; n];
    let mut pids: Vec<Option<i32>> = vec![None; n];
    let mut writer = None;
    let mut reader = None;

    // stdin of the first stage
    let mut next_in: Option<OwnedFd> = match input {
        In::Inherit => None,
        In::File(_) => in_file.map(OwnedFd::from),
        In::Bytes(b) => {
            let (r, w) = pipe();
            writer = Some(std::thread::spawn(move || {
                block_signals_here();
                let mut f = File::from(w);
                // a reader that went away: printf in bash dies of SIGPIPE
                match f.write_all(&b) {
                    Ok(()) => 0,
                    Err(_) => 141,
                }
            }));
            Some(r)
        }
    };

    for (i, c) in cmds.into_iter().enumerate() {
        let last = i + 1 == n;
        let stdin_fd = next_in.take();
        let (stdout_fd, stage_out): (Option<OwnedFd>, Option<OwnedFd>) = if !last {
            let (r, w) = pipe();
            (Some(w), Some(r))
        } else {
            match &output {
                Out::Inherit => (None, None),
                Out::Capture => {
                    let (r, w) = pipe();
                    reader = Some(std::thread::spawn(move || {
                        block_signals_here();
                        let mut f = File::from(r);
                        let mut v = Vec::new();
                        let _ = f.read_to_end(&mut v);
                        v
                    }));
                    (Some(w), None)
                }
                Out::File(..) | Out::Null => (out_file.take().map(OwnedFd::from), None),
            }
        };
        next_in = stage_out;

        let stderr_fd: Option<OwnedFd> = match &c.stderr {
            Err2::Inherit => None,
            Err2::Null => Some(devnull(true).expect("/dev/null").into()),
            Err2::File(p, append) => match open_out(p, *append) {
                Ok(f) => Some(f.into()),
                Err(e) => {
                    sh.bash_err(c.line, [p.as_os_str().as_bytes(), b": ", strerror(e.raw_os_error().unwrap_or(0)).as_bytes()].concat());
                    statuses[i] = 1;
                    continue;
                }
            },
            Err2::Stdout => Some(match &stdout_fd {
                Some(fd) => dup(fd.as_raw_fd()),
                None => dup(1),
            }),
        };

        let path = match lookup(&c.name) {
            Found::Exec(p) => p,
            Found::NotExec(p) => {
                let mut m = p.as_os_str().as_bytes().to_vec();
                m.extend_from_slice(b": Permission denied");
                write_err_to(&stderr_fd, sh, c.line, &m);
                statuses[i] = 126;
                continue;
            }
            Found::Missing => {
                let mut m = c.name.as_bytes().to_vec();
                m.extend_from_slice(b": command not found");
                write_err_to(&stderr_fd, sh, c.line, &m);
                statuses[i] = 127;
                continue;
            }
        };
        let mut command = Command::new(&path);
        command.arg0(&c.name).args(&c.args).env("_", &path);
        child_signals(&mut command);
        if let Some(l) = &shlvl {
            command.env("SHLVL", l);
        }
        if let Some(d) = &c.cwd {
            // `( cd DIR && cmd )`: the subshell's cd sets PWD and OLDPWD
            command.current_dir(d);
            if let Some(old) = std::env::var_os("PWD") {
                command.env("OLDPWD", old);
            }
            command.env("PWD", logical_abs(d));
        }
        command.stdin(match stdin_fd {
            Some(fd) => Stdio::from(fd),
            None => Stdio::inherit(),
        });
        command.stdout(match stdout_fd {
            Some(fd) => Stdio::from(fd),
            None => Stdio::inherit(),
        });
        command.stderr(match stderr_fd {
            Some(fd) => Stdio::from(fd),
            None => Stdio::inherit(),
        });
        match command.spawn() {
            Ok(child) => {
                pids[i] = Some(child.id() as i32);
                // the Child is dropped without a wait: wait_child reaps it
                drop(child);
            }
            Err(e) => {
                let errno = e.raw_os_error().unwrap_or(0);
                let (text, code) = match errno {
                    libc::ENOENT => ("No such file or directory".to_string(), 127),
                    libc::ENOEXEC => ("cannot execute binary file: Exec format error".to_string(), 126),
                    _ => (strerror(errno), 126),
                };
                let mut m = path.as_os_str().as_bytes().to_vec();
                m.extend_from_slice(b": ");
                m.extend_from_slice(text.as_bytes());
                sh.bash_err(c.line, &m);
                statuses[i] = code;
            }
        }
    }
    drop(next_in);

    let mut result = Ok(());
    for (i, pid) in pids.iter().enumerate() {
        if let Some(pid) = pid {
            match wait_child(*pid) {
                Ok(s) => statuses[i] = s,
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
    }
    result?;
    if let Some(w) = writer {
        let s = w.join().unwrap_or(0);
        // the writer is the pipeline's first element
        if s != 0 {
            statuses.insert(0, s);
        } else {
            statuses.insert(0, 0);
        }
    }
    let out = match reader {
        Some(r) => r.join().unwrap_or_default(),
        None => Vec::new(),
    };
    Ok(Done { statuses, out })
}

fn write_err_to(fd: &Option<OwnedFd>, sh: &Sh, line: u32, text: &[u8]) {
    match fd {
        None => sh.bash_err(line, text),
        Some(fd) => {
            let mut m = sh.argv0.as_bytes().to_vec();
            m.extend_from_slice(format!(": line {line}: ").as_bytes());
            m.extend_from_slice(text);
            m.push(b'\n');
            let _ = write_fd(fd.as_raw_fd(), &m);
        }
    }
}

/// One command, its output where `output` says.
pub fn run(sh: &Sh, c: Cmd, input: In, output: Out) -> R<Done> {
    pipeline(sh, vec![c], input, output)
}

/// A plain command line: stdin, stdout and stderr the program's own.
pub fn run0(sh: &Sh, c: Cmd) -> R<i32> {
    Ok(pipeline(sh, vec![c], In::Inherit, Out::Inherit)?.status())
}

/// A plain command line under errexit.
pub fn must(sh: &Sh, c: Cmd) -> R<()> {
    match run0(sh, c)? {
        0 => Ok(()),
        s => Err(Exit::Code(s)),
    }
}

/// `$(...)`'s text from what it captured, with bash's warning when it
/// dropped NUL bytes (an unsigned module's tail, a binary error body).
pub fn subst_at(sh: &Sh, line: u32, b: &[u8]) -> Vec<u8> {
    if b.contains(&0) {
        sh.bash_err(line, "warning: command substitution: ignored null byte in input");
    }
    subst_text(b)
}

/// `$(cmd)` used as a word: its text, whatever its status.
pub fn subst(sh: &Sh, c: Cmd) -> R<Vec<u8>> {
    let line = c.line;
    Ok(subst_at(sh, line, &run(sh, c.whole_subst(), In::Inherit, Out::Capture)?.out))
}

/// `$(a | b | c)` used as a word: its text, whatever its status.
pub fn subst_pipe(sh: &Sh, line: u32, cmds: Vec<Cmd>, input: In) -> R<Vec<u8>> {
    Ok(subst_at(sh, line, &pipeline(sh, one_whole(cmds), input, Out::Capture)?.out))
}

/// A lone command is the whole of its `$(...)` (see pipeline).
fn one_whole(mut cmds: Vec<Cmd>) -> Vec<Cmd> {
    if cmds.len() == 1 {
        cmds[0].subst = true;
    }
    cmds
}

/// `x="$(cmd)"`: errexit applies to the assignment.
pub fn assign(sh: &Sh, c: Cmd, input: In) -> R<Vec<u8>> {
    let line = c.line;
    let d = run(sh, c.whole_subst(), input, Out::Capture)?;
    let text = subst_at(sh, line, &d.out);
    d.check()?;
    Ok(text)
}

/// `x="$(a | b | c)"` under pipefail: errexit applies to the assignment.
pub fn assign_pipe(sh: &Sh, line: u32, cmds: Vec<Cmd>, input: In) -> R<Vec<u8>> {
    let d = pipeline(sh, one_whole(cmds), input, Out::Capture)?;
    let text = subst_at(sh, line, &d.out);
    d.check()?;
    Ok(text)
}

/// `set -a; . FILE; set +a` under `set -euo pipefail`, with `.` on line
/// `line` of the original: the file is read by bash itself, so every shape
/// bash accepts is read as bash reads it (export with a tab, quotes, `$NAME`,
/// `~`, a CR kept in a CRLF file) and every file bash refuses (a folder, an
/// unset $NAME under set -u, a failing command, `exit N`) stops the program
/// with bash's own message and status before anything else runs. bash's $0
/// is this program's, so its messages read as the original's did. What the
/// file leaves exported comes back NUL-separated on a pipe (builtins only)
/// and becomes this program's environment: added, changed and removed
/// names. What it can't carry over: a `cd`, functions, and the original's
/// own unexported variables, which the file could have read.
pub fn source_exported(sh: &Sh, line: u32, file: &OsStr) -> R<()> {
    check_signals()?;
    let bash = match lookup(OsStr::new("bash")) {
        Found::Exec(p) => p,
        _ => match ["/usr/bin/bash", "/bin/bash"].iter().map(PathBuf::from).find(|p| executable(p)) {
            Some(p) => p,
            None => {
                sh.bash_err(line, "bash: command not found");
                return Err(Exit::Code(127));
            }
        },
    };
    // the `.` on the original's line, so bash's own messages name it
    let mut script = String::from("set -euo pipefail; set -a");
    script.push_str(&"\n".repeat(line.saturating_sub(1).max(1) as usize));
    script.push_str(". \"$1\"\nset +a +u\n");
    script.push_str("compgen -e | while builtin read -r n; do builtin printf '%s=%s\\0' \"$n\" \"${!n-}\"; done >&3\n");
    let (r, w) = pipe();
    let wfd = w.as_raw_fd();
    let mut c = Command::new(&bash);
    c.arg0("bash").arg("-c").arg(&script).arg(&sh.argv0).arg(file).env_remove("BASH_ENV");
    child_signals(&mut c);
    // SAFETY: dup2 and fcntl are async-signal-safe.
    unsafe {
        c.pre_exec(move || {
            if wfd == 3 {
                libc::fcntl(3, libc::F_SETFD, 0);
            } else if libc::dup2(wfd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            sh.bash_err(line, cat(&[bash.as_os_str().as_bytes(), b": ", strerror(e.raw_os_error().unwrap_or(0)).as_bytes()]));
            return Err(Exit::Code(126));
        }
    };
    let pid = child.id() as i32;
    drop(child);
    drop(w);
    let mut dump = Vec::new();
    let _ = File::from(r).read_to_end(&mut dump);
    let status = wait_child(pid)?;
    if status != 0 {
        return Err(Exit::Code(status));
    }
    let mut seen: Vec<OsString> = Vec::new();
    for entry in dump.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let Some(eq) = entry.iter().position(|&b| b == b'=') else { continue };
        let (k, v) = (OsStr::from_bytes(&entry[..eq]), OsStr::from_bytes(&entry[eq + 1..]));
        seen.push(k.to_os_string());
        if matches!(k.as_bytes(), b"SHLVL" | b"_" | b"PWD" | b"OLDPWD") {
            continue;
        }
        if std::env::var_os(k).as_deref() != Some(v) {
            std::env::set_var(k, v);
        }
    }
    // what the file unset (names bash could have exported)
    let names: Vec<OsString> = std::env::vars_os().map(|(k, _)| k).collect();
    for k in names {
        let kb = k.as_bytes();
        let valid = !kb.is_empty()
            && (kb[0].is_ascii_alphabetic() || kb[0] == b'_')
            && kb.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_');
        if valid && !seen.contains(&k) && !matches!(kb, b"SHLVL" | b"_" | b"PWD" | b"OLDPWD" | b"BASH_ENV") {
            std::env::remove_var(&k);
        }
    }
    Ok(())
}

/// Run the EXIT trap and end as bash would: with the status the run ended
/// with (or the one a failing trap command set, errexit applying inside the
/// trap too), or, after a fatal signal, by that signal.
pub fn finish(result: R<()>, trap: impl FnOnce() -> R<()>) -> ! {
    IN_TRAP.store(true, Ordering::SeqCst);
    let trapped = trap();
    let _ = std::io::stdout().flush();
    match result {
        Err(Exit::Signal(sig)) => unsafe {
            libc::signal(sig, libc::SIG_DFL);
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, sig);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
            libc::raise(sig);
            libc::_exit(128 + sig);
        },
        Err(Exit::Code(c)) => match trapped {
            Err(Exit::Code(t)) => std::process::exit(t),
            _ => std::process::exit(c),
        },
        Ok(()) => match trapped {
            Err(Exit::Code(t)) => std::process::exit(t),
            _ => std::process::exit(0),
        },
    }
}

/// Lines of a captured output as mapfile -t reads them: split on newlines,
/// a last line without one still a line, nothing for empty output.
pub fn lines(b: &[u8]) -> Vec<Vec<u8>> {
    if b.is_empty() {
        return Vec::new();
    }
    let mut v: Vec<Vec<u8>> = b.split(|&c| c == b'\n').map(|l| l.to_vec()).collect();
    if b.ends_with(b"\n") {
        v.pop();
    }
    v
}

/// Concatenate byte pieces.
pub fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

pub fn os(b: impl Into<Vec<u8>>) -> OsString {
    OsString::from_vec(b.into())
}

pub fn bytes(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirname_and_basename_as_the_coreutils_give_them() {
        assert_eq!(dirname(OsStr::new("build-iso")), ".");
        assert_eq!(dirname(OsStr::new("/a//b/")), "/a");
        assert_eq!(dirname(OsStr::new("/x")), "/");
        assert_eq!(basename(b"/a/b.tar.gz", b".tar.gz"), b"b");
        assert_eq!(basename(b".tar.gz", b".tar.gz"), b".tar.gz");
        assert_eq!(basename(b"/a/b/", b""), b"b");
    }

    #[test]
    fn a_pipelines_status_is_its_rightmost_failure() {
        let d = Done { statuses: vec![0, 3, 0, 5, 0], out: Vec::new() };
        assert_eq!(d.status(), 5);
        assert_eq!(subst_text(b"a\0b\n\n"), b"ab");
        assert_eq!(lines(b"a\n\nb"), [b"a".to_vec(), Vec::new(), b"b".to_vec()]);
    }

    #[test]
    fn dot_dot_comes_off_the_path_as_written() {
        assert_eq!(logical_abs(Path::new("/r/scripts/..")), PathBuf::from("/r"));
        assert_eq!(logical_abs(Path::new("/r/./a/../b")), PathBuf::from("/r/b"));
    }
}
