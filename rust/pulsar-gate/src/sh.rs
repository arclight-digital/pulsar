//! What the bash originals (root-check.sh, check.sh, builder-check.sh) lean
//! on: running a command as bash does (127 and "command not found" for one
//! that isn't there, 126 for one that can't run), $(...) with its trailing
//! newlines gone, a here-string's trailing newline, pipelines with pipefail,
//! and set -e: a command that fails outside a test ends the script with its
//! status, after the EXIT trap.
//!
//! Signals, as a non-interactive bash takes them (bash 5.3, checked by
//! sending each to a script):
//!
//! - HUP, INT, PIPE, ALRM, TERM, USR1, USR2 and VTALRM end the script: the
//!   EXIT trap runs, then bash dies of the signal. TERM and the others do it
//!   at once, even while a command runs (bash stops waiting for it; the
//!   command goes on, unless the signal reached it too).
//! - SIGINT while bash waits for a command it ran: it waits on, and ends
//!   only if that command died of SIGINT too; a command that ended any other
//!   way lets the script go on. For $(...) it waits for the substitution,
//!   then ends. With no command running it ends at once.
//! - A signal that was ignored when bash started stays ignored: a trap
//!   can't catch it, and every command bash runs inherits the ignore.
//!
//! catch_fatal() records the signals here (never one ignored at the start).
//! A wait looks at them as it goes, and the next step ends the script
//! (Stop::Signal): the clean-up runs, and the program dies of the signal.
//! Rust's runtime ignores SIGPIPE before main() runs, so main.rs notes how
//! every signal came from .init_array, before that.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::time::Duration;

/// A signal that ends the script at once (any but SIGINT)
static PENDING: AtomicI32 = AtomicI32::new(0);
/// A SIGINT not yet settled by the command it came during
static INT: AtomicBool = AtomicBool::new(false);
/// The clean-up is running: its commands are waited for to their end
static IN_TRAP: AtomicBool = AtomicBool::new(false);

/// The signals bash's EXIT trap runs for (those that don't dump core).
pub const FATAL: [libc::c_int; 8] = [
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGPIPE,
    libc::SIGALRM,
    libc::SIGTERM,
    libc::SIGUSR1,
    libc::SIGUSR2,
    libc::SIGVTALRM,
];

extern "C" fn record(sig: libc::c_int) {
    if sig == libc::SIGINT {
        INT.store(true, Ordering::SeqCst);
    } else {
        PENDING.store(sig, Ordering::SeqCst);
    }
}

/// How a bash original ends early.
#[derive(Debug, PartialEq)]
pub enum Stop {
    /// exit N (or set -e on a failure)
    Exit(i32),
    /// killed by a signal, after the EXIT trap
    Signal(i32),
}

pub type Sh<T> = Result<T, Stop>;

/// The signals that were ignored when this program started, one bit each
/// (bit 0: noted at all).
static ENTRY_IGNORED: AtomicU64 = AtomicU64::new(0);

/// Note which signals arrived ignored. main.rs calls this from .init_array,
/// before Rust's runtime start sets SIGPIPE to ignored, so the dispositions
/// are still the ones this program was given. Only async-signal-safe calls.
pub fn record_entry_dispositions() {
    let mut m: u64 = 1;
    for s in 1..64 {
        // SAFETY: sigaction(2) reading the current disposition only
        let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(s, std::ptr::null(), &mut old) } == 0 && old.sa_sigaction == libc::SIG_IGN {
            m |= 1 << s;
        }
    }
    ENTRY_IGNORED.store(m, Ordering::SeqCst);
}

/// Whether `sig` was ignored when this program started. Without the note
/// (the library run some other way), the disposition now, except SIGPIPE,
/// which Rust's runtime has ignored by then whatever it was.
pub fn ignored_at_entry(sig: libc::c_int) -> bool {
    if !(1..64).contains(&sig) {
        return false;
    }
    let m = ENTRY_IGNORED.load(Ordering::SeqCst);
    if m & 1 != 0 {
        return m & (1 << sig) != 0;
    }
    if sig == libc::SIGPIPE {
        return false;
    }
    // SAFETY: sigaction(2) reading the current disposition only
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    }
}

/// A command starts with SIGPIPE ignored when this program started with it
/// ignored, as bash passes the ignore on (std's spawn resets SIGPIPE to the
/// default first); otherwise with it at the default.
pub fn pass_on_ignores(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    if ignored_at_entry(libc::SIGPIPE) {
        // SAFETY: signal(2) only, between fork and exec
        unsafe {
            c.pre_exec(|| {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                Ok(())
            });
        }
    }
}

/// Record the signals bash's EXIT trap runs for, except one ignored when
/// the program started: that stays ignored, here and in every command run.
pub fn catch_fatal() {
    for sig in FATAL {
        if ignored_at_entry(sig) {
            continue;
        }
        // SAFETY: a handler that only stores to atomics
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = record as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut sa.sa_mask);
            // no SA_RESTART: a signal cuts a wait short
            sa.sa_flags = 0;
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

/// A signal that ends the script at once, if one came.
fn now() -> Option<i32> {
    match PENDING.load(Ordering::SeqCst) {
        0 => None,
        s => Some(s),
    }
}

/// A recorded signal ends the script here.
pub fn check() -> Sh<()> {
    if let Some(s) = now() {
        return Err(Stop::Signal(s));
    }
    if INT.load(Ordering::SeqCst) {
        return Err(Stop::Signal(libc::SIGINT));
    }
    Ok(())
}

/// Whether a signal is ending the script (outside the EXIT trap): a wait
/// has stopped early, and what it was reading is left behind.
pub fn ending() -> bool {
    now().is_some() && !IN_TRAP.load(Ordering::SeqCst)
}

/// The EXIT trap starts: what it runs is waited for to its end.
pub fn trap() {
    IN_TRAP.store(true, Ordering::SeqCst);
}

/// The end of a bash original: its status, or death by the signal.
pub fn end(r: Sh<i32>) -> i32 {
    crate::flush();
    match r {
        Ok(n) | Err(Stop::Exit(n)) => n,
        Err(Stop::Signal(s)) => {
            // SAFETY: back to the default, then raised at ourselves
            unsafe {
                libc::signal(s, libc::SIG_DFL);
                libc::raise(s);
            }
            128 + s
        }
    }
}

/// echo to stdout
pub fn echo(s: &str) {
    crate::say_out(s);
}

/// echo >&2
pub fn warn(s: &str) {
    crate::say_err(s);
}

/// set -e: a failed status ends the script with it.
pub fn e(code: i32) -> Sh<i32> {
    check()?;
    if code != 0 {
        return Err(Stop::Exit(code));
    }
    Ok(0)
}

/// Where a command's input and output go.
#[derive(Clone, Copy, PartialEq)]
pub enum Io {
    Inherit,
    Null,
    Piped,
    /// >&2
    Stderr,
}

fn stdio(io: Io) -> Stdio {
    match io {
        Io::Inherit => Stdio::inherit(),
        Io::Null => Stdio::null(),
        Io::Piped => Stdio::piped(),
        Io::Stderr => {
            use std::os::fd::AsFd;
            match std::io::stderr().as_fd().try_clone_to_owned() {
                Ok(f) => Stdio::from(f),
                Err(_) => Stdio::inherit(),
            }
        }
    }
}

/// A command as bash starts it, or the status and message bash gives for
/// one it can't start (the message goes to stderr here).
pub fn spawn<S: AsRef<OsStr>>(argv: &[S], c: &mut Command, name: &str) -> Result<Child, i32> {
    crate::flush();
    pass_on_ignores(c);
    match c.spawn() {
        Ok(ch) => Ok(ch),
        Err(e) => {
            let cmd = argv[0].as_ref().to_string_lossy();
            let (code, why) = match e.raw_os_error() {
                Some(libc::ENOENT) if !cmd.contains('/') => (127, "command not found".to_string()),
                Some(libc::ENOENT) => (127, "No such file or directory".to_string()),
                Some(libc::EACCES) => (126, "Permission denied".to_string()),
                Some(n) => (126, crate::py::strerror(n)),
                None => (126, e.to_string()),
            };
            crate::say_err(&format!("{name}: {cmd}: {why}"));
            Err(code)
        }
    }
}

pub fn status_of(st: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0))
}

/// For a thread that writes a command's input (what bash's `printf ... |`
/// did in a subshell of its own): a SIGPIPE from that write is the
/// thread's alone, never a signal to the script. It stays blocked here and
/// goes with the thread; the write just fails.
pub fn own_sigpipe() {
    // SAFETY: changes this thread's signal mask only
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
}

/// A pause of a few milliseconds that a signal cuts short.
fn nap() {
    let ts = libc::timespec { tv_sec: 0, tv_nsec: 5_000_000 };
    // SAFETY: nanosleep with a valid timespec and no remainder wanted
    unsafe {
        libc::nanosleep(&ts, std::ptr::null_mut());
    }
}

/// Wait as bash waits for a command it runs (`subst` for a $(...)): to its
/// end, unless a signal ends the script first (then its status reads as
/// death by that signal, and the caller's check() stops). A SIGINT that
/// came during it ends the script after it only when it died of SIGINT
/// too, or was a $(...).
fn wait_as(child: &mut Child, subst: bool) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    let st = loop {
        if !IN_TRAP.load(Ordering::SeqCst) {
            if let Some(s) = now() {
                return 128 + s;
            }
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => nap(),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return 127,
        }
    };
    if !subst && st.signal() != Some(libc::SIGINT) {
        INT.store(false, Ordering::SeqCst);
    }
    status_of(st)
}

/// Wait for a child as bash waits for a foreground command.
pub fn wait(child: &mut Child) -> i32 {
    wait_as(child, false)
}

/// Wait for the command of a $(...).
pub fn wait_subst(child: &mut Child) -> i32 {
    wait_as(child, true)
}

/// Work done in-process where bash ran a command (reading the script's
/// stdin for `$(cat)`): on a thread, waited for as that command would be.
/// None when a signal ends the script first.
pub fn wait_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, subst: bool) -> Option<T> {
    let h = std::thread::spawn(f);
    while !h.is_finished() {
        if ending() {
            return None;
        }
        nap();
    }
    if !subst {
        INT.store(false, Ordering::SeqCst);
    }
    h.join().ok()
}

pub fn strings<S: AsRef<str>>(argv: &[S]) -> Vec<String> {
    argv.iter().map(|s| s.as_ref().to_string()).collect()
}

/// A command run with these stdout and stderr; its status. Input is the
/// script's own unless `input` is given (a here-string or here-doc).
pub fn run_io<S: AsRef<OsStr>>(name: &str, argv: &[S], input: Option<&[u8]>, out: Io, err: Io, env: &[(&str, &str)]) -> (i32, Vec<u8>) {
    let argv: Vec<OsString> = argv.iter().map(|a| a.as_ref().to_os_string()).collect();
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]);
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdout(stdio(out)).stderr(stdio(err));
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = match spawn(&argv, &mut c, name) {
        Ok(ch) => ch,
        Err(code) => return (code, Vec::new()),
    };
    let writer = input.map(|i| {
        let mut w = child.stdin.take().expect("piped");
        let data = i.to_vec();
        std::thread::spawn(move || {
            own_sigpipe();
            let _ = w.write_all(&data);
        })
    });
    let reader = if out == Io::Piped {
        let mut r = child.stdout.take().expect("piped");
        Some(std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            b
        }))
    } else {
        None
    };
    // output read back is a $(...)
    let code = wait_as(&mut child, out == Io::Piped);
    if ending() {
        // the script ends; the command may still be writing
        return (code, Vec::new());
    }
    if let Some(w) = writer {
        let _ = w.join();
    }
    let got = reader.map(|h| h.join().unwrap_or_default()).unwrap_or_default();
    (code, got)
}

/// Read a child's output on a thread (so a signal can end the wait).
fn reader(r: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut r = r;
        let mut b = Vec::new();
        let _ = r.read_to_end(&mut b);
        b
    })
}

/// The output a reader got, unless a signal ends the script.
fn collect(h: Option<std::thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    if ending() {
        return Vec::new();
    }
    h.map(|h| h.join().unwrap_or_default()).unwrap_or_default()
}

/// cmd (stdout and stderr the script's)
pub fn run<S: AsRef<OsStr>>(name: &str, argv: &[S]) -> i32 {
    run_io(name, argv, None, Io::Inherit, Io::Inherit, &[]).0
}

/// $(cmd): its status and its output less trailing newlines.
pub fn capture<S: AsRef<OsStr>>(name: &str, argv: &[S], err: Io) -> (i32, String) {
    let (code, out) = run_io(name, argv, None, Io::Piped, err, &[]);
    (code, chomp(&out))
}

/// $(cmd 2>&1), with `</dev/null` when `null_in`: its status and its
/// output and errors together, in the order written.
pub fn capture_both(name: &str, argv: &[String], null_in: bool) -> (i32, Vec<u8>) {
    let (r, w) = match std::io::pipe() {
        Ok(p) => p,
        Err(_) => return (126, Vec::new()),
    };
    let w2 = w.try_clone().ok();
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]).stdout(w);
    if null_in {
        c.stdin(Stdio::null());
    }
    if let Some(w2) = w2 {
        c.stderr(w2);
    }
    let spawned = spawn(argv, &mut c, name);
    // our copies of the write end go, so the read ends with the child
    drop(c);
    let mut child = match spawned {
        Ok(ch) => ch,
        Err(code) => return (code, Vec::new()),
    };
    let h = reader(r);
    let code = wait_subst(&mut child);
    (code, collect(Some(h)))
}

/// $(...)'s text: trailing newlines removed.
pub fn chomp(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b);
    s.trim_end_matches('\n').to_string()
}

/// <<<"$x": the text and a newline.
pub fn here(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.push(b'\n');
    b
}

/// `a | b` under pipefail: b's input is a's output; the status is the last
/// one that failed, or 0. b's output goes where `out` says.
pub fn pipe<S: AsRef<str>, T: AsRef<str>>(name: &str, a: &[S], b: &[T], out: Io, a_err: Io) -> (i32, Vec<u8>) {
    let a = strings(a);
    let b = strings(b);
    let mut ca = Command::new(&a[0]);
    ca.args(&a[1..]).stdout(Stdio::piped()).stderr(stdio(a_err));
    let mut ka = match spawn(&a, &mut ca, name) {
        Ok(k) => Some(k),
        Err(_) => None,
    };
    let mut cb = Command::new(&b[0]);
    cb.args(&b[1..]).stdout(stdio(out));
    match ka.as_mut().and_then(|k| k.stdout.take()) {
        Some(o) => {
            cb.stdin(Stdio::from(o));
        }
        None => {
            cb.stdin(Stdio::null());
        }
    }
    let kb = spawn(&b, &mut cb, name);
    let mut h = None;
    let sb = match kb {
        Ok(mut k) => {
            if out == Io::Piped {
                h = k.stdout.take().map(reader);
            }
            wait(&mut k)
        }
        Err(code) => code,
    };
    let sa = match ka.as_mut() {
        Some(k) if !ending() => wait(k),
        Some(_) => 128 + now().unwrap_or(0),
        None => 127,
    };
    let got = collect(h);
    (if sb != 0 { sb } else { sa }, got)
}

/// `command -v name` for a program: an executable file on PATH (or the
/// path itself when it has a slash).
pub fn command_v(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let exec = |p: &std::path::Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if name.contains('/') {
        return exec(std::path::Path::new(name));
    }
    std::env::var("PATH").unwrap_or_default().split(':').any(|d| {
        let d = if d.is_empty() { "." } else { d };
        exec(&std::path::Path::new(d).join(name))
    })
}

/// coreutils dirname: "." for a name with no slash, "/" for the root.
pub fn dirname(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.starts_with('/') { "/".into() } else { ".".into() };
    }
    match t.rfind('/') {
        None => ".".into(),
        Some(i) => {
            let d = t[..i].trim_end_matches('/');
            if d.is_empty() {
                "/".into()
            } else {
                d.to_string()
            }
        }
    }
}

/// [ -x path ]
pub fn executable(p: &str) -> bool {
    let c = std::ffi::CString::new(p).unwrap_or_default();
    // SAFETY: access() reads the path it is given
    unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 }
}

/// sleep N: the command, as the script runs it (a recorded signal waits
/// for it to end).
pub fn sleep(name: &str, secs: &str) {
    run(name, &["sleep", secs]);
}

/// A pause between looks at something, where no command is involved.
pub fn pause(secs: f64) {
    std::thread::sleep(Duration::from_secs_f64(secs));
}

/// The lines of a text as `while read` reads them: none for empty text.
pub fn lines(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split('\n').collect()
}

/// tail -n N of text: its last N lines, byte for byte (a last line with no
/// newline counts, and stays without one).
pub fn tail(s: &[u8], n: usize) -> Vec<u8> {
    let mut ls: Vec<&[u8]> = s.split_inclusive(|&c| c == b'\n').collect();
    if ls.len() > n {
        ls.drain(..ls.len() - n);
    }
    ls.concat()
}

/// Write bytes to stdout or stderr as they are.
pub fn put(to_err: bool, b: &[u8]) {
    crate::flush();
    if to_err {
        let _ = std::io::stderr().write_all(b);
    } else {
        let mut o = std::io::stdout().lock();
        let _ = o.write_all(b);
        let _ = o.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tails_and_lines() {
        assert_eq!(tail(b"a\nb\nc\n", 2), b"b\nc\n");
        assert_eq!(tail(b"a\nb", 5), b"a\nb");
        // invalid UTF-8 passes through as tail passes it
        assert_eq!(tail(b"x\nbad \xff\xfe bytes\n", 1), b"bad \xff\xfe bytes\n");
        assert_eq!(lines(""), Vec::<&str>::new());
        assert_eq!(lines("4\n7"), ["4", "7"]);
        assert_eq!(chomp(b"x\n\n"), "x");
        assert_eq!(here("x"), b"x\n");
    }
}
