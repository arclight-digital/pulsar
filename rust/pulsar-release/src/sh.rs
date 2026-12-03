//! What the five scripts leaned on bash for: `$0`, `exit`, `set -e`, echo
//! and printf to the two streams, running a command (found on PATH as bash
//! finds it, with bash's words when it is not there), `$(...)`, a pipeline
//! under pipefail, `export`, `cd`, `command -v`, an EXIT trap, and a
//! background `( ... ) &`.
//!
//! The EXIT trap behaves as bash's does around signals: it runs on every
//! signal bash runs it on (TRAP_SIGNALS) and then the signal ends the
//! process; a signal ignored when the program started stays ignored; SIGINT
//! while a foreground command runs waits for that command; and once a
//! signal is ending the process, no other thread writes or starts anything
//! more.
//!
//! Every function that could end the script returns `R`: `Err(Exit(n))` is
//! `exit n`, carried up to main, which runs the EXIT trap and exits with it.

use std::ffi::{CString, OsStr, OsString};
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicPtr, AtomicU64, Ordering};
use std::sync::OnceLock;

/// `exit n`, on its way to main.
#[derive(Debug, PartialEq, Eq)]
pub struct Exit(pub i32);
pub type R<T = ()> = Result<T, Exit>;

static ARGV0: OnceLock<String> = OnceLock::new();

/// `$0`: the path the script was run by, as given.
pub fn argv0() -> &'static str {
    ARGV0.get().map(String::as_str).unwrap_or("pulsar-release")
}

pub fn set_argv0(s: &str) {
    let _ = ARGV0.set(s.to_string());
}

/// `${0##*/}`.
pub fn argv0_base() -> &'static str {
    let a = argv0();
    a.rsplit('/').next().unwrap_or(a)
}

/// The message bash prints for an error at a line of the original:
/// `$0: line N: what`.
pub fn bash_msg(line: u32, what: &str) -> String {
    format!("{}: line {}: {}\n", argv0(), line, what)
}

/// `${VAR:?msg}` failing: bash's message, and exit 1.
pub fn param_unset(line: u32, name: &str, msg: &str) -> Exit {
    let m = if msg.is_empty() { "parameter null or not set" } else { msg };
    let _ = err(&bash_msg(line, &format!("{name}: {m}")));
    Exit(1)
}

pub fn strerror(e: i32) -> String {
    // SAFETY: strerror returns a static, NUL-terminated string.
    unsafe { std::ffi::CStr::from_ptr(libc::strerror(e)) }.to_string_lossy().into_owned()
}

/// One write of the script's own (an echo or printf, or bash's message about
/// a command). Once another thread is ending the process by a signal, this
/// one writes nothing more: bash would have died before reaching it. A
/// closed pipe is SIGPIPE, as it was for bash: with an EXIT trap the signal
/// is blocked (see install_exit_trap_signals), so it shows up here as EPIPE
/// and ends the process by way of the trap.
fn write_fd(fd: i32, mut b: &[u8]) -> Result<(), i32> {
    stop_if_dying();
    while !b.is_empty() {
        // SAFETY: a plain write(2) of a live buffer.
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
            if e == libc::EINTR {
                continue;
            }
            if e == libc::EPIPE && TRAPS_ON.load(Ordering::SeqCst) && !ignored_at_entry(libc::SIGPIPE) {
                die_by(libc::SIGPIPE);
            }
            return Err(e);
        }
        b = &b[n as usize..];
    }
    Ok(())
}

/// echo or printf to standard output. Unbuffered, as bash's builtins are, so
/// it lands in order with what the commands it runs print. A write that
/// fails is the builtin failing: bash's message and status 1. (A closed pipe
/// is SIGPIPE, default here as in bash: the process ends on it.)
pub fn out(s: &str) -> R {
    out_bytes(s.as_bytes())
}

pub fn out_bytes(b: &[u8]) -> R {
    write_fd(1, b).map_err(|e| {
        let _ = write_fd(2, format!("{}: echo: write error: {}\n", argv0(), strerror(e)).as_bytes());
        Exit(1)
    })
}

/// A builtin's write to standard output at a line of the original
/// (`printf ...` at line 58): bash's message names the line and the builtin
/// when the write fails.
pub fn out_at(line: u32, builtin: &str, b: &[u8]) -> R {
    write_fd(1, b).map_err(|e| {
        let _ = write_fd(2, bash_msg(line, &format!("{builtin}: write error: {}", strerror(e))).as_bytes());
        Exit(1)
    })
}

/// echo ... >&2.
pub fn err(s: &str) -> R {
    write_fd(2, s.as_bytes()).map_err(|_| Exit(1))
}

/// `echo "$s"`.
pub fn echo(s: &str) -> R {
    out(&format!("{s}\n"))
}

/// `echo "$s" >&2`.
pub fn eecho(s: &str) -> R {
    err(&format!("{s}\n"))
}

/// `${VAR:-}`: unset and empty alike are "".
pub fn var(k: &str) -> String {
    std::env::var_os(k).map(|v| v.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `${VAR:-default}`.
pub fn var_or(k: &str, default: &str) -> String {
    let v = var(k);
    if v.is_empty() {
        default.to_string()
    } else {
        v
    }
}

/// `export K=V`: in this process's environment, so every command after it
/// inherits it.
pub fn export(k: &str, v: &str) {
    // SAFETY: called from the main thread before any thread of this program
    // reads the environment concurrently (the signal thread never does).
    unsafe { std::env::set_var(k, v) };
}

/// `cd dir`, with PWD and OLDPWD as bash leaves them.
pub fn cd(dir: &Path) -> R {
    if let Err(e) = std::env::set_current_dir(dir) {
        let _ = err(&format!(
            "{}: cd: {}: {}\n",
            argv0(),
            dir.display(),
            strerror(e.raw_os_error().unwrap_or(libc::EIO))
        ));
        return Err(Exit(1));
    }
    let old = var("PWD");
    if !old.is_empty() {
        export("OLDPWD", &old);
    }
    export("PWD", &dir.to_string_lossy());
    Ok(())
}

/// access(2) with X_OK, as bash checks a candidate on PATH.
fn executable(p: &Path) -> bool {
    let Ok(c) = CString::new(p.as_os_str().as_bytes()) else { return false };
    // SAFETY: a valid C string.
    let x = unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0;
    x && std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

/// Where bash would find `name`: itself when it has a slash, else the first
/// executable file of that name in a PATH entry (an empty entry is the
/// current folder).
pub fn which(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return Some(PathBuf::from(name));
    }
    if name.is_empty() {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    for d in path.as_bytes().split(|&b| b == b':') {
        let dir = if d.is_empty() { Path::new(".") } else { Path::new(OsStr::from_bytes(d)) };
        let p = dir.join(name);
        if executable(&p) {
            return Some(p);
        }
    }
    None
}

/// `command -v name >/dev/null`.
pub fn command_v(name: &str) -> bool {
    which(name).is_some_and(|p| !name.contains('/') || p.exists())
}

/// Where a stream of a command goes.
#[derive(Clone)]
pub enum Io {
    Inherit,
    Null,
    /// `> path`
    File(PathBuf),
    /// `2>&1`: wherever standard output goes
    ToStdout,
}

/// One command, as a line of the script runs it.
pub struct Cmd {
    argv: Vec<OsString>,
    line: u32,
    stdout: Io,
    stderr: Io,
    stdin: Option<Vec<u8>>,
    stdin_null: bool,
    cwd: Option<PathBuf>,
    env: Vec<(OsString, Option<OsString>)>,
    /// `<(...)`: this fd becomes the child's fd 63, named /dev/fd/63
    fd63: Option<OwnedFd>,
    /// standard output to this fd (the writing side of a `<(...)`)
    stdout_fd: Option<OwnedFd>,
    /// output_err(): standard error is what is captured
    capture_err: bool,
    /// `a | b`'s b, started here: standard input from this fd
    stdin_fd: Option<OwnedFd>,
    /// part of a `( ... ) &`: SIGINT and SIGQUIT ignored, as bash starts a
    /// background job with job control off
    background: bool,
}

/// How a command ended: bash's `$?`.
pub type Status = i32;

fn status_of(s: std::process::ExitStatus) -> Status {
    match (s.code(), s.signal()) {
        (Some(c), _) => c,
        (None, Some(sig)) => 128 + sig,
        _ => 1,
    }
}

impl Cmd {
    /// `line` is the line of the original that runs it: bash's messages name
    /// it.
    pub fn new<S: AsRef<OsStr>>(prog: S, line: u32) -> Cmd {
        Cmd {
            argv: vec![prog.as_ref().to_os_string()],
            line,
            stdout: Io::Inherit,
            stderr: Io::Inherit,
            stdin: None,
            stdin_null: false,
            cwd: None,
            env: Vec::new(),
            fd63: None,
            stdout_fd: None,
            capture_err: false,
            stdin_fd: None,
            background: false,
        }
    }

    /// Run as part of a `( ... ) &` (see the field).
    pub fn background(mut self) -> Cmd {
        self.background = true;
        self
    }

    pub fn arg<S: AsRef<OsStr>>(mut self, a: S) -> Cmd {
        self.argv.push(a.as_ref().to_os_string());
        self
    }

    pub fn args<I, S>(mut self, a: I) -> Cmd
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for x in a {
            self.argv.push(x.as_ref().to_os_string());
        }
        self
    }

    pub fn stdout(mut self, io: Io) -> Cmd {
        self.stdout = io;
        self
    }

    pub fn stderr(mut self, io: Io) -> Cmd {
        self.stderr = io;
        self
    }

    /// `<<<"$s"` (the caller adds the newline a here-string adds) or `< file`
    /// read whole.
    pub fn stdin_bytes(mut self, b: Vec<u8>) -> Cmd {
        self.stdin = Some(b);
        self
    }

    pub fn stdin_null(mut self) -> Cmd {
        self.stdin_null = true;
        self
    }

    pub fn cwd(mut self, d: &Path) -> Cmd {
        self.cwd = Some(d.to_path_buf());
        self
    }

    /// `K=V cmd` or `env K=V cmd`: for this command alone.
    pub fn env(mut self, k: &str, v: &str) -> Cmd {
        self.env.push((k.into(), Some(v.into())));
        self
    }

    pub fn env_remove(mut self, k: &str) -> Cmd {
        self.env.push((k.into(), None));
        self
    }

    pub fn stdin_fd(mut self, fd: OwnedFd) -> Cmd {
        self.stdin_fd = Some(fd);
        self
    }

    pub fn stdout_fd(mut self, fd: OwnedFd) -> Cmd {
        self.stdout_fd = Some(fd);
        self
    }

    pub fn fd63(mut self, fd: OwnedFd) -> Cmd {
        self.fd63 = Some(fd);
        self
    }

    /// The words, for a log line.
    pub fn words(&self) -> Vec<String> {
        self.argv.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    /// The program bash would run, or the message and status it gives when
    /// there is none to run.
    fn resolve(&self) -> Result<PathBuf, (String, Status)> {
        let name = self.argv[0].to_string_lossy().into_owned();
        if name.contains('/') {
            return Ok(PathBuf::from(&self.argv[0]));
        }
        match which(&name) {
            Some(p) => Ok(p),
            None => Err((bash_msg(self.line, &format!("{name}: command not found")), 127)),
        }
    }

    /// Where bash would have written its own complaint about this command:
    /// the command's standard error, after its redirections.
    fn complain(&self, msg: &str, stdout_pipe: Option<&mut Vec<u8>>) {
        if msg.is_empty() {
            return;
        }
        match &self.stderr {
            Io::Inherit => {
                let _ = err(msg);
            }
            Io::Null => {}
            Io::File(p) => {
                let _ = std::fs::write(p, msg);
            }
            Io::ToStdout => match (&self.stdout, stdout_pipe) {
                (_, Some(buf)) => buf.extend_from_slice(msg.as_bytes()),
                (Io::Inherit, None) => {
                    let _ = out(msg);
                }
                (Io::File(p), None) => {
                    let _ = std::fs::write(p, msg);
                }
                _ => {}
            },
        }
        // a `> file` that bash opened before it found nothing to run is
        // still created (and emptied)
        if let Io::File(p) = &self.stdout {
            if !matches!(self.stderr, Io::File(ref q) if q == p) && !matches!(self.stderr, Io::ToStdout) {
                let _ = std::fs::File::create(p);
            }
        }
    }

    fn command(&mut self, prog: &Path, capture: bool) -> std::io::Result<(Command, Option<OwnedFd>)> {
        let mut c = Command::new(prog);
        c.arg0(&self.argv[0]);
        c.args(&self.argv[1..]);
        unblock_signals_on_exec(&mut c);
        if self.background {
            // SAFETY: signal(2) between fork and exec.
            unsafe {
                c.pre_exec(|| {
                    libc::signal(libc::SIGINT, libc::SIG_IGN);
                    libc::signal(libc::SIGQUIT, libc::SIG_IGN);
                    Ok(())
                });
            }
        }
        if let Some(d) = &self.cwd {
            c.current_dir(d);
        }
        for (k, v) in &self.env {
            match v {
                Some(v) => c.env(k, v),
                None => c.env_remove(k),
            };
        }
        if self.stdin.is_some() {
            c.stdin(Stdio::piped());
        } else if let Some(f) = self.stdin_fd.take() {
            c.stdin(Stdio::from(f));
        } else if self.stdin_null {
            c.stdin(Stdio::null());
        }
        let mut read_end = None;
        let out_fd: Option<OwnedFd> = if capture {
            let (r, w) = pipe()?;
            read_end = Some(r);
            Some(w)
        } else if let Some(f) = self.stdout_fd.take() {
            Some(f)
        } else {
            match &self.stdout {
                Io::Inherit => None,
                Io::Null => Some(OwnedFd::from(std::fs::File::create("/dev/null")?)),
                Io::File(p) => Some(OwnedFd::from(redirect(p)?)),
                Io::ToStdout => None,
            }
        };
        let err_fd: Option<OwnedFd> = if self.capture_err {
            // `$(cmd 2>&1 >/dev/null)`: the pipe gets standard error alone
            let (r, w) = pipe()?;
            read_end = Some(r);
            Some(w)
        } else {
            match &self.stderr {
            Io::Inherit => None,
            Io::Null => Some(OwnedFd::from(std::fs::OpenOptions::new().write(true).open("/dev/null")?)),
            Io::File(p) => {
                if matches!(&self.stdout, Io::File(q) if q == p) {
                    out_fd.as_ref().map(|f| f.try_clone()).transpose()?
                } else {
                    Some(OwnedFd::from(redirect(p)?))
                }
            }
            Io::ToStdout => match &out_fd {
                Some(f) => Some(f.try_clone()?),
                // 2>&1 with stdout inherited: fd 1
                None => Some(dup_fd(1)?),
            },
            }
        };
        if let Some(f) = out_fd {
            c.stdout(Stdio::from(f));
        }
        if let Some(f) = err_fd {
            c.stderr(Stdio::from(f));
        }
        if let Some(raw) = self.fd63.as_ref().map(|f| f.as_raw_fd()) {
            // SAFETY: dup2 in the child before exec; the fd stays open in
            // the parent (owned by self.fd63) until the child has it.
            unsafe {
                c.pre_exec(move || {
                    if raw != 63 && libc::dup2(raw, 63) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if raw == 63 {
                        let fl = libc::fcntl(63, libc::F_GETFD);
                        libc::fcntl(63, libc::F_SETFD, fl & !libc::FD_CLOEXEC);
                    }
                    Ok(())
                });
            }
        }
        Ok((c, read_end))
    }

    fn spawn_err(&self, e: &std::io::Error, prog: &Path) -> (String, Status) {
        let code = e.raw_os_error().unwrap_or(libc::EIO);
        let what = prog.to_string_lossy();
        match code {
            libc::ENOENT => (bash_msg(self.line, &format!("{what}: No such file or directory")), 127),
            libc::EISDIR => (bash_msg(self.line, &format!("{what}: Is a directory")), 126),
            libc::EACCES => {
                if prog.is_dir() {
                    (bash_msg(self.line, &format!("{what}: Is a directory")), 126)
                } else {
                    (bash_msg(self.line, &format!("{what}: Permission denied")), 126)
                }
            }
            _ => (bash_msg(self.line, &format!("{what}: {}", strerror(code))), 126),
        }
    }

    fn start(&mut self, capture: bool) -> Result<(Child, Option<OwnedFd>), (String, Status)> {
        // bash, ending by a signal, runs no command after its EXIT trap's
        stop_if_dying();
        let prog = self.resolve()?;
        let (mut c, read_end) = match self.command(&prog, capture) {
            Ok(x) => x,
            Err(e) => {
                // a redirection that could not be opened: bash's words, on
                // the script's own standard error (the command's was never
                // set up), and nothing run
                let what = match e.raw_os_error() {
                    Some(code) => strerror(code),
                    None => e.to_string(),
                };
                let _ = err(&bash_msg(self.line, &what));
                return Err((String::new(), 1));
            }
        };
        let r = c.spawn();
        drop(c);
        // the child has its copy now
        self.fd63 = None;
        match r {
            Ok(child) => Ok((child, read_end)),
            Err(e) => Err(self.spawn_err(&e, &prog)),
        }
    }

    fn feed(&mut self, child: &mut Child) -> Option<std::thread::JoinHandle<()>> {
        let data = self.stdin.take()?;
        let mut sin = child.stdin.take()?;
        Some(std::thread::spawn(move || {
            use std::io::Write;
            let _ = sin.write_all(&data);
        }))
    }

    /// Run it and wait: its `$?`. Nothing ends the script here; `run` is the
    /// statement under `set -e`.
    pub fn status(mut self) -> Status {
        match self.start(false) {
            Ok((mut child, _)) => {
                let fg = Fg::begin();
                let w = self.feed(&mut child);
                let s = fg.wait(&mut child);
                if let Some(w) = w {
                    let _ = w.join();
                }
                fg.end();
                s
            }
            Err((msg, s)) => {
                self.complain(&msg, None);
                s
            }
        }
    }

    /// The command as a statement under `set -e`: a failure ends the script
    /// with its status.
    pub fn run(self) -> R {
        match self.status() {
            0 => Ok(()),
            s => Err(Exit(s)),
        }
    }

    /// `$(cmd)`, before the trailing newlines go: its status and every byte
    /// it printed.
    pub fn output_raw(mut self) -> (Status, Vec<u8>) {
        match self.start(true) {
            Ok((mut child, read_end)) => {
                let fg = Fg::begin();
                let w = self.feed(&mut child);
                let mut buf = Vec::new();
                if let Some(r) = read_end {
                    let mut f = std::fs::File::from(r);
                    let _ = f.read_to_end(&mut buf);
                }
                let s = fg.wait(&mut child);
                if let Some(w) = w {
                    let _ = w.join();
                }
                fg.end();
                (s, buf)
            }
            Err((msg, s)) => {
                let mut buf = Vec::new();
                self.complain(&msg, Some(&mut buf));
                (s, buf)
            }
        }
    }

    /// `x="$(cmd 2>&1 >/dev/null)"`: its status and what it printed to
    /// standard error, as bash keeps it.
    pub fn output_err(mut self) -> (Status, String) {
        self.capture_err = true;
        self.stdout = Io::Null;
        match self.start(false) {
            Ok((mut child, read_end)) => {
                let fg = Fg::begin();
                let w = self.feed(&mut child);
                let mut buf = Vec::new();
                if let Some(r) = read_end {
                    let mut f = std::fs::File::from(r);
                    let _ = f.read_to_end(&mut buf);
                }
                let s = fg.wait(&mut child);
                if let Some(w) = w {
                    let _ = w.join();
                }
                fg.end();
                (s, subst(&buf))
            }
            Err((msg, s)) => (s, subst(msg.as_bytes())),
        }
    }

    /// `cmd &`-like: started and not waited for, or the status bash gives
    /// when there is nothing to run (its message where the command's
    /// standard error goes).
    pub fn spawn(mut self) -> Result<Child, Status> {
        match self.start(false) {
            Ok((child, _)) => Ok(child),
            Err((msg, s)) => {
                self.complain(&msg, None);
                Err(s)
            }
        }
    }

    /// `cmd | while ...` read as it comes: the running command and the
    /// reading end of its standard output, or the status bash gives when
    /// there is nothing to run (its message where the command's standard
    /// error goes).
    pub fn spawn_reader(mut self) -> Result<(Child, std::fs::File), Status> {
        match self.start(true) {
            Ok((child, Some(r))) => Ok((child, std::fs::File::from(r))),
            Ok((mut child, None)) => {
                let _ = child.wait();
                Err(1)
            }
            Err((msg, s)) => {
                self.complain(&msg, None);
                Err(s)
            }
        }
    }

    /// `x="$(cmd)"`: its status, and its output as bash keeps it (NUL bytes
    /// dropped, trailing newlines removed).
    pub fn output(self) -> (Status, String) {
        let (s, b) = self.output_raw();
        (s, subst(&b))
    }
}

/// `> path`: the file opened for a command, or bash's words for why not
/// (`path: reason`).
fn redirect(p: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::create(p).map_err(|e| {
        std::io::Error::other(format!("{}: {}", p.display(), strerror(e.raw_os_error().unwrap_or(libc::EIO))))
    })
}

/// What `$(...)` makes of a command's output: NULs dropped, every trailing
/// newline removed.
pub fn subst(b: &[u8]) -> String {
    let mut v: Vec<u8> = b.iter().copied().filter(|&c| c != 0).collect();
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    String::from_utf8_lossy(&v).into_owned()
}

pub fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0i32; 2];
    // SAFETY: pipe2 fills two fds.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fresh fds this owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn dup_fd(fd: i32) -> std::io::Result<OwnedFd> {
    // SAFETY: duplicating a standard stream.
    let n = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a fresh fd this owns.
    Ok(unsafe { OwnedFd::from_raw_fd(n) })
}

/// `a | b | ...` under pipefail: the last status that is not 0, and, when
/// `capture`, what the last one printed.
pub fn pipeline(cmds: Vec<Cmd>, capture: bool) -> (Status, Vec<u8>) {
    stop_if_dying();
    let n = cmds.len();
    let fg = Fg::begin();
    let mut children: Vec<Option<Child>> = Vec::new();
    let mut statuses: Vec<Status> = vec![0; n];
    let mut prev: Option<OwnedFd> = None;
    let mut captured = Vec::new();
    let mut last_read: Option<OwnedFd> = None;
    for (i, mut c) in cmds.into_iter().enumerate() {
        let last = i + 1 == n;
        let prog = match c.resolve() {
            Ok(p) => p,
            Err((msg, s)) => {
                c.complain(&msg, None);
                statuses[i] = s;
                children.push(None);
                prev = None;
                continue;
            }
        };
        let built = c.command(&prog, last && capture);
        let (mut cmd, read_end) = match built {
            Ok(x) => x,
            Err(_) => {
                statuses[i] = 1;
                children.push(None);
                prev = None;
                continue;
            }
        };
        match prev.take() {
            Some(fd) => {
                cmd.stdin(Stdio::from(fd));
            }
            None if i > 0 => {
                cmd.stdin(Stdio::null());
            }
            None => {}
        }
        let mut next_read = None;
        if !last {
            match pipe() {
                Ok((r, w)) => {
                    // 2>&1 inside a pipeline joins the pipe
                    if matches!(c.stderr, Io::ToStdout) {
                        if let Ok(w2) = w.try_clone() {
                            cmd.stderr(Stdio::from(w2));
                        }
                    }
                    cmd.stdout(Stdio::from(w));
                    next_read = Some(r);
                }
                Err(_) => {}
            }
        }
        let r = cmd.spawn();
        drop(cmd);
        match r {
            Ok(child) => children.push(Some(child)),
            Err(e) => {
                let (msg, s) = c.spawn_err(&e, &prog);
                c.complain(&msg, None);
                statuses[i] = s;
                children.push(None);
            }
        }
        prev = next_read;
        if last {
            last_read = read_end;
        }
    }
    if let Some(r) = last_read {
        let mut f = std::fs::File::from(r);
        let _ = f.read_to_end(&mut captured);
    }
    for (i, c) in children.iter_mut().enumerate() {
        if let Some(c) = c {
            statuses[i] = fg.wait(c);
        }
    }
    fg.end();
    let s = statuses.iter().rev().copied().find(|&s| s != 0).unwrap_or(0);
    (s, captured)
}

// ---------------------------------------------------------------------------
// The EXIT trap, and the signals that end a script by way of it.
// ---------------------------------------------------------------------------

/// The signals after which bash runs an EXIT trap and then dies of the
/// signal (exit 128+N): bash 5.3's terminating signals, less those that dump
/// core. PROF, STKFLT, IO and PWR end bash without running the trap, and are
/// left at their defaults here too.
pub const TRAP_SIGNALS: [libc::c_int; 8] = [
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGPIPE,
    libc::SIGALRM,
    libc::SIGTERM,
    libc::SIGUSR1,
    libc::SIGUSR2,
    libc::SIGVTALRM,
];

/// The signals that were ignored when this program started, one bit each
/// (bit 0: recorded at all).
static ENTRY_IGNORED: AtomicU64 = AtomicU64::new(0);

/// Note which signals arrived ignored. main.rs calls this from .init_array,
/// before Rust's runtime start sets SIGPIPE to ignored, so the dispositions
/// are still the ones this program was given. Only async-signal-safe calls.
pub fn record_entry_dispositions() {
    let mut m: u64 = 1;
    for s in 1..64 {
        // SAFETY: sigaction(2) reading the current disposition only.
        let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(s, std::ptr::null(), &mut old) } == 0 && old.sa_sigaction == libc::SIG_IGN {
            m |= 1 << s;
        }
    }
    ENTRY_IGNORED.store(m, Ordering::SeqCst);
}

/// Whether `sig` was ignored when this program started. bash leaves such a
/// signal ignored, for itself and every command it runs: a trap cannot
/// change it.
pub fn ignored_at_entry(sig: libc::c_int) -> bool {
    (1..64).contains(&sig) && ENTRY_IGNORED.load(Ordering::SeqCst) & (1 << sig) != 0
}

static TRAP_DIR: AtomicPtr<libc::c_char> = AtomicPtr::new(std::ptr::null_mut());
static TRAP_FILE: AtomicPtr<libc::c_char> = AtomicPtr::new(std::ptr::null_mut());
static TRAP_KILL: AtomicI32 = AtomicI32::new(0);
/// install_exit_trap_signals ran: the trap signals are blocked and waited
/// for by a thread of their own.
static TRAPS_ON: AtomicBool = AtomicBool::new(false);
/// Who is ending the process: 0 nobody yet, EXITING the script's own exit
/// (its EXIT trap running at the end), else the thread id of the thread
/// ending it by a signal. Exactly one of them runs the EXIT trap.
static DYING: AtomicI64 = AtomicI64::new(0);
const EXITING: i64 = -1;

fn store(slot: &AtomicPtr<libc::c_char>, p: Option<&Path>) {
    let new = match p {
        Some(p) => CString::new(p.as_os_str().as_bytes()).map(CString::into_raw).unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    };
    let old = slot.swap(new, Ordering::SeqCst);
    if !old.is_null() {
        // SAFETY: made by CString::into_raw above.
        drop(unsafe { CString::from_raw(old) });
    }
}

fn load(slot: &AtomicPtr<libc::c_char>) -> Option<PathBuf> {
    let p = slot.load(Ordering::SeqCst);
    if p.is_null() {
        return None;
    }
    // SAFETY: a live CString stored above.
    let c = unsafe { std::ffi::CStr::from_ptr(p) };
    Some(PathBuf::from(OsStr::from_bytes(c.to_bytes())))
}

/// `trap 'rm -rf DIR' EXIT`.
pub fn trap_rm_dir(p: Option<&Path>) {
    store(&TRAP_DIR, p);
}

/// `trap 'rm -f FILE' EXIT`.
pub fn trap_rm_file(p: Option<&Path>) {
    store(&TRAP_FILE, p);
}

/// `trap 'kill PID' EXIT`.
pub fn trap_kill(pid: i32) {
    TRAP_KILL.store(pid, Ordering::SeqCst);
}

static TRAP_FN: std::sync::Mutex<Option<fn()>> = std::sync::Mutex::new(None);

/// `trap cleanup EXIT` where cleanup is a function of the script's own that
/// ends `return 0`: run before the rest, once, and its status never the
/// script's.
pub fn trap_fn(f: Option<fn()>) {
    *TRAP_FN.lock().unwrap_or_else(|e| e.into_inner()) = f;
}

fn tid() -> i64 {
    // SAFETY: gettid(2) has no failure mode.
    i64::from(unsafe { libc::gettid() })
}

/// This thread stops here for good: another one is ending the process.
fn park() -> ! {
    loop {
        // SAFETY: pause(2); the process ends while this thread waits.
        unsafe { libc::pause() };
    }
}

/// Called before anything the script does (a write, a command): once
/// another thread is ending the process by a signal, nothing more happens
/// here, as nothing more happened in bash after the signal.
pub fn stop_if_dying() {
    let d = DYING.load(Ordering::SeqCst);
    if d > 0 && d != tid() {
        park();
    }
}

/// The EXIT trap at the script's own exit: whatever was registered, once.
/// If a signal is already ending the process, that thread runs the trap
/// and this one stops.
pub fn run_exit_trap() -> Option<i32> {
    match DYING.compare_exchange(0, EXITING, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => exit_trap(),
        Err(d) if d == EXITING || d == tid() => None,
        Err(_) => park(),
    }
}

/// The EXIT trap, then the signal's own default action: how bash ends on one
/// of TRAP_SIGNALS. The first thread here owns the ending; any other stops.
/// A signal while the trap of the script's own exit is running ends the
/// process there, as it ends bash in the middle of its trap.
pub fn die_by(sig: libc::c_int) -> ! {
    match DYING.compare_exchange(0, tid(), Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => {
            let _ = exit_trap();
        }
        Err(d) if d == EXITING || d == tid() => {}
        Err(_) => park(),
    }
    // SAFETY: back to the default action, unblocked in this thread alone,
    // and raised at this thread: the default action ends the process.
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        let mut one: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut one);
        libc::sigaddset(&mut one, sig);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &one, std::ptr::null_mut());
        libc::raise(sig);
        // the default action ends the process; this is not reached
        libc::_exit(128 + sig)
    }
}

/// The EXIT trap: whatever was registered, once.
///
/// The trap runs under `set -e`, as bash runs it, so a command in it that
/// fails ends the script there with its status. build.sh's
/// `[ -n "${SHIP_PID}" ] && kill "${SHIP_PID}"` fails whenever the
/// background ship has already finished (bash has reaped it, and kill finds
/// no such process), which turns the exit status it was leaving with into
/// 1. That is kept. The scripts' `rm -f FILE` and `rm -rf DIR` are rm, run
/// by name, with its own messages.
fn exit_trap() -> Option<i32> {
    let hook = TRAP_FN.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(f) = hook {
        f();
    }
    let mut status = None;
    let pid = TRAP_KILL.swap(0, Ordering::SeqCst);
    if pid > 0 {
        let mut st: libc::c_int = 0;
        // SAFETY: a non-blocking wait and kill(2) on a child this started.
        let gone = unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) } != 0;
        if gone {
            status = Some(1);
        } else {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
    if status.is_none() {
        if let Some(f) = load(&TRAP_FILE) {
            let s = Cmd::new("rm", 0).arg("-f").arg(&f).status();
            if s != 0 {
                status = Some(s);
            }
        }
    }
    if status.is_none() {
        if let Some(d) = load(&TRAP_DIR) {
            let s = Cmd::new("rm", 0).arg("-rf").arg(&d).status();
            if s != 0 {
                status = Some(s);
            }
        }
    }
    store(&TRAP_FILE, None);
    store(&TRAP_DIR, None);
    status
}

/// bash's TRAP_SIGNALS end it after its EXIT trap has run. Here they are
/// blocked in every thread and taken by a thread of their own with sigwait,
/// so the trap runs in an ordinary context (it runs commands); then the
/// signal is raised again with its default action and ends the process as
/// it would have ended bash. A signal ignored when the program started is
/// left ignored, as bash leaves it. SIGINT while a command runs in the
/// foreground waits for that command, as bash waits (see Fg). SIGPIPE from
/// a write of this program's own arrives as EPIPE (see write_fd). Commands
/// start with an empty mask, as bash's did.
pub fn install_exit_trap_signals() {
    // SAFETY: sigset manipulation and pthread_sigmask on this thread, before
    // any other thread exists (each one made later inherits the mask).
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in TRAP_SIGNALS {
            if !ignored_at_entry(s) {
                libc::sigaddset(&mut set, s);
            }
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        TRAPS_ON.store(true, Ordering::SeqCst);
        std::thread::spawn(move || loop {
            let mut sig: libc::c_int = 0;
            if libc::sigwait(&set, &mut sig) != 0 {
                continue;
            }
            if sig == libc::SIGINT && Fg::defer_int() {
                continue;
            }
            die_by(sig);
        });
    }
}

/// A command bash runs in the foreground and waits for. SIGINT that reaches
/// bash alone while it waits does not end it: bash lets the command decide,
/// and dies of SIGINT (by way of the EXIT trap) only when the command did.
/// The state is one atomic word (count of waits, SIGINT seen, a command
/// that died of SIGINT), so a forked subshell never meets a held lock.
pub struct Fg;

static FG: AtomicU64 = AtomicU64::new(0);
const FG_INT: u64 = 1 << 40;
const FG_CHILD_INT: u64 = 1 << 41;
const FG_COUNT: u64 = (1 << 40) - 1;

impl Fg {
    pub fn begin() -> Fg {
        FG.fetch_add(1, Ordering::SeqCst);
        Fg
    }

    /// The command's status, noting whether SIGINT ended it.
    pub fn wait(&self, c: &mut Child) -> Status {
        match c.wait() {
            Ok(s) => {
                if s.signal() == Some(libc::SIGINT) {
                    FG.fetch_or(FG_CHILD_INT, Ordering::SeqCst);
                }
                status_of(s)
            }
            Err(_) => 1,
        }
    }

    /// A raw wait status, from waitpid(2).
    pub fn saw(&self, st: libc::c_int) {
        if libc::WIFSIGNALED(st) && libc::WTERMSIG(st) == libc::SIGINT {
            FG.fetch_or(FG_CHILD_INT, Ordering::SeqCst);
        }
    }

    /// The wait is over. When it was the last one and SIGINT came while it
    /// ran, the process ends of SIGINT if a command died of it, and goes on
    /// otherwise.
    pub fn end(self) {
        let mut cur = FG.load(Ordering::SeqCst);
        loop {
            let mut next = cur - 1;
            let mut die = false;
            if next & FG_COUNT == 0 {
                die = next & FG_INT != 0 && next & FG_CHILD_INT != 0;
                next &= !(FG_INT | FG_CHILD_INT);
            }
            match FG.compare_exchange(cur, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => {
                    if die {
                        die_by(libc::SIGINT);
                    }
                    return;
                }
                Err(x) => cur = x,
            }
        }
    }

    /// SIGINT arrived: held for the foreground command when one is running.
    fn defer_int() -> bool {
        let mut cur = FG.load(Ordering::SeqCst);
        loop {
            if cur & FG_COUNT == 0 {
                return false;
            }
            match FG.compare_exchange(cur, cur | FG_INT, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return true,
                Err(x) => cur = x,
            }
        }
    }
}

/// A command starts with nothing blocked, as bash's did: this program
/// blocks the trap signals in its own threads for the trap's thread, and a
/// mask survives exec. SIGPIPE ignored when this program started stays
/// ignored for the command, as bash passes it on (std's spawn resets it to
/// the default first).
pub fn unblock_signals_on_exec(c: &mut Command) {
    let pipe_ignored = ignored_at_entry(libc::SIGPIPE);
    // SAFETY: async-signal-safe calls between fork and exec.
    unsafe {
        c.pre_exec(move || {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::pthread_sigmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            if pipe_ignored {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            }
            Ok(())
        });
    }
}

/// `( ... ) &` with job control off, as bash starts one: SIGINT and SIGQUIT
/// ignored (and so for every command it runs), standard input /dev/null.
pub fn as_background_job() {
    // SAFETY: plain signal and fd calls in a freshly forked child.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
        let fd = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY);
        if fd >= 0 {
            libc::dup2(fd, 0);
            if fd != 0 {
                libc::close(fd);
            }
        }
    }
}

/// `( ... )`: `f` in a forked child, waited for; its status (128+N for a
/// signal). Nothing it changes reaches this process.
pub fn subshell(f: impl FnOnce() -> i32) -> R<i32> {
    stop_if_dying();
    // SAFETY: fork(2); the child runs this program's code and leaves by
    // _exit, without the parent's exit handlers.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        err(&format!("{}: fork: {}\n", argv0(), strerror(std::io::Error::last_os_error().raw_os_error().unwrap_or(11))))?;
        return Err(Exit(1));
    }
    if pid == 0 {
        reset_signals_in_child();
        let code = f();
        unsafe { libc::_exit(code) };
    }
    let fg = Fg::begin();
    let st = wait_pid_raw(pid);
    if let Some(st) = st {
        fg.saw(st);
    }
    fg.end();
    Ok(st.map(status_of_raw).unwrap_or(127))
}

fn wait_pid_raw(pid: i32) -> Option<libc::c_int> {
    let mut st: libc::c_int = 0;
    loop {
        // SAFETY: waiting on a child of this process.
        let r = unsafe { libc::waitpid(pid, &mut st, 0) };
        if r < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        if r < 0 {
            return None;
        }
        return Some(st);
    }
}

fn status_of_raw(st: libc::c_int) -> i32 {
    if libc::WIFEXITED(st) {
        libc::WEXITSTATUS(st)
    } else {
        128 + libc::WTERMSIG(st)
    }
}

/// waitpid(2) on one child: its status as bash reports it.
pub fn wait_pid(pid: i32) -> i32 {
    wait_pid_raw(pid).map(status_of_raw).unwrap_or(127)
}

/// In a forked `( ... ) &`: the signals back to their defaults and unblocked,
/// as a subshell has them, with no trap of the parent's. Those ignored when
/// the program started stay ignored.
pub fn reset_signals_in_child() {
    // SAFETY: plain signal-state calls in a freshly forked child.
    unsafe {
        for s in TRAP_SIGNALS {
            if !ignored_at_entry(s) {
                libc::signal(s, libc::SIG_DFL);
            }
        }
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::pthread_sigmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
    }
    TRAPS_ON.store(false, Ordering::SeqCst);
    DYING.store(0, Ordering::SeqCst);
    FG.store(0, Ordering::SeqCst);
    TRAP_KILL.store(0, Ordering::SeqCst);
    trap_fn(None);
    store(&TRAP_DIR, None);
    store(&TRAP_FILE, None);
}

/// `rm -rf path`, quietly.
pub fn rm_rf(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Err(_) => Ok(()),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
        Ok(_) => std::fs::remove_file(p),
    }
}

/// `mkdir -p path`, with mkdir's message when it cannot.
pub fn mkdir_p(p: &Path) -> R {
    // `a/b/.` is `a/b` to mkdir -p; create_dir_all would try `b/.` first
    let clean: PathBuf = p.components().collect();
    let p = clean.as_path();
    if let Err(e) = std::fs::create_dir_all(p) {
        // the first component that could not be made, as mkdir names it
        let mut cur = PathBuf::new();
        let mut culprit = p.to_path_buf();
        for c in p.components() {
            cur.push(c);
            if !cur.is_dir() {
                culprit = cur.clone();
                break;
            }
        }
        let code = e.raw_os_error().unwrap_or(libc::EIO);
        // a file in the way: the path itself exists, or a folder on the way
        // to it is not one
        let what = if culprit.exists() && !culprit.is_dir() && culprit != p {
            strerror(libc::ENOTDIR)
        } else if code == libc::EEXIST || (culprit.exists() && !culprit.is_dir()) {
            "File exists".to_string()
        } else {
            strerror(code)
        };
        err(&format!("mkdir: cannot create directory {}: {}\n", quote_coreutils(&culprit), what))?;
        return Err(Exit(1));
    }
    Ok(())
}

/// How coreutils quotes a file name in a message: 'name' in the C locale,
/// ‘name’ in a UTF-8 one.
pub fn quote_coreutils(p: &Path) -> String {
    let s = p.to_string_lossy();
    let utf8 = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .map(|k| var(k))
        .find(|v| !v.is_empty())
        .map(|v| {
            let l = v.to_ascii_lowercase();
            l.contains("utf-8") || l.contains("utf8")
        })
        .unwrap_or(false);
    if utf8 {
        format!("\u{2018}{s}\u{2019}")
    } else {
        format!("'{s}'")
    }
}

/// `: > path` or `printf ... > path`: bash's message when the file cannot be
/// opened, and status 1.
pub fn write_file(line: u32, p: &Path, data: &[u8]) -> R {
    match std::fs::File::create(p) {
        Ok(mut f) => {
            use std::io::Write;
            f.write_all(data).map_err(|e| {
                let _ = err(&bash_msg(line, &format!("{}: write error: {}", "printf", strerror(e.raw_os_error().unwrap_or(5)))));
                Exit(1)
            })
        }
        Err(e) => {
            err(&bash_msg(line, &format!("{}: {}", p.display(), strerror(e.raw_os_error().unwrap_or(libc::EIO)))))?;
            Err(Exit(1))
        }
    }
}

/// `$(cat path 2>/dev/null || true)`: the file with trailing newlines gone,
/// or "".
pub fn cat_quiet(p: &Path) -> String {
    std::fs::read(p).map(|b| subst(&b)).unwrap_or_default()
}

/// `$(cat path)` where a failure ends the script: cat's message and 1.
pub fn cat_or_exit(p: &Path) -> R<String> {
    match std::fs::read(p) {
        Ok(b) => Ok(subst(&b)),
        Err(e) => {
            let code = e.raw_os_error().unwrap_or(libc::EIO);
            let what = if p.is_dir() { "Is a directory".to_string() } else { strerror(code) };
            err(&format!("cat: {}: {}\n", p.display(), what))?;
            Err(Exit(1))
        }
    }
}

/// `[ -r path ]`.
pub fn readable(p: &str) -> bool {
    if p.is_empty() {
        return false;
    }
    let Ok(c) = CString::new(p) else { return false };
    // SAFETY: a valid C string.
    unsafe { libc::access(c.as_ptr(), libc::R_OK) == 0 }
}

/// `[ -s path ]`: exists and is not empty.
pub fn nonempty_file(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
}

/// The uid, as `id -u` prints it.
pub fn uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

/// `uname -m`.
pub fn machine() -> String {
    // SAFETY: uname fills the struct.
    unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut u) != 0 {
            return String::new();
        }
        std::ffi::CStr::from_ptr(u.machine.as_ptr()).to_string_lossy().into_owned()
    }
}

/// The repository the script is in: `$(cd "$(dirname "$0")/.." && pwd)`,
/// where $0 is the path it was run by. A bare name was found on PATH, and
/// bash's $0 is then the path it found.
pub fn repo_of(argv0: &str) -> PathBuf {
    let script = if argv0.contains('/') {
        PathBuf::from(argv0)
    } else {
        which(argv0)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| PathBuf::from(argv0))
    };
    let s = script.to_string_lossy().into_owned();
    // dirname
    let t = s.trim_end_matches('/');
    let dir = match t.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => t[..i].trim_end_matches('/').to_string(),
        None => ".".to_string(),
    };
    let dir = if dir.is_empty() { "/".to_string() } else { dir };
    let joined = format!("{dir}/..");
    logical_cd(&joined)
}

/// Where `cd X && pwd` lands: X against $PWD, with . and .. taken off
/// lexically as bash's cd does (falling back to the real path when that
/// names nothing).
pub fn logical_cd(x: &str) -> PathBuf {
    let base = {
        let pwd = var("PWD");
        let real = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        if !pwd.is_empty() && pwd.starts_with('/') && same_file(Path::new(&pwd), &real) {
            PathBuf::from(pwd)
        } else {
            real
        }
    };
    let full = if x.starts_with('/') { PathBuf::from(x) } else { base.join(x) };
    let mut parts: Vec<String> = Vec::new();
    for c in full.to_string_lossy().split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p.to_string()),
        }
    }
    let lexical = PathBuf::from(format!("/{}", parts.join("/")));
    if lexical.is_dir() {
        lexical
    } else {
        std::fs::canonicalize(&full).unwrap_or(lexical)
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

/// `sleep N`, as the command (a test stands one in).
pub fn sleep(line: u32, secs: u64) -> R {
    Cmd::new("sleep", line).arg(secs.to_string()).run()
}
