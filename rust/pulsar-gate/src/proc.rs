//! Commands, through std::process: started, waited for, their output read.
//! A command that can't start, or one that must pass and doesn't, is an
//! error line ("<subcommand>: <command>: <why>").
//!
//! Signals: catch() installs a handler that only records the signal. Every
//! wait here looks at it: the command being waited for is killed, and the
//! caller gets Fail::Signal, runs its clean-up, and the program dies of the
//! signal (lib.rs finish()).

use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use crate::{Fail, R};

static PENDING: AtomicI32 = AtomicI32::new(0);

extern "C" fn record(sig: libc::c_int) {
    PENDING.store(sig, Ordering::SeqCst);
}

/// Record `sig` instead of dying of it. A signal that was ignored when the
/// program started (as under nohup) stays ignored.
pub fn catch(sig: libc::c_int) {
    // SAFETY: sigaction reading the disposition, then setting a handler
    // that only stores to an atomic
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN {
            return;
        }
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = record as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = libc::SA_RESTART;
        libc::sigaction(sig, &sa, std::ptr::null_mut());
    }
}

/// A recorded signal ends the subcommand here.
pub fn check() -> R<()> {
    match PENDING.load(Ordering::SeqCst) {
        0 => Ok(()),
        s => Err(Fail::Signal(s)),
    }
}

/// A pause, cut short by a recorded signal.
pub fn sleep(secs: f64) -> R<()> {
    let end = std::time::Instant::now() + Duration::from_secs_f64(secs);
    loop {
        check()?;
        let now = std::time::Instant::now();
        if now >= end {
            return Ok(());
        }
        std::thread::sleep((end - now).min(Duration::from_millis(50)));
    }
}

/// A command's status: its exit status, or 128 plus the signal it died of.
pub fn status(st: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0))
}

/// A command line on one line, for a message.
pub fn shown<S: AsRef<str>>(argv: &[S]) -> String {
    argv.iter().map(|a| a.as_ref().escape_debug().to_string()).collect::<Vec<_>>().join(" ")
}

/// The error for a command that had to pass and gave `code`.
pub fn failed<S: AsRef<str>>(prog: &str, argv: &[S], code: i32) -> Fail {
    Fail::Msg(format!("{prog}: {}: exit status {code}", shown(argv)))
}

pub fn command<S: AsRef<str>>(argv: &[S]) -> Command {
    let mut c = Command::new(argv[0].as_ref());
    c.args(argv[1..].iter().map(|a| a.as_ref()));
    c
}

/// Start it, or the error for a command that can't start.
pub fn spawn(prog: &str, c: &mut Command) -> R<Child> {
    crate::flush();
    c.spawn().map_err(|e| Fail::Msg(format!("{prog}: {}: {e}", c.get_program().to_string_lossy())))
}

/// Wait for it; a recorded signal kills it first and is the error.
pub fn wait(prog: &str, child: &mut Child) -> R<i32> {
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Ok(status(st)),
            Ok(None) => {}
            Err(e) => return Err(Fail::Msg(format!("{prog}: waiting for a command: {e}"))),
        }
        if let Err(f) = check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(f);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn reader(r: Option<impl Read + Send + 'static>) -> Option<std::thread::JoinHandle<Vec<u8>>> {
    r.map(|mut r| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            b
        })
    })
}

/// What a finished command gave: its status, and what it wrote where the
/// caller asked for a pipe.
pub struct Done {
    pub code: i32,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

/// Run `c` as the caller set it up, with `input` on its stdin when given.
pub fn output(prog: &str, c: &mut Command, input: Option<&[u8]>) -> R<Done> {
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = spawn(prog, c)?;
    let writer = input.and_then(|i| {
        let mut w = child.stdin.take()?;
        let data = i.to_vec();
        // a command that stops reading early is no error of ours
        Some(std::thread::spawn(move || {
            let _ = w.write_all(&data);
        }))
    });
    let o = reader(child.stdout.take());
    let e = reader(child.stderr.take());
    let code = wait(prog, &mut child)?;
    if let Some(w) = writer {
        let _ = w.join();
    }
    Ok(Done {
        code,
        out: o.map(|h| h.join().unwrap_or_default()).unwrap_or_default(),
        err: e.map(|h| h.join().unwrap_or_default()).unwrap_or_default(),
    })
}

fn text(b: Vec<u8>) -> String {
    String::from_utf8_lossy(&b).into_owned()
}

/// What a finished command gave, as text.
pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// The command's status, output and errors.
pub fn capture_any<S: AsRef<str>>(prog: &str, argv: &[S]) -> R<Out> {
    let mut c = command(argv);
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let d = output(prog, &mut c, None)?;
    Ok(Out { code: d.code, stdout: text(d.out), stderr: text(d.err) })
}

/// The output of a command that must pass (its errors go where ours do).
pub fn capture<S: AsRef<str>>(prog: &str, argv: &[S]) -> R<String> {
    let mut c = command(argv);
    c.stdout(Stdio::piped());
    let d = output(prog, &mut c, None)?;
    if d.code != 0 {
        return Err(failed(prog, argv, d.code));
    }
    Ok(text(d.out))
}

/// The command's status, and its output and errors together in the order
/// written.
pub fn merged<S: AsRef<str>>(prog: &str, argv: &[S]) -> R<(i32, Vec<u8>)> {
    let (r, w) = std::io::pipe().map_err(|e| Fail::Msg(format!("{prog}: a pipe: {e}")))?;
    let w2 = w.try_clone().map_err(|e| Fail::Msg(format!("{prog}: a pipe: {e}")))?;
    let mut c = command(argv);
    c.stdout(w).stderr(w2);
    let spawned = spawn(prog, &mut c);
    // our copies of the write end go, so the read ends with the command
    drop(c);
    let mut child = spawned?;
    let h = reader(Some(r));
    let code = wait(prog, &mut child)?;
    Ok((code, h.map(|h| h.join().unwrap_or_default()).unwrap_or_default()))
}

/// `a | b`, b's output thrown away: b's status when it failed, else a's.
pub fn pipe<S: AsRef<str>, T: AsRef<str>>(prog: &str, a: &[S], b: &[T]) -> R<i32> {
    let mut ca = command(a);
    ca.stdout(Stdio::piped());
    let mut ka = spawn(prog, &mut ca)?;
    let mut cb = command(b);
    cb.stdout(Stdio::null());
    if let Some(o) = ka.stdout.take() {
        cb.stdin(Stdio::from(o));
    }
    let kb = spawn(prog, &mut cb);
    // b's end of the pipe is its own now; ours goes, so a sees it close
    drop(cb);
    let sb = match kb {
        Ok(mut k) => wait(prog, &mut k),
        Err(f) => Err(f),
    };
    let sa = wait(prog, &mut ka);
    let (sa, sb) = (sa?, sb?);
    Ok(if sb != 0 { sb } else { sa })
}

/// Where a command's stdout goes.
#[derive(Clone, Copy, PartialEq)]
pub enum Sink {
    Inherit,
    Null,
    /// our stderr
    Stderr,
}

fn stdio(s: Sink) -> Stdio {
    use std::os::fd::AsFd;
    match s {
        Sink::Inherit => Stdio::inherit(),
        Sink::Null => Stdio::null(),
        Sink::Stderr => match std::io::stderr().as_fd().try_clone_to_owned() {
            Ok(f) => Stdio::from(f),
            Err(_) => Stdio::inherit(),
        },
    }
}

/// The command's status, its stdout going to `out`.
pub fn call_to<S: AsRef<str>>(prog: &str, argv: &[S], out: Sink) -> R<i32> {
    let mut c = command(argv);
    c.stdout(stdio(out));
    Ok(output(prog, &mut c, None)?.code)
}

/// The command's status.
pub fn call<S: AsRef<str>>(prog: &str, argv: &[S]) -> R<i32> {
    call_to(prog, argv, Sink::Inherit)
}

/// A command that must pass, its stdout going to `out`.
pub fn run<S: AsRef<str>>(prog: &str, argv: &[S], out: Sink) -> R<()> {
    let code = call_to(prog, argv, out)?;
    if code != 0 {
        return Err(failed(prog, argv, code));
    }
    Ok(())
}

/// A command in a clean-up: silent, and whatever happens is ignored.
pub fn quiet<S: AsRef<str>>(argv: &[S]) {
    let mut c = command(argv);
    c.stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(mut child) = c.spawn() {
        let _ = child.wait();
    }
}

/// Whether `name` is a program on PATH (or, with a slash, at that path).
pub fn on_path(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let exec = |p: &std::path::Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if name.contains('/') {
        return exec(std::path::Path::new(name));
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|d| exec(&d.join(name)))
}

/// Whether `p` is a file this user may run.
pub fn executable(p: &str) -> bool {
    on_path(&if p.contains('/') { p.to_string() } else { format!("./{p}") })
}

/// A new 0700 folder under `dir`, its name `prefix` and eight random
/// characters (the tempfile crate makes it). It stays until the caller
/// removes it: these hold a gpg home, signing keys and a VM's disk, and
/// the callers' clean-ups (and --keep) decide when they go.
pub fn mkdtemp(prog: &str, prefix: &str, dir: &str) -> R<String> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .prefix(prefix)
        .rand_bytes(8)
        // tempfile's default is the umask's; these are the user's alone
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(dir)
        .map(|d| d.keep().to_string_lossy().into_owned())
        .map_err(|e| Fail::Msg(format!("{prog}: a temporary folder in {dir}: {e}")))
}

/// `n` random bytes from the kernel (the getrandom crate asks it), in hex.
/// These are secrets (signd's master token): no bytes is an error.
pub fn token_hex(prog: &str, n: usize) -> R<String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| Fail::Msg(format!("{prog}: no random bytes from the kernel: {e}")))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn mkdtemp_makes_a_new_0700_folder_each_time_named_as_asked() {
        let base = std::env::temp_dir().join(format!("pulsar-gate-mkdtemp.{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let dir = base.to_str().unwrap();
        let a = mkdtemp("t", "work.", dir).unwrap();
        let b = mkdtemp("t", "work.", dir).unwrap();
        assert_ne!(a, b);
        for p in [&a, &b] {
            let name = p.strip_prefix(&format!("{dir}/work.")).unwrap_or_else(|| panic!("{p}"));
            assert!(name.len() == 8 && name.chars().all(|c| c.is_ascii_alphanumeric()), "{name}");
            let m = std::fs::metadata(p).unwrap();
            assert!(m.is_dir());
            assert_eq!(m.permissions().mode() & 0o7777, 0o700, "{p}");
        }
        // it is the caller's to remove: still there, and writable
        std::fs::write(format!("{a}/f"), "x").unwrap();
        // a folder that isn't there is an error that names it
        let gone = format!("{dir}/none");
        match mkdtemp("t", "work.", &gone) {
            Err(Fail::Msg(m)) => assert!(m.starts_with(&format!("t: a temporary folder in {gone}: ")), "{m}"),
            other => panic!("{other:?}"),
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn token_hex_is_that_many_random_bytes_in_hex() {
        let a = token_hex("t", 32).unwrap();
        let b = token_hex("t", 32).unwrap();
        assert_eq!((a.len(), b.len()), (64, 64));
        assert!(a.chars().chain(b.chars()).all(|c| matches!(c, '0'..='9' | 'a'..='f')), "{a} {b}");
        assert_ne!(a, b);
        // all zeroes would be a buffer nothing filled
        assert_ne!(a, "0".repeat(64));
        assert_eq!(token_hex("t", 0).unwrap(), "");
    }
}
