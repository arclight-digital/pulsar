//! The commands the install runs, and the stop signals.
//!
//! A command is started from the run's own environment (Host::env, PATH
//! included): a name is looked up in that PATH by trying each entry with
//! execve (the first error that isn't "not there" is the one reported), so
//! a stand-in with no #! line fails with "Exec format error" where execvp
//! would hand it to /bin/sh; only fds 0-2 are passed on; SIGPIPE and SIGXFSZ
//! are back at their defaults; the signal mask this process started with is
//! kept.
//!
//! SIGTERM and SIGHUP (from stop_on_signals on) and SIGINT (from the start,
//! unless it was ignored then) are noted by their handler and acted on at
//! the next point the run looks: before and after each command, and every
//! 20 ms while one runs. Once the run is failing (hold_signals), all three
//! are ignored, and the clean-up's commands inherit that.

use std::ffi::{CString, OsStr};
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::{Fail, Host};

/// A command as a shell would take it, for the log.
pub fn shell_line(cmd: &[String]) -> String {
    shlex::try_join(cmd.iter().map(String::as_str)).unwrap_or_else(|_| cmd.join(" "))
}

/// A command's output as text: what isn't UTF-8 shown as U+FFFD, a return
/// (bootc's progress lines end in one) read as a line break.
fn text(bytes: &[u8]) -> String {
    newlines(&String::from_utf8_lossy(bytes))
}

fn newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// The last `n` characters of `s`.
fn last_chars(s: &str, n: usize) -> &str {
    match s.char_indices().rev().nth(n.saturating_sub(1)) {
        Some((at, _)) if n > 0 => &s[at..],
        _ => s,
    }
}

// --- signals ------------------------------------------------------------------------

/// The first stop signal not acted on yet (0: none).
static PENDING: AtomicI32 = AtomicI32::new(0);
/// hold_signals() has run: nothing stops the run any more.
static HELD: AtomicBool = AtomicBool::new(false);
/// The signal mask this process started with, given to each child.
static START_MASK: std::sync::OnceLock<libc::sigset_t> = std::sync::OnceLock::new();

extern "C" fn on_signal(sig: libc::c_int) {
    let _ = PENDING.compare_exchange(0, sig, SeqCst, SeqCst);
}

fn set_handler(sig: libc::c_int, handler: libc::sighandler_t) {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handler;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(sig, &sa, std::ptr::null_mut());
    }
}

fn handler() -> libc::sighandler_t {
    on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t
}

/// At start: the signal mask to give children, and Ctrl-C noted for the
/// run to act on, unless SIGINT was ignored at start (it stays ignored
/// then).
pub fn at_start() {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        if libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut set) == 0 {
            let _ = START_MASK.set(set);
        }
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old) == 0 && old.sa_sigaction != libc::SIG_IGN {
            set_handler(libc::SIGINT, handler());
        }
    }
}

/// SIGTERM or SIGHUP (the session ending) stops the run from here on.
pub fn stop_on_signals() {
    HELD.store(false, SeqCst);
    set_handler(libc::SIGTERM, handler());
    set_handler(libc::SIGHUP, handler());
}

/// The clean-up runs to its end: a second signal can't cut it short.
pub fn hold_signals() {
    HELD.store(true, SeqCst);
    for s in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        set_handler(s, libc::SIG_IGN);
    }
}

/// A signal that has come: "stopped by SIGTERM", or Interrupt for SIGINT.
pub fn check() -> Result<(), Fail> {
    if HELD.load(SeqCst) {
        return Ok(());
    }
    match PENDING.swap(0, SeqCst) {
        0 => Ok(()),
        libc::SIGINT => Err(Fail::Interrupt),
        s => Err(Fail::stopped(s)),
    }
}

/// For tests: back to no signal pending, nothing held, every disposition
/// at its default.
pub fn reset() {
    PENDING.store(0, SeqCst);
    HELD.store(false, SeqCst);
    for s in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        set_handler(s, libc::SIG_DFL);
    }
}

/// The signal's name.
pub fn signal_name(n: i32) -> String {
    match n {
        libc::SIGHUP => "SIGHUP".into(),
        libc::SIGINT => "SIGINT".into(),
        libc::SIGTERM => "SIGTERM".into(),
        n => format!("signal {n}"),
    }
}

// --- starting a command ---------------------------------------------------------------

/// What the child is given, made before the fork: nothing is allocated
/// after it.
struct Exec {
    paths: Vec<CString>,
    _argv: Vec<CString>,
    argv_ptrs: Vec<*const libc::c_char>,
    _envp: Vec<CString>,
    envp_ptrs: Vec<*const libc::c_char>,
    mask: Option<libc::sigset_t>,
}

// only ever touched by the forked child, which has one thread
unsafe impl Send for Exec {}
unsafe impl Sync for Exec {}

impl Exec {
    fn exec(&self) -> std::io::Error {
        unsafe {
            if let Some(mask) = &self.mask {
                libc::pthread_sigmask(libc::SIG_SETMASK, mask, std::ptr::null_mut());
            }
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            libc::signal(libc::SIGXFSZ, libc::SIG_DFL);
            // close_fds=True: nothing past stderr reaches the command
            libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC);
            let mut saved = 0;
            let mut last = libc::ENOENT;
            for path in &self.paths {
                libc::execve(path.as_ptr(), self.argv_ptrs.as_ptr(), self.envp_ptrs.as_ptr());
                last = *libc::__errno_location();
                if last != libc::ENOENT && last != libc::ENOTDIR && saved == 0 {
                    saved = last;
                }
            }
            std::io::Error::from_raw_os_error(if saved != 0 { saved } else { last })
        }
    }
}

/// Where `exe` is looked for: itself when it has a slash, else each PATH
/// entry joined to it (/bin:/usr/bin without a PATH).
fn candidates(h: &Host, exe: &[u8]) -> Vec<Vec<u8>> {
    if exe.contains(&b'/') {
        return vec![exe.to_vec()];
    }
    let path = h.var("PATH").map_or_else(|| b"/bin:/usr/bin".to_vec(), |p| p.as_bytes().to_vec());
    path.split(|&b| b == b':')
        .map(|dir| {
            let mut p = dir.to_vec();
            if !p.is_empty() && !p.ends_with(b"/") {
                p.push(b'/');
            }
            p.extend_from_slice(exe);
            p
        })
        .collect()
}

/// Start `argv` with these streams.
pub fn spawn(h: &Host, argv: &[String], stdin: Stdio, stdout: Stdio, stderr: Stdio) -> Result<Child, Fail> {
    let nul = || Fail::failed(format!("a NUL byte in the command {} or its environment", shell_line(argv)));
    let to_c = |b: Vec<u8>| CString::new(b).map_err(|_| nul());
    let argv_c: Vec<CString> = argv.iter().map(|a| to_c(a.as_bytes().to_vec())).collect::<Result<_, _>>()?;
    let paths: Vec<CString> = candidates(h, argv[0].as_bytes()).into_iter().map(to_c).collect::<Result<_, _>>()?;
    let envp_c: Vec<CString> = h
        .env
        .iter()
        .map(|(k, v)| {
            let mut b = k.as_bytes().to_vec();
            b.push(b'=');
            b.extend_from_slice(v.as_bytes());
            to_c(b)
        })
        .collect::<Result<_, _>>()?;
    let mut argv_ptrs: Vec<_> = argv_c.iter().map(|c| c.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    let mut envp_ptrs: Vec<_> = envp_c.iter().map(|c| c.as_ptr()).collect();
    envp_ptrs.push(std::ptr::null());
    let exec = Exec { paths, _argv: argv_c, argv_ptrs, _envp: envp_c, envp_ptrs, mask: START_MASK.get().copied() };
    let mut cmd = Command::new(OsStr::from_bytes(argv[0].as_bytes()));
    cmd.stdin(stdin).stdout(stdout).stderr(stderr);
    unsafe {
        cmd.pre_exec(move || Err(exec.exec()));
    }
    cmd.spawn().map_err(|e| Fail::failed(format!("can't start {}: {e}", argv[0])))
}

/// The exit code, or minus the signal that ended it.
fn returncode(st: std::process::ExitStatus) -> i32 {
    st.code().unwrap_or_else(|| -st.signal().unwrap_or(0))
}

fn exited(child: &mut Child) -> Option<i32> {
    child.try_wait().ok().flatten().map(returncode)
}

/// Whether the process is still running, without reaping it (the poll()
/// the copy-progress thread makes).
fn running(pid: i32) -> bool {
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let r = libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT);
        r == 0 && info.si_pid() == 0
    }
}

const TICK: Duration = Duration::from_millis(20);

/// Wait for `done`, looking for a stop signal every TICK.
fn until(mut done: impl FnMut() -> bool) -> Result<(), Fail> {
    loop {
        check()?;
        if done() {
            return Ok(());
        }
        std::thread::sleep(TICK);
    }
}

fn wait_blocking(child: &mut Child) -> i32 {
    child.wait().map(returncode).unwrap_or(-1)
}

/// A stop that lands while a command is waited for: a stop signal kills
/// the command at once; Ctrl-C (which the command had too, from the
/// terminal) gives it 0.25 s to end first.
fn run_cut_short(child: &mut Child, why: &Fail) {
    if matches!(why, Fail::Interrupt) {
        let until = Instant::now() + Duration::from_millis(250);
        while Instant::now() < until {
            if exited(child).is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let _ = child.kill();
    wait_blocking(child);
}

/// Stop the command and wait for it: a step cut short never leaves its
/// command running under the clean-up. From here the run is failing: a
/// second signal can't cut the wait short.
pub fn ended(child: &mut Child) {
    hold_signals();
    if exited(child).is_none() {
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        let until = Instant::now() + Duration::from_secs(60);
        while Instant::now() < until {
            if exited(child).is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        wait_blocking(child);
    }
}

/// A reader thread's result, read to the end of its pipe.
fn read_all(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = r.read_to_end(&mut b);
        b
    })
}

fn os_fail(e: &std::io::Error, p: Option<&Path>) -> Fail {
    match p {
        Some(p) => Fail::failed(format!("{}: {e}", p.display())),
        None => Fail::failed(format!("can't make a pipe: {e}")),
    }
}

fn failed(cmd: &[String], code: i32, text: &str) -> Fail {
    Fail::Failed { msg: format!("{} exited {code}: {text}", cmd[0]), code: Some(code), reason: None }
}

/// The command with its output captured (stdin shared), as text; Failed
/// unless it exits 0.
pub fn run(h: &Host, cmd: &[String]) -> Result<String, Fail> {
    h.io.say(&format!("+ {}", shell_line(cmd)));
    check()?;
    let mut child = spawn(h, cmd, Stdio::inherit(), Stdio::piped(), Stdio::piped())?;
    let out = read_all(child.stdout.take().expect("piped"));
    let err = read_all(child.stderr.take().expect("piped"));
    let mut code = None;
    let waited = until(|| out.is_finished() && err.is_finished()).and_then(|()| {
        until(|| {
            code = exited(&mut child);
            code.is_some()
        })
    });
    if let Err(why) = waited {
        run_cut_short(&mut child, &why);
        return Err(why);
    }
    let code = code.unwrap_or(-1);
    let stdout = text(&out.join().unwrap_or_default());
    let stderr = text(&err.join().unwrap_or_default());
    check()?;
    if code != 0 {
        let shown = if stderr.is_empty() { &stdout } else { &stderr };
        return Err(failed(cmd, code, last_chars(shown.trim(), 500)));
    }
    Ok(stdout)
}

/// The command with all three streams shared: its exit code, not looked
/// at here.
pub fn call(h: &Host, cmd: &[String]) -> Result<i32, Fail> {
    check()?;
    let mut child = spawn(h, cmd, Stdio::inherit(), Stdio::inherit(), Stdio::inherit())?;
    let mut code = None;
    let waited = until(|| {
        code = exited(&mut child);
        code.is_some()
    });
    if let Err(why) = waited {
        run_cut_short(&mut child, &why);
        return Err(why);
    }
    Ok(code.unwrap_or(-1))
}

/// A command started, with the test's hook for a signal that lands while it starts.
fn start(h: &Host, cmd: &[String], stdout: Stdio, stderr: Stdio) -> Result<Child, Fail> {
    let child = spawn(h, cmd, Stdio::inherit(), stdout, stderr)?;
    if let Some(f) = h.after_spawn {
        f();
    }
    Ok(child)
}

/// A pipe read line by line as it comes: 8 KiB reads, each decoded as
/// UTF-8 (strictly, or with what isn't shown as U+FFFD), \r\n and \r read
/// as \n.
struct Lines {
    fd: OwnedFd,
    strict: bool,
    /// bytes of a character the last read ended inside
    raw: Vec<u8>,
    /// decoded text not yet given out as a line
    text: String,
    /// the last read ended with \r: \n may follow
    cr: bool,
    eof: bool,
}

impl Lines {
    fn new(fd: OwnedFd, strict: bool) -> Lines {
        Lines { fd, strict, raw: Vec::new(), text: String::new(), cr: false, eof: false }
    }

    /// What came, as text: a character the read ended inside is kept back
    /// until the rest of it comes.
    fn decode(&mut self, chunk: &[u8]) -> Result<String, Fail> {
        let mut b = std::mem::take(&mut self.raw);
        b.extend_from_slice(chunk);
        if self.strict {
            return match std::str::from_utf8(&b) {
                Ok(s) => Ok(s.to_string()),
                Err(e) if e.error_len().is_none() && !self.eof => {
                    let at = e.valid_up_to();
                    self.raw = b[at..].to_vec();
                    Ok(String::from_utf8_lossy(&b[..at]).into_owned())
                }
                Err(_) => Err(Fail::failed("the command printed bytes that are not UTF-8")),
            };
        }
        let mut out = String::new();
        let mut rest = &b[..];
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    break;
                }
                Err(e) => {
                    let at = e.valid_up_to();
                    out.push_str(std::str::from_utf8(&rest[..at]).unwrap_or_default());
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{FFFD}');
                            rest = &rest[at + n..];
                        }
                        None if self.eof => {
                            out.push('\u{FFFD}');
                            break;
                        }
                        None => {
                            self.raw = rest[at..].to_vec();
                            break;
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn take(&mut self, decoded: String) {
        let mut s = String::new();
        if self.cr {
            s.push('\r');
            self.cr = false;
        }
        s.push_str(&decoded);
        if !self.eof && s.ends_with('\r') {
            s.pop();
            self.cr = true;
        }
        self.text.push_str(&newlines(&s));
    }

    /// The next line (with its \n), None at the end. A stop signal while it
    /// waits is returned.
    fn next(&mut self) -> Result<Option<String>, Fail> {
        loop {
            if let Some(i) = self.text.find('\n') {
                let line: String = self.text.drain(..=i).collect();
                return Ok(Some(line));
            }
            if self.eof {
                if self.text.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(std::mem::take(&mut self.text)));
            }
            check()?;
            let mut pfd = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let r = unsafe { libc::poll(&mut pfd, 1, TICK.as_millis() as i32) };
            if r <= 0 {
                continue;
            }
            let mut buf = [0u8; 8192];
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                self.eof = true;
            } else if n == 0 {
                self.eof = true;
            }
            let chunk = if n > 0 { &buf[..n as usize] } else { &[][..] };
            let decoded = self.decode(chunk)?;
            self.take(decoded);
        }
    }
}

/// A line kept for a failure's message: the last 8.
fn keep(tail: &mut Vec<String>, line: &str) {
    tail.push(line.to_string());
    if tail.len() > 8 {
        tail.remove(0);
    }
}

fn tail_failed(cmd: &[String], code: i32, tail: &[String]) -> Fail {
    failed(cmd, code, last_chars(&tail.join(" | "), 500))
}

/// For a command that logs as it works (the disk tool): each
/// line of its stderr is passed on as {"log": ...} the moment it is
/// printed, so a slow step shows which part of it is slow. Returns its
/// stdout.
pub fn run_logged(h: &Host, cmd: &[String]) -> Result<String, Fail> {
    h.io.say(&format!("+ {}", shell_line(cmd)));
    let mut child = start(h, cmd, Stdio::piped(), Stdio::piped())?;
    let out_pipe = child.stdout.take().expect("piped");
    let err_pipe: OwnedFd = child.stderr.take().expect("piped").into();
    let result = (|| -> Result<(String, i32), Fail> {
        check()?;
        let reader = read_all(out_pipe);
        let mut tail = Vec::new();
        let mut lines = Lines::new(err_pipe, false);
        while let Some(line) = lines.next()? {
            let line = line.trim_end();
            if !line.is_empty() {
                h.io.emit(&[("log", json!(line))]);
                check()?;
                keep(&mut tail, line);
            }
        }
        until(|| reader.is_finished())?;
        let mut code = None;
        until(|| {
            code = exited(&mut child);
            code.is_some()
        })?;
        let code = code.unwrap_or(-1);
        if code != 0 {
            return Err(tail_failed(cmd, code, &tail));
        }
        Ok((text(&reader.join().unwrap_or_default()), code))
    })();
    match result {
        Ok((out, _)) => Ok(out),
        Err(e @ Fail::Failed { code: Some(_), .. }) => Err(e),
        Err(e) => {
            ended(&mut child);
            Err(e)
        }
    }
}

const UNITS: [(&str, f64); 5] = [("B", 1.0), ("KB", 1e3), ("MB", 1e6), ("GB", 1e9), ("TB", 1e12)];

/// The size bootc announces it will copy: "layers needed: 201 (7.8 GB)".
/// None for any other line, and for a size that isn't a number: it only
/// scales the progress bar.
pub fn payload_bytes(line: &str) -> Option<f64> {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    // bootc puts a no-break space (U+00A0) between number and unit
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"layers needed: \d+ \(([0-9.]+)[\s\x1c-\x1f\u{00a0}]*([KMGT]?B)\)").expect("pattern")
    });
    let m = re.captures(line)?;
    let n: f64 = m[1].parse().ok()?;
    let unit = UNITS.iter().find(|(u, _)| *u == &m[2]).map_or(1.0, |(_, v)| *v);
    let v = (n * unit).round_ties_even();
    v.is_finite().then_some(v)
}

/// How far the copy has got: what has landed on the new root since it
/// started, over what bootc said it needs. The installed root measured
/// 1.02x the announced size, so this tracks; it stays under 1 until bootc
/// itself says it is done.
pub fn copied_fraction(used: f64, base: f64, expected: Option<f64>) -> f64 {
    match expected {
        Some(e) if e != 0.0 && used > base => (0.99f64).min((used - base) / e),
        _ => 0.0,
    }
}

fn used(watch: &Path) -> std::io::Result<f64> {
    let c = CString::new(watch.as_os_str().as_bytes()).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((st.f_blocks as f64 - st.f_bfree as f64) * st.f_frsize as f64)
    }
}

/// The command, with each line it prints passed on as a {"log": ...}
/// event. watch, a
/// mounted path: while it runs, how much of the announced copy has landed
/// there, as {"progress": 0..1}.
pub fn run_stream(h: &Host, cmd: &[String], watch: Option<&Path>, expected_bytes: Option<f64>) -> Result<(), Fail> {
    h.io.say(&format!("+ {}", shell_line(cmd)));
    // stdout and stderr, one pipe
    let (r, w) = {
        let mut fds = [0; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(os_fail(&std::io::Error::last_os_error(), None));
        }
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    };
    let w2 = w.try_clone().map_err(|e| os_fail(&e, None))?;
    let mut child = start(h, cmd, Stdio::from(w), Stdio::from(w2))?;
    let expected = Arc::new(Mutex::new(expected_bytes));
    let done = Arc::new(AtomicBool::new(false));
    let result = (|| -> Result<i32, Fail> {
        check()?;
        if let Some(watch) = watch {
            let base = used(watch).map_err(|e| os_fail(&e, Some(watch)))?;
            let (watch, expected, done, pid) = (watch.to_path_buf(), expected.clone(), done.clone(), child.id() as i32);
            let io = h.io.clone();
            std::thread::spawn(move || {
                let mut last = -1.0f64;
                while running(pid) && !done.load(SeqCst) {
                    let Ok(u) = used(&watch) else { return };
                    let f = copied_fraction(u, base, *expected.lock().unwrap_or_else(|e| e.into_inner()));
                    if f - last >= 0.005 && !done.load(SeqCst) {
                        // to three places
                        io.emit(&[("progress", json!(format!("{f:.3}").parse::<f64>().unwrap_or(f)))]);
                        last = f;
                    }
                    for _ in 0..50 {
                        if done.load(SeqCst) {
                            return;
                        }
                        std::thread::sleep(TICK);
                    }
                }
            });
        }
        let mut tail = Vec::new();
        let mut lines = Lines::new(r, true);
        while let Some(line) = lines.next()? {
            let line = line.trim_end();
            if !line.is_empty() {
                h.io.emit(&[("log", json!(line))]);
                check()?;
                // the larger of what bootc announces (compressed, from some
                // sources: 3.3 GB for an 8 GB install) and what the ISO
                // measured
                if let Some(announced) = payload_bytes(line) {
                    if announced != 0.0 {
                        let mut e = expected.lock().unwrap_or_else(|e| e.into_inner());
                        *e = Some(announced.max(e.unwrap_or(0.0)));
                    }
                }
                keep(&mut tail, line);
            }
        }
        let mut code = None;
        until(|| {
            code = exited(&mut child);
            code.is_some()
        })?;
        let code = code.unwrap_or(-1);
        if code != 0 {
            return Err(tail_failed(cmd, code, &tail));
        }
        Ok(code)
    })();
    done.store(true, SeqCst);
    match result {
        Ok(_) => Ok(()),
        Err(e @ Fail::Failed { code: Some(_), .. }) => Err(e),
        Err(e) => {
            ended(&mut child);
            Err(e)
        }
    }
}

/// Run `cmd`, passing each stdout/stderr line to `on_line` as it arrives,
/// returning the process exit code (rather than turning non-zero into a fatal
/// install error). Stop signals still interrupt cleanly.
pub fn run_progress(h: &Host, cmd: &[String], mut on_line: impl FnMut(&str)) -> Result<i32, Fail> {
    h.io.say(&format!("+ {}", shell_line(cmd)));
    let (r, w) = {
        let mut fds = [0; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(os_fail(&std::io::Error::last_os_error(), None));
        }
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    };
    let w2 = w.try_clone().map_err(|e| os_fail(&e, None))?;
    let mut child = start(h, cmd, Stdio::from(w), Stdio::from(w2))?;
    let result = (|| -> Result<i32, Fail> {
        check()?;
        let mut lines = Lines::new(r, true);
        while let Some(line) = lines.next()? {
            let line = line.trim_end();
            if !line.is_empty() {
                on_line(line);
                check()?;
            }
        }
        let mut code = None;
        until(|| {
            code = exited(&mut child);
            code.is_some()
        })?;
        Ok(code.unwrap_or(-1))
    })();
    match result {
        Ok(code) => Ok(code),
        Err(e) => {
            ended(&mut child);
            Err(e)
        }
    }
}
