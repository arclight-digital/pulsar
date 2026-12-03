//! What the five scripts leaned on bash for: `$0`, `exit`, `set -e`, echo
//! and printf to the two streams, running a command (found on PATH as bash
//! finds it, with bash's words when it is not there), `$(...)`, a pipeline
//! under pipefail, `export`, `cd`, `command -v`, an EXIT trap, and a
//! background `( ... ) &`.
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
use std::sync::atomic::{AtomicI32, AtomicPtr, Ordering};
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

/// SHLVL as bash keeps it: its own level is the caller's plus one, which
/// every command it runs inherits; a lone command of a `$(...)` with no
/// redirection, and an `exec`, run in place of a shell and get one less.
/// 0 until shell_level_init has run.
static SHELL_LEVEL: AtomicI32 = AtomicI32::new(0);

/// What bash does with SHLVL as it starts: the caller's (0 when unset, not
/// a number, or below 0) plus one, past 999 back to 1, exported.
pub fn shell_level_init() {
    let v: i64 = var("SHLVL").trim().parse().unwrap_or(0);
    let mut l = if v < 0 { 0 } else { v } + 1;
    if l >= 1000 {
        l = 1;
    }
    SHELL_LEVEL.store(l as i32, Ordering::SeqCst);
    export("SHLVL", &l.to_string());
}

/// The SHLVL a command run in place of a shell gets (an exec, or the lone
/// command of a `$(...)`): one less than this program's own.
pub fn shlvl_in_place() -> Option<String> {
    match SHELL_LEVEL.load(Ordering::SeqCst) {
        0 => None,
        l => Some((l - 1).to_string()),
    }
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

fn write_fd(fd: i32, mut b: &[u8]) -> Result<(), i32> {
    while !b.is_empty() {
        // SAFETY: a plain write(2) of a live buffer.
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
            if e == libc::EINTR {
                continue;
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
    // bash settles for the first file of the name that is not executable
    // when no entry has one that is (and then fails to run it, 126)
    let mut last_resort = None;
    for d in path.as_bytes().split(|&b| b == b':') {
        let dir = if d.is_empty() { Path::new(".") } else { Path::new(OsStr::from_bytes(d)) };
        let p = dir.join(name);
        if executable(&p) {
            return Some(p);
        }
        if last_resort.is_none() && std::fs::metadata(&p).is_ok_and(|m| !m.is_dir()) {
            last_resort = Some(p);
        }
    }
    last_resort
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
        }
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
                Io::File(p) => Some(OwnedFd::from(std::fs::File::create(p)?)),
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
                    Some(OwnedFd::from(std::fs::File::create(p)?))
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
        let prog = self.resolve()?;
        let (mut c, read_end) = match self.command(&prog, capture) {
            Ok(x) => x,
            Err(e) => {
                // a redirection that could not be opened: bash's words
                return Err((
                    bash_msg(self.line, &strerror(e.raw_os_error().unwrap_or(libc::EIO))),
                    1,
                ));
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
            // A here-string's reader may be gone before it has read it all
            // (a command that exits without reading). Bash wrote it from a
            // child of its own, which the closed pipe ended; this is a
            // thread of the program, so SIGPIPE is blocked here and the
            // write just fails.
            // SAFETY: masking one signal on this thread.
            unsafe {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGPIPE);
                libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            }
            let _ = sin.write_all(&data);
        }))
    }

    /// Run it and wait: its `$?`. Nothing ends the script here; `run` is the
    /// statement under `set -e`.
    pub fn status(mut self) -> Status {
        match self.start(false) {
            Ok((mut child, _)) => {
                let w = self.feed(&mut child);
                let s = child.wait().map(status_of).unwrap_or(1);
                if let Some(w) = w {
                    let _ = w.join();
                }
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
        // `$(cmd)` with no redirection: bash runs it in place of the
        // subshell, one SHLVL down; with one, as any child.
        let lone = matches!(self.stderr, Io::Inherit)
            && self.stdin.is_none()
            && !self.stdin_null
            && self.stdout_fd.is_none()
            && self.fd63.is_none()
            && !self.env.iter().any(|(k, _)| k == "SHLVL");
        if lone {
            if let Some(l) = shlvl_in_place() {
                self.env.push(("SHLVL".into(), Some(l.into())));
            }
        }
        match self.start(true) {
            Ok((mut child, read_end)) => {
                let w = self.feed(&mut child);
                let mut buf = Vec::new();
                if let Some(r) = read_end {
                    let mut f = std::fs::File::from(r);
                    let _ = f.read_to_end(&mut buf);
                }
                let s = child.wait().map(status_of).unwrap_or(1);
                if let Some(w) = w {
                    let _ = w.join();
                }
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
                let w = self.feed(&mut child);
                let mut buf = Vec::new();
                if let Some(r) = read_end {
                    let mut f = std::fs::File::from(r);
                    let _ = f.read_to_end(&mut buf);
                }
                let s = child.wait().map(status_of).unwrap_or(1);
                if let Some(w) = w {
                    let _ = w.join();
                }
                (s, subst_at(self.line, &buf))
            }
            Err((msg, s)) => (s, subst(msg.as_bytes())),
        }
    }

    /// `x="$(cmd)"`: its status, and its output as bash keeps it (NUL bytes
    /// dropped, trailing newlines removed).
    pub fn output(self) -> (Status, String) {
        let line = self.line;
        let (s, b) = self.output_raw();
        (s, subst_at(line, &b))
    }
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
    let n = cmds.len();
    let mut children: Vec<Option<Child>> = Vec::new();
    let mut statuses: Vec<Status> = vec![0; n];
    let mut prev: Option<OwnedFd> = None;
    let mut captured = Vec::new();
    let mut last_read: Option<OwnedFd> = None;
    let mut feeders = Vec::new();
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
            Ok(mut child) => {
                // `<<<"$s"` on the first command
                if let Some(h) = c.feed(&mut child) {
                    feeders.push(h);
                }
                children.push(Some(child))
            }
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
            statuses[i] = c.wait().map(status_of).unwrap_or(1);
        }
    }
    for h in feeders {
        let _ = h.join();
    }
    let s = statuses.iter().rev().copied().find(|&s| s != 0).unwrap_or(0);
    (s, captured)
}

/// `$(a | b | ...)`, one command or a pipeline under pipefail, the tools
/// run as the script ran them: its status (the stop under `set -e` is the
/// caller's) and its text as bash keeps it.
pub fn text(cmds: Vec<Cmd>) -> (Status, String) {
    let line = cmds.first().map(|c| c.line).unwrap_or(0);
    let (s, b) = pipeline(cmds, true);
    (s, subst_at(line, &b))
}

/// What `$(...)` at `line` makes of a command's output, with the warning
/// bash prints when it drops a NUL byte.
pub fn subst_at(line: u32, b: &[u8]) -> String {
    if b.contains(&0) {
        let _ = err(&bash_msg(line, "warning: command substitution: ignored null byte in input"));
    }
    subst(b)
}

// ---------------------------------------------------------------------------
// The EXIT trap, and the signals that end a script by way of it.
// ---------------------------------------------------------------------------

static TRAP_DIR: AtomicPtr<libc::c_char> = AtomicPtr::new(std::ptr::null_mut());
static TRAP_FILE: AtomicPtr<libc::c_char> = AtomicPtr::new(std::ptr::null_mut());
static TRAP_KILL: AtomicI32 = AtomicI32::new(0);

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

/// The EXIT trap: whatever was registered, once.
///
/// The trap runs under `set -e`, as bash runs it, so a command in it that
/// fails ends the script there with status 1: Some(1). build.sh's
/// `[ -n "${SHIP_PID}" ] && kill "${SHIP_PID}"` fails whenever the
/// background ship has already finished (bash has reaped it, and kill finds
/// no such process), which turns the exit status it was leaving with into
/// 1. That is kept.
pub fn run_exit_trap() -> Option<i32> {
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
        // publish's `cleanup() { [ -n "${CRED}" ] && rm -f "${CRED}"; return 0; }`
        if let Some(f) = load(&TRAP_FILE) {
            let _ = Cmd::new("rm", 224).arg("-f").arg(f).status();
        }
        // nightly's `trap 'rm -rf "${WORK_TMP}"' EXIT`: rm, the command, on
        // the trap's own line 1; its failure is the script's status
        if let Some(d) = load(&TRAP_DIR) {
            match Cmd::new("rm", 1).arg("-rf").arg(d).status() {
                0 => {}
                st => status = Some(st),
            }
        }
    }
    store(&TRAP_FILE, None);
    store(&TRAP_DIR, None);
    status
}

/// The signals this process started with ignored, one bit each, read
/// before Rust's runtime set SIGPIPE to ignored (main.rs calls
/// capture_entry_signals from .init_array). Bash keeps a signal ignored at
/// entry ignored: it cannot be trapped, and every command it runs starts
/// with it ignored too.
static ENTRY_IGNORED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Read the dispositions this process was started with. Called before main.
pub extern "C" fn capture_entry_signals() {
    let mut bits = 0u64;
    for sig in 1..64 {
        // SAFETY: sigaction(2) reading the current disposition only.
        unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN {
                bits |= 1 << sig;
            }
        }
    }
    ENTRY_IGNORED.store(bits, Ordering::SeqCst);
}

/// Whether `sig` was ignored when this process started.
pub fn ignored_at_entry(sig: i32) -> bool {
    ENTRY_IGNORED.load(Ordering::SeqCst) & (1u64 << sig) != 0
}

/// SIGPIPE as bash had it: ignored if it started ignored, else the default
/// (a closed pipe ends the script). Rust's runtime ignores it before main.
pub fn entry_sigpipe() {
    let d = if ignored_at_entry(libc::SIGPIPE) { libc::SIG_IGN } else { libc::SIG_DFL };
    // SAFETY: setting one signal's disposition.
    unsafe { libc::signal(libc::SIGPIPE, d) };
}

/// The three a trap is acted on for, less any that started ignored.
fn trap_signals() -> Vec<i32> {
    [libc::SIGTERM, libc::SIGHUP, libc::SIGINT].into_iter().filter(|&s| !ignored_at_entry(s)).collect()
}

/// TERM, HUP and INT end bash after its EXIT trap has run. Handled on a
/// thread of their own (the main thread has them blocked), so the trap runs
/// in an ordinary context, then the signal is raised again with its default
/// action and ends the process as it would have ended bash. Commands start
/// with an empty mask (std resets it), as bash's did. One that started
/// ignored stays ignored: bash cannot trap it.
pub fn install_exit_trap_signals() {
    let sigs = trap_signals();
    if sigs.is_empty() {
        return;
    }
    // SAFETY: sigset manipulation and pthread_sigmask on this thread.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for &s in &sigs {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        let set2 = set;
        std::thread::spawn(move || loop {
            let mut sig: libc::c_int = 0;
            if libc::sigwait(&set2, &mut sig) != 0 {
                continue;
            }
            let _ = run_exit_trap();
            libc::signal(sig, libc::SIG_DFL);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &set2, std::ptr::null_mut());
            let mut all: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut all);
            libc::sigaddset(&mut all, sig);
            libc::sigprocmask(libc::SIG_UNBLOCK, &all, std::ptr::null_mut());
            libc::kill(libc::getpid(), sig);
            // the default action ends the process; this is not reached
            libc::_exit(128 + sig);
        });
    }
}

/// A command starts with nothing blocked, as bash's did: this program
/// blocks TERM, HUP and INT in its own threads for the trap's thread, and a
/// mask survives exec (std's spawn does not clear it). And with SIGPIPE
/// ignored when this process started with it ignored: std's spawn resets it
/// to the default, where bash passed on what it was given.
pub fn unblock_signals_on_exec(c: &mut Command) {
    let pipe_ign = ignored_at_entry(libc::SIGPIPE);
    // SAFETY: async-signal-safe calls between fork and exec.
    unsafe {
        c.pre_exec(move || {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::pthread_sigmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            if pipe_ign {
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
    Ok(wait_pid(pid))
}

/// waitpid(2) on one child: its status as bash reports it.
pub fn wait_pid(pid: i32) -> i32 {
    let mut st: libc::c_int = 0;
    loop {
        // SAFETY: waiting on a child of this process.
        let r = unsafe { libc::waitpid(pid, &mut st, 0) };
        if r < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        if r < 0 {
            return 127;
        }
        if libc::WIFEXITED(st) {
            return libc::WEXITSTATUS(st);
        }
        return 128 + libc::WTERMSIG(st);
    }
}

/// In a forked `( ... ) &`: the signals back to what this process started
/// with and unblocked, as a subshell has them, with no trap of the parent's.
pub fn reset_signals_in_child() {
    // SAFETY: plain signal-state calls in a freshly forked child.
    unsafe {
        // a signal that started ignored stays so
        for s in trap_signals() {
            libc::signal(s, libc::SIG_DFL);
        }
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::pthread_sigmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
    }
    TRAP_KILL.store(0, Ordering::SeqCst);
    store(&TRAP_DIR, None);
    store(&TRAP_FILE, None);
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

/// The repository the script is in: `$(cd "$(dirname "$0")/.." && pwd)` at
/// `line`, where $0 is the path it was run by (a bare name was found on
/// PATH, and bash's $0 is then the path it found). dirname is the command,
/// as it was: with none, bash's message and "/..", the root.
pub fn repo_of(argv0: &str, line: u32) -> PathBuf {
    let script = if argv0.contains('/') {
        PathBuf::from(argv0)
    } else {
        which(argv0)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| PathBuf::from(argv0))
    };
    let (_, dir) = Cmd::new("dirname", line).arg(&script).output();
    logical_cd(&format!("{dir}/.."))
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

/// `-h|--help) awk '...' "$0"; exit 0`: the header, as the original's awk
/// printed it (kept here: $0 is no longer the script); with no awk on PATH,
/// bash's message and 127, set -e stopping it before its `exit 0`.
pub fn help(line: u32, text: &str) -> R {
    if which("awk").is_none() {
        err(&bash_msg(line, "awk: command not found"))?;
        return Err(Exit(127));
    }
    out(text)
}

/// `$(date ARGS)`: the command, as the scripts ran it.
pub fn date(line: u32, args: &[&str]) -> (Status, String) {
    Cmd::new("date", line).args(args).output()
}

/// `x="$(date ARGS)"` as a statement under `set -e`: a date that fails (or
/// is missing) ends the script with its status.
pub fn date_or_exit(line: u32, args: &[&str]) -> R<String> {
    match date(line, args) {
        (0, s) => Ok(s),
        (st, _) => Err(Exit(st)),
    }
}

/// `$(date -u +%s)` as arithmetic reads it (0 for nothing).
pub fn secs(s: &str) -> i64 {
    s.trim().parse().unwrap_or(0)
}

/// `sleep N`, as the command (a test stands one in).
pub fn sleep(line: u32, secs: u64) -> R {
    Cmd::new("sleep", line).arg(secs.to_string()).run()
}

/// `set -a; . FILE; set +a` at line `line` of a script under
/// `set -euo pipefail`, read by bash itself: the only reader that reads a
/// file exactly as bash's `.` does (export<TAB>, quotes, `$NAME` under
/// set -u, a CR kept in a value, `~`, commands, `exit N`). Bash runs it with
/// $0 the script's, the `.` on the original's line (so its messages name
/// that line) and BASH_ENV out of its environment (the original read that
/// once, at its own start). It hands back its exported environment before
/// and after the `.`, NUL-separated on fd 200, and what changed is applied
/// here: new and changed names exported, unset ones removed. A file bash
/// refuses ends the script with bash's status, as it ended the original;
/// one that exits ends it with that status (0 included).
pub fn source_exported(file: &str, line: u32) -> R {
    let Some(bash) = which("bash") else {
        err(&bash_msg(line, "bash: command not found"))?;
        return Err(Exit(127));
    };
    let snap = "__pulsar_env() { local __n IFS=$' \\t\\n'; \
        for __n in $(builtin compgen -e); do \
        [ -n \"${!__n+x}\" ] && builtin printf '%s=%s\\0' \"$__n\" \"${!__n}\"; done; \
        builtin printf '\\1\\0'; }; __pulsar_env >&200\n";
    let mut script = String::from(snap);
    script.push_str("set -euo pipefail\nset -a\n");
    let mut n = 4;
    while n < line {
        script.push('\n');
        n += 1;
    }
    script.push_str(". \"$1\"\nset +a\n__pulsar_env >&200\n");
    let (r, w) = match pipe() {
        Ok(p) => p,
        Err(e) => {
            err(&bash_msg(line, &strerror(e.raw_os_error().unwrap_or(libc::EIO))))?;
            return Err(Exit(1));
        }
    };
    let mut c = Command::new(&bash);
    c.arg0("bash").arg("-c").arg(&script).arg(argv0()).arg(file).env_remove("BASH_ENV");
    // the file runs in this shell in the original: bash adds one as it
    // starts, so it is handed one less
    if let Some(l) = shlvl_in_place() {
        c.env("SHLVL", l);
    }
    unblock_signals_on_exec(&mut c);
    let wfd = w.as_raw_fd();
    // SAFETY: dup2 between fork and exec, onto a fd bash leaves alone.
    unsafe {
        c.pre_exec(move || {
            if libc::dup2(wfd, 200) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            err(&bash_msg(line, &format!("{}: {}", bash.display(), strerror(e.raw_os_error().unwrap_or(libc::EIO)))))?;
            return Err(Exit(126));
        }
    };
    drop(c);
    drop(w);
    // Read as it comes (an environment can outgrow the pipe) until bash has
    // exited, then what is left. Not to EOF: something the file started in
    // the background may hold the pipe open long after the `.` is done.
    let rfd = r.as_raw_fd();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 65536];
    let status = loop {
        let mut p = libc::pollfd { fd: rfd, events: libc::POLLIN, revents: 0 };
        // SAFETY: poll and read on a pipe this owns.
        let ready = unsafe { libc::poll(&mut p, 1, 50) };
        if ready > 0 {
            let k = unsafe { libc::read(rfd, chunk.as_mut_ptr().cast(), chunk.len()) };
            if k > 0 {
                buf.extend_from_slice(&chunk[..k as usize]);
                continue;
            }
        }
        if let Ok(Some(s)) = child.try_wait() {
            // the rest, without waiting on a writer that may never close
            // SAFETY: fcntl and read on the pipe this owns.
            unsafe { libc::fcntl(rfd, libc::F_SETFL, libc::fcntl(rfd, libc::F_GETFL) | libc::O_NONBLOCK) };
            loop {
                let k = unsafe { libc::read(rfd, chunk.as_mut_ptr().cast(), chunk.len()) };
                if k <= 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..k as usize]);
            }
            break status_of(s);
        }
    };
    drop(r);
    let mut before: Vec<(&[u8], &[u8])> = Vec::new();
    let mut after: Vec<(&[u8], &[u8])> = Vec::new();
    let mut seen = 0;
    for rec in buf.split(|&b| b == 0) {
        if rec == b"\x01" {
            seen += 1;
            if seen == 2 {
                break;
            }
            continue;
        }
        let Some(eq) = rec.iter().position(|&b| b == b'=') else { continue };
        let kv = (&rec[..eq], &rec[eq + 1..]);
        if seen == 0 {
            before.push(kv);
        } else {
            after.push(kv);
        }
    }
    if seen < 2 {
        // bash refused the file, or the file ended the script
        return Err(Exit(status));
    }
    for &(k, v) in &after {
        if k != b"_" && !before.contains(&(k, v)) {
            // SAFETY: the main thread, before any thread reads the environment
            unsafe { std::env::set_var(OsStr::from_bytes(k), OsStr::from_bytes(v)) };
        }
    }
    for &(k, _) in &before {
        if k != b"_" && !after.iter().any(|&(ak, _)| ak == k) {
            // SAFETY: as above
            unsafe { std::env::remove_var(OsStr::from_bytes(k)) };
        }
    }
    Ok(())
}
