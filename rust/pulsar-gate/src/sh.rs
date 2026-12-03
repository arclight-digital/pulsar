//! What the bash originals (root-check.sh, check.sh, builder-check.sh) lean
//! on: running a command as bash does (127 and "command not found" for one
//! that isn't there, 126 for one that can't run), $(...) with its trailing
//! newlines gone, a here-string's trailing newline, pipelines with pipefail,
//! and set -e: a command that fails outside a test ends the script with its
//! status, after the EXIT trap.
//!
//! Signals: bash runs its EXIT trap when SIGINT, SIGTERM or SIGHUP end it,
//! once the command it is waiting for has ended. catch_fatal() records them
//! here; each wait goes on until its command ends, and the next step then
//! ends the script (Stop::Signal), the clean-up runs, and the program dies
//! of the signal.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

static PENDING: AtomicI32 = AtomicI32::new(0);

extern "C" fn record(sig: libc::c_int) {
    PENDING.store(sig, Ordering::SeqCst);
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

/// Record SIGINT, SIGTERM and SIGHUP; SIGPIPE back to its default.
pub fn catch_fatal() {
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = record as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut sa.sa_mask);
            sa.sa_flags = libc::SA_RESTART;
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
    crate::proc::default_sigpipe();
}

/// A recorded signal ends the script here.
pub fn check() -> Sh<()> {
    match PENDING.load(Ordering::SeqCst) {
        0 => Ok(()),
        s => Err(Stop::Signal(s)),
    }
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
pub fn spawn(argv: &[String], c: &mut Command, name: &str) -> Result<Child, i32> {
    crate::flush();
    match c.spawn() {
        Ok(ch) => Ok(ch),
        Err(e) => {
            let cmd = &argv[0];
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

/// Wait for a child as bash waits for a foreground command: to its end.
pub fn wait(child: &mut Child) -> i32 {
    loop {
        match child.wait() {
            Ok(st) => return status_of(st),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return 127,
        }
    }
}

pub fn strings<S: AsRef<str>>(argv: &[S]) -> Vec<String> {
    argv.iter().map(|s| s.as_ref().to_string()).collect()
}

/// A command run with these stdout and stderr; its status. Input is the
/// script's own unless `input` is given (a here-string or here-doc).
pub fn run_io<S: AsRef<str>>(name: &str, argv: &[S], input: Option<&[u8]>, out: Io, err: Io, env: &[(&str, &str)]) -> (i32, Vec<u8>) {
    let argv = strings(argv);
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
    let code = wait(&mut child);
    if let Some(w) = writer {
        let _ = w.join();
    }
    let got = reader.map(|h| h.join().unwrap_or_default()).unwrap_or_default();
    (code, got)
}

/// cmd (stdout and stderr the script's)
pub fn run<S: AsRef<str>>(name: &str, argv: &[S]) -> i32 {
    run_io(name, argv, None, Io::Inherit, Io::Inherit, &[]).0
}

/// $(cmd): its status and its output less trailing newlines.
pub fn capture<S: AsRef<str>>(name: &str, argv: &[S], err: Io) -> (i32, String) {
    let (code, out) = run_io(name, argv, None, Io::Piped, err, &[]);
    (code, chomp(&out))
}

/// $(cmd 2>&1), with `</dev/null` when `null_in`: its status and its
/// output and errors together, in the order written.
pub fn capture_both(name: &str, argv: &[String], null_in: bool) -> (i32, Vec<u8>) {
    let (mut r, w) = match std::io::pipe() {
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
    let mut out = Vec::new();
    let _ = r.read_to_end(&mut out);
    (wait(&mut child), out)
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
    let mut got = Vec::new();
    let sb = match kb {
        Ok(mut k) => {
            if out == Io::Piped {
                if let Some(mut r) = k.stdout.take() {
                    let _ = r.read_to_end(&mut got);
                }
            }
            wait(&mut k)
        }
        Err(code) => code,
    };
    let sa = match ka.as_mut() {
        Some(k) => wait(k),
        None => 127,
    };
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

/// tail -n N of text (as `tail -n N <<<"$x"` prints it, each line ended).
pub fn tail(s: &[u8], n: usize) -> Vec<u8> {
    let text = String::from_utf8_lossy(s);
    let mut ls: Vec<&str> = text.split_inclusive('\n').collect();
    if ls.len() > n {
        ls.drain(..ls.len() - n);
    }
    ls.concat().into_bytes()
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
        assert_eq!(lines(""), Vec::<&str>::new());
        assert_eq!(lines("4\n7"), ["4", "7"]);
        assert_eq!(chomp(b"x\n\n"), "x");
        assert_eq!(here("x"), b"x\n");
    }
}
