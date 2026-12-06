//! What every program here shares: how it ends (`Exit`), its lines on the
//! two streams, the commands it runs, and what it removes on its way out.
//!
//! An error is one line on standard error, `<program>: <why>`, and a status.
//!
//! Cleanup: a program registers the files and folders it must not leave
//! behind (`remove_at_exit`), the commands it must not leave running
//! (`spawn_tied`) and anything else it has to undo (`at_exit`). They go
//! when the program ends, however it ends: main
//! calls `cleanup` before it exits, and `watch_signals` starts a thread
//! that takes HUP, INT, PIPE, ALRM, TERM, USR1, USR2 and VTALRM, runs the
//! same cleanup, and then lets the signal end the process by its default
//! action. A signal that was ignored when the program started stays
//! ignored, for it and for the commands it runs.

use nix::sys::signal::{self, SigHandler, SigSet, Signal};
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The status to leave with, on its way to main.
#[derive(Debug, PartialEq, Eq)]
pub struct Exit(pub i32);
pub type R<T = ()> = Result<T, Exit>;

static PROGRAM: OnceLock<String> = OnceLock::new();
static ARGV0: OnceLock<String> = OnceLock::new();

/// The program's name in its messages (`nightly`), and the path it was run
/// by.
pub fn set_program(name: &str, argv0: &str) {
    let _ = PROGRAM.set(name.to_string());
    let _ = ARGV0.set(argv0.to_string());
}

pub fn program() -> &'static str {
    PROGRAM.get().map(String::as_str).unwrap_or("pulsar-release")
}

/// The repository this program belongs to: the parent of the folder the
/// path it was run by is in (`<repo>/scripts/nightly.sh`).
pub fn repo() -> R<PathBuf> {
    let a0 = ARGV0.get().map(String::as_str).unwrap_or("");
    let script = if a0.contains('/') { PathBuf::from(a0) } else { std::env::current_exe().unwrap_or_else(|_| PathBuf::from(a0)) };
    let mut abs = std::path::absolute(&script).unwrap_or(script);
    if abs.components().any(|c| c == std::path::Component::ParentDir) {
        abs = abs.canonicalize().unwrap_or(abs);
    }
    match abs.parent().and_then(Path::parent) {
        Some(r) => Ok(r.to_path_buf()),
        None => fail(2, &format!("{} is not in a checkout's scripts folder", abs.display())),
    }
}

/// One line of why, on standard error.
pub fn say(why: &str) {
    let_it_end();
    let _ = writeln!(std::io::stderr(), "{}: {why}", program());
}

/// The error line, and the status to leave with.
pub fn fail<T>(status: i32, why: &str) -> R<T> {
    say(why);
    Err(Exit(status))
}

/// A line of progress on standard error.
pub fn note(line: &str) {
    let_it_end();
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// Text on standard output, written at once so it lands in order with what
/// the commands print. A reader that is gone ends the program by SIGPIPE,
/// after the cleanup.
pub fn out(text: &str) -> R {
    let_it_end();
    let mut o = std::io::stdout().lock();
    match o.write_all(text.as_bytes()).and_then(|()| o.flush()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe && !ignored_at_start(Signal::SIGPIPE) => die_by(Signal::SIGPIPE),
        Err(e) => fail(1, &format!("cannot write to standard output: {e}")),
    }
}

/// A line on standard output.
pub fn line(text: &str) -> R {
    out(&format!("{text}\n"))
}

/// An environment variable; unset and empty are both "".
pub fn var(k: &str) -> String {
    std::env::var(k).unwrap_or_default()
}

pub fn var_or(k: &str, default: &str) -> String {
    match var(k) {
        v if v.is_empty() => default.to_string(),
        v => v,
    }
}

/// A variable the program cannot run without: status 1 and which one.
pub fn need(k: &str) -> R<String> {
    match var(k) {
        v if v.is_empty() => fail(1, &format!("{k} is not set")),
        v => Ok(v),
    }
}

/// Into the folder, for this program and the commands it runs (PWD is how
/// they learn the path it was reached by).
pub fn chdir(dir: &Path) -> R {
    if let Err(e) = std::env::set_current_dir(dir) {
        return fail(1, &format!("cannot enter {}: {e}", dir.display()));
    }
    std::env::set_var("PWD", dir);
    Ok(())
}

/// Whether a command of this name is on PATH (or, with a slash, is there).
pub fn on_path(name: &str) -> bool {
    use nix::unistd::{access, AccessFlags};
    let runnable = |p: &Path| p.is_file() && access(p, AccessFlags::X_OK).is_ok();
    if name.contains('/') {
        return runnable(Path::new(name));
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|d| runnable(&d.join(name))))
}

/// The signals `watch_signals` blocked for its thread to wait on.
static WATCHED: std::sync::OnceLock<SigSet> = std::sync::OnceLock::new();

/// A command to run. The standard library starts it with SIGPIPE at its
/// default and this thread's signal mask: the signals this program blocks
/// to wait on are let through again, and a SIGPIPE that was ignored when
/// this program started is handed on ignored.
pub fn cmd<S: AsRef<OsStr>>(program: S) -> Command {
    let mut c = Command::new(program);
    let pipe_ignored = ignored_at_start(Signal::SIGPIPE);
    // SAFETY: sigprocmask(2) and signal(2) alone between fork and exec.
    unsafe {
        c.pre_exec(move || {
            if let Some(watched) = WATCHED.get() {
                watched.thread_unblock().map_err(std::io::Error::from)?;
            }
            if pipe_ignored {
                signal::signal(Signal::SIGPIPE, SigHandler::SigIgn).map_err(std::io::Error::from)?;
            }
            Ok(())
        });
    }
    c
}

/// The status a command ended with: its own, or 128+N for a signal.
pub fn code(s: std::process::ExitStatus) -> i32 {
    s.code().or_else(|| s.signal().map(|n| 128 + n)).unwrap_or(1)
}

/// Why a command could not be started, said, and the status for it: 127
/// when there is no such command, 126 when it cannot be run.
fn not_started(c: &Command, e: &std::io::Error) -> i32 {
    say(&format!("cannot run {}: {e}", c.get_program().to_string_lossy()));
    if e.kind() == std::io::ErrorKind::NotFound {
        127
    } else {
        126
    }
}

/// Runs the command and waits: its status.
pub fn status(c: &mut Command) -> i32 {
    match c.status() {
        Ok(s) => code(s),
        Err(e) => not_started(c, &e),
    }
}

/// Runs the command; one that fails ends the program with its status (the
/// command has said why).
pub fn check(c: &mut Command) -> R {
    match status(c) {
        0 => Ok(()),
        s => Err(Exit(s)),
    }
}

/// Runs the command with its standard output kept: its status and the
/// bytes.
pub fn stdout_bytes(c: &mut Command) -> (i32, Vec<u8>) {
    match c.stdout(Stdio::piped()).spawn().and_then(|ch| ch.wait_with_output()) {
        Ok(o) => (code(o.status), o.stdout),
        Err(e) => (not_started(c, &e), Vec::new()),
    }
}

/// Runs the command with its standard output kept: its status and the
/// text, without the newlines that end it.
pub fn stdout(c: &mut Command) -> (i32, String) {
    let (s, b) = stdout_bytes(c);
    (s, String::from_utf8_lossy(&b).trim_end_matches('\n').to_string())
}

/// Runs the command with `input` on its standard input and its standard
/// output kept.
pub fn stdout_given(c: &mut Command, input: &[u8]) -> (i32, Vec<u8>) {
    let mut child = match c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn() {
        Ok(ch) => ch,
        Err(e) => return (not_started(c, &e), Vec::new()),
    };
    let mut stdin = child.stdin.take();
    let fed = std::thread::scope(|s| {
        // written beside the read: a command that prints as it reads would
        // otherwise fill one pipe while this waits on the other
        s.spawn(|| {
            if let Some(mut w) = stdin.take() {
                let _ = w.write_all(input);
            }
        });
        child.wait_with_output()
    });
    match fed {
        Ok(o) => (code(o.status), o.stdout),
        Err(_) => (1, Vec::new()),
    }
}

// ---------------------------------------------------------------- cleanup

#[derive(Default)]
struct Cleanup {
    paths: Vec<PathBuf>,
    tied: Vec<nix::unistd::Pid>,
    hooks: Vec<fn()>,
    ended: bool,
}

static CLEANUP: Mutex<Cleanup> = Mutex::new(Cleanup { paths: Vec::new(), tied: Vec::new(), hooks: Vec::new(), ended: false });

/// The list, held. The thread that ends the process by a signal takes it
/// and never gives it back, so nothing is registered (and no file that
/// `secret_file` guards is made) once the cleanup has run.
fn held() -> MutexGuard<'static, Cleanup> {
    CLEANUP.lock().unwrap_or_else(|e| e.into_inner())
}

/// A file or folder that goes when the program ends.
pub fn remove_at_exit(p: &Path) {
    held().paths.push(p.to_path_buf());
}

/// A new folder under TMPDIR that goes when the program ends.
pub fn temp_dir(prefix: &str) -> R<PathBuf> {
    let mut list = held();
    match tempfile::Builder::new().prefix(prefix).tempdir() {
        Ok(d) => {
            let p = d.keep();
            list.paths.push(p.clone());
            Ok(p)
        }
        Err(e) => fail(1, &format!("cannot make a temporary folder: {e}")),
    }
}

/// A new empty file under TMPDIR that goes when the program ends.
pub fn temp_file(prefix: &str) -> R<PathBuf> {
    let mut list = held();
    match tempfile::Builder::new().prefix(prefix).tempfile().and_then(|f| f.keep().map_err(|e| e.error)) {
        Ok((_, p)) => {
            list.paths.push(p.clone());
            Ok(p)
        }
        Err(e) => fail(1, &format!("cannot make a temporary file: {e}")),
    }
}

/// A file only this user can read, with `data` in it, that goes when the
/// program ends. It is on the list before it exists.
pub fn secret_file(p: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut list = held();
    list.paths.push(p.to_path_buf());
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p)?;
    f.write_all(data)
}

/// Something of the program's own to do as it ends, before the files go.
/// It must register nothing here itself.
pub fn at_exit(hook: fn()) {
    held().hooks.push(hook);
}

/// Starts a command that must not outlive the program (one a thread runs
/// beside the main work): it is sent TERM when the program ends. None when
/// the program is already ending, or the command cannot be started (said).
pub fn spawn_tied(c: &mut Command) -> Option<std::process::Child> {
    let mut list = held();
    if list.ended {
        return None;
    }
    match c.spawn() {
        Ok(child) => {
            list.tied.push(nix::unistd::Pid::from_raw(child.id() as i32));
            Some(child)
        }
        Err(e) => {
            not_started(c, &e);
            None
        }
    }
}

/// A tied command has been waited for: there is nothing left to stop.
pub fn untie(pid: u32) {
    held().tied.retain(|p| p.as_raw() != pid as i32);
}

fn clean(list: &mut Cleanup) {
    for hook in list.hooks.drain(..) {
        hook();
    }
    list.ended = true;
    for pid in list.tied.drain(..) {
        let _ = signal::kill(pid, Signal::SIGTERM);
    }
    for p in list.paths.drain(..).rev() {
        let gone = match std::fs::symlink_metadata(&p) {
            Err(_) => Ok(()),
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p),
            Ok(_) => std::fs::remove_file(&p),
        };
        if let Err(e) = gone {
            say(&format!("could not remove {}: {e}", p.display()));
        }
    }
}

/// Everything registered goes. main calls this as the program ends.
pub fn cleanup() {
    clean(&mut held());
}

/// The thread that is ending the program by a signal.
static ENDING: OnceLock<std::thread::ThreadId> = OnceLock::new();

/// Once a signal is ending the program, the other threads say nothing
/// more: the commands the cleanup stops would each be reported as a failure
/// of the work. They wait here for the end instead.
fn let_it_end() {
    if ENDING.get().is_some_and(|ending| *ending != std::thread::current().id()) {
        loop {
            std::thread::park();
        }
    }
}

/// The cleanup, then the signal's default action: how the program ends on
/// a signal.
pub fn die_by(sig: Signal) -> ! {
    let _ = ENDING.set(std::thread::current().id());
    let mut list = held();
    clean(&mut list);
    let mut one = SigSet::empty();
    one.add(sig);
    // SAFETY: back to the default action, which ends the process.
    let _ = unsafe { signal::signal(sig, SigHandler::SigDfl) };
    let _ = one.thread_unblock();
    let _ = signal::raise(sig);
    std::process::exit(128 + sig as i32)
}

/// The signals that were ignored when the program started, a bit each.
static IGNORED_AT_START: AtomicU64 = AtomicU64::new(0);

/// Notes which signals arrived ignored. main.rs runs this before Rust's
/// own start-up, which sets SIGPIPE to ignored whatever it was.
pub fn record_ignored_at_start() {
    let mut m = 0u64;
    for s in 1..64 {
        // SAFETY: sigaction(2) with no new action only reads the current one.
        let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(s, std::ptr::null(), &mut old) } == 0 && old.sa_sigaction == libc::SIG_IGN {
            m |= 1 << s;
        }
    }
    IGNORED_AT_START.store(m, Ordering::SeqCst);
}

pub fn ignored_at_start(sig: Signal) -> bool {
    IGNORED_AT_START.load(Ordering::SeqCst) & (1 << sig as i32) != 0
}

/// The signals a program with something to clean up ends by after cleaning
/// up.
pub const SIGNALS: [Signal; 8] = [
    Signal::SIGHUP,
    Signal::SIGINT,
    Signal::SIGPIPE,
    Signal::SIGALRM,
    Signal::SIGTERM,
    Signal::SIGUSR1,
    Signal::SIGUSR2,
    Signal::SIGVTALRM,
];

/// From here on, one of SIGNALS runs the cleanup and then ends the
/// process. Called once, before any other thread exists: the signals are
/// blocked in every thread and waited for by one of their own.
pub fn watch_signals() {
    let mut set = SigSet::empty();
    for s in SIGNALS {
        if !ignored_at_start(s) {
            set.add(s);
        }
    }
    if set.thread_block().is_err() {
        return;
    }
    let _ = WATCHED.set(set);
    if set.contains(Signal::SIGPIPE) {
        // Rust's start-up ignores SIGPIPE, and an ignored signal is never
        // waited for; a write to a closed pipe still fails with EPIPE while
        // it is blocked.
        // SAFETY: the default action, for a signal no thread lets through.
        let _ = unsafe { signal::signal(Signal::SIGPIPE, SigHandler::SigDfl) };
    }
    std::thread::spawn(move || loop {
        if let Ok(sig) = set.wait() {
            die_by(sig);
        }
    });
}
