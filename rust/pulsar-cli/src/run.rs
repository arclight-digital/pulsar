//! Running commands with std::process::Command: by name through PATH. A
//! command's exit status is its own, 128 + the signal for one a signal
//! ended, 127 for one that isn't there and 126 for one that can't be run
//! (each with one line saying why). Its output as text has the trailing
//! newlines off. A pipeline's status is the last failed stage's.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};

/// An exit status as a number: the code, or 128 + the signal.
pub fn code(st: ExitStatus) -> i32 {
    match st.code() {
        Some(c) => c,
        None => 128 + st.signal().unwrap_or(0),
    }
}

/// For a command that couldn't start: the line that says so, and the
/// status: 127 for one that isn't there, 126 for one that can't be run.
pub fn not_started_words(name: &OsStr, e: &std::io::Error) -> (String, i32) {
    let st = if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 };
    (format!("pulsar: can't run {}: {e}", name.to_string_lossy()), st)
}

/// The status, and the line on stderr, for a command that couldn't
/// start. `quiet`: no line.
pub fn not_started(name: &OsStr, e: &std::io::Error, quiet: bool) -> i32 {
    let (msg, st) = not_started_words(name, e);
    if !quiet {
        eprintln!("{msg}");
    }
    st
}

/// Runs a command with stdio as set on it; its status.
pub fn status(c: &mut Command) -> i32 {
    status_q(c, false)
}

/// Like status, the command's stderr thrown away, and no line for one
/// that can't start.
pub fn status_quiet(c: &mut Command) -> i32 {
    c.stderr(Stdio::null());
    status_q(c, true)
}

fn status_q(c: &mut Command, quiet: bool) -> i32 {
    crate::common::flush();
    match c.status() {
        Ok(st) => code(st),
        Err(e) => not_started(c.get_program(), &e, quiet),
    }
}

/// A command's status and its output as text (see trimmed). stderr as set
/// on the command (inherited unless the caller said otherwise); `quiet`
/// throws it away.
pub fn text(c: &mut Command, input: Option<&[u8]>, quiet: bool) -> (i32, String) {
    let (st, out) = capture(c, input, quiet);
    (st, trimmed(&out))
}

/// The bytes a command printed, and its status.
pub fn capture(c: &mut Command, input: Option<&[u8]>, quiet: bool) -> (i32, Vec<u8>) {
    crate::common::flush();
    if quiet {
        c.stderr(Stdio::null());
    }
    c.stdout(Stdio::piped());
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return (not_started(c.get_program(), &e, quiet), Vec::new()),
    };
    let writer = feed(&mut child, input);
    let mut out = Vec::new();
    if let Some(mut so) = child.stdout.take() {
        let _ = so.read_to_end(&mut out);
    }
    if let Some(w) = writer {
        let _ = w.join();
    }
    let st = child.wait().map(code).unwrap_or(1);
    (st, out)
}

fn feed(child: &mut Child, input: Option<&[u8]>) -> Option<std::thread::JoinHandle<()>> {
    let data = input?.to_vec();
    let si = child.stdin.take()?;
    Some(writer(si, data))
}

/// Writes a child's input from a thread of its own (a full pipe either way
/// would deadlock), then closes it. A child that stops reading early ends
/// the writing, not this program: SIGPIPE is blocked in that thread, and
/// the one its write raised is taken off it. The program's own stdout
/// still ends it by SIGPIPE when its reader goes.
pub fn writer<W: Write + Send + 'static>(mut w: W, data: Vec<u8>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let set = block_sigpipe();
        let r = w.write_all(&data);
        drop(w);
        if r.is_err_and(|e| e.raw_os_error() == Some(libc::EPIPE)) {
            // pending on this thread alone (a write's SIGPIPE is the
            // writer's): taken, so it never reaches the program
            let none = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            unsafe { libc::sigtimedwait(&set, std::ptr::null_mut(), &none) };
        }
    })
}

/// SIGPIPE blocked in the calling thread (a writer's: a reader that quits
/// early is an error there, not the end of the program); the set, to take
/// a pending one off.
pub fn block_sigpipe() -> libc::sigset_t {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    }
}

/// A pipe whose read end is returned, written with `data` from a thread of
/// its own (writer), then closed: text handed to a command as a file.
pub fn fed(data: Vec<u8>) -> (std::os::fd::OwnedFd, std::thread::JoinHandle<()>) {
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        eprintln!("pulsar: pipe: {}", std::io::Error::last_os_error());
        crate::common::exit(1);
    }
    let r = unsafe { std::os::fd::OwnedFd::from_raw_fd(fds[0]) };
    let w = unsafe { File::from_raw_fd(fds[1]) };
    (r, writer(w, data))
}

/// A warning for a command's output that held a NUL byte, which is
/// dropped: once per output, on this program's own stderr (the command's
/// stderr being thrown away doesn't silence it). For the groups that
/// print it; see trimmed.
pub fn warn_nul(out: &[u8]) {
    if out.contains(&0) {
        crate::common::flush();
        eprintln!("pulsar: warning: a NUL byte in a command's output was dropped");
    }
}

/// text, with the warning for a NUL in the output.
pub fn text_warn(c: &mut Command, input: Option<&[u8]>, quiet: bool) -> (i32, String) {
    let (st, out) = capture(c, input, quiet);
    warn_nul(&out);
    (st, trimmed(&out))
}

/// trimmed with the warning for a NUL in the output.
pub fn trimmed_warn(out: &[u8]) -> String {
    warn_nul(out);
    trimmed(out)
}

/// A command's output as text: the trailing newlines off, and NUL bytes
/// dropped (no argument or path can hold one).
pub fn trimmed(out: &[u8]) -> String {
    String::from_utf8_lossy(&trimmed_bytes(out)).into_owned()
}

/// trimmed's bytes, for what is kept as bytes (paths, names).
pub fn trimmed_bytes(out: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = out.iter().copied().filter(|&b| b != 0).collect();
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// trimmed_bytes with the warning for a NUL in the output.
pub fn trimmed_bytes_warn(out: &[u8]) -> Vec<u8> {
    warn_nul(out);
    trimmed_bytes(out)
}

/// Where a pipeline's input comes from.
pub enum Input {
    Inherit,
    Bytes(Vec<u8>),
    File(File),
    /// an input file that could not be opened: the first stage never
    /// runs (status 1); the caller said why on stderr
    Failed,
}

/// Where its output goes.
pub enum Output {
    Inherit,
    Capture,
    File(File),
}

/// One stage: the command, and whether its stderr is thrown away.
pub struct Stage {
    pub cmd: Command,
    pub quiet: bool,
}

impl Stage {
    pub fn new<S: AsRef<OsStr>>(prog: S, args: &[&str]) -> Stage {
        let mut cmd = std::process::Command::new(prog);
        cmd.args(args);
        Stage { cmd, quiet: false }
    }
    pub fn quiet(mut self) -> Stage {
        self.quiet = true;
        self
    }
}

/// `a | b | c`: the status of the last stage that failed (0 if none), and
/// what the last stage printed when captured. A stage that can't start is
/// a failed stage with no output; the others still run.
pub fn pipeline(stages: Vec<Stage>, input: Input, output: Output) -> (i32, Vec<u8>) {
    crate::common::flush();
    let n = stages.len();
    let mut codes: Vec<Option<i32>> = vec![None; n];
    let mut children: Vec<(usize, Child)> = Vec::new();
    let mut prev: Option<Stdio> = None;
    let mut feeder = None;
    let mut first_input = Some(input);
    let mut output = Some(output);
    let mut last_out: Option<std::process::ChildStdout> = None;
    for (i, mut st) in stages.into_iter().enumerate() {
        if st.quiet {
            st.cmd.stderr(Stdio::null());
        }
        let mut feed_bytes = None;
        if i == 0 {
            match first_input.take().unwrap() {
                Input::Inherit => {}
                Input::Bytes(b) => {
                    st.cmd.stdin(Stdio::piped());
                    feed_bytes = Some(b);
                }
                Input::File(f) => {
                    st.cmd.stdin(Stdio::from(f));
                }
                Input::Failed => {
                    codes[0] = Some(1);
                    prev = Some(Stdio::null());
                    continue;
                }
            }
        } else {
            st.cmd.stdin(prev.take().unwrap_or_else(Stdio::null));
        }
        let last = i + 1 == n;
        if last {
            match output.take().unwrap() {
                Output::Inherit => {}
                Output::Capture => {
                    st.cmd.stdout(Stdio::piped());
                }
                Output::File(f) => {
                    st.cmd.stdout(Stdio::from(f));
                }
            }
        } else {
            st.cmd.stdout(Stdio::piped());
        }
        match st.cmd.spawn() {
            Ok(mut ch) => {
                if let Some(b) = feed_bytes {
                    if let Some(si) = ch.stdin.take() {
                        feeder = Some(writer(si, b));
                    }
                }
                if !last {
                    prev = ch.stdout.take().map(Stdio::from);
                } else {
                    last_out = ch.stdout.take();
                }
                children.push((i, ch));
            }
            Err(e) => {
                codes[i] = Some(not_started(st.cmd.get_program(), &e, st.quiet));
                prev = Some(Stdio::null());
            }
        }
    }
    let mut out = Vec::new();
    if let Some(mut so) = last_out {
        let _ = so.read_to_end(&mut out);
    }
    if let Some(w) = feeder {
        let _ = w.join();
    }
    for (i, mut ch) in children {
        codes[i] = Some(ch.wait().map(code).unwrap_or(1));
    }
    let st = codes.iter().rev().flatten().find(|&&c| c != 0).copied().unwrap_or(0);
    (st, out)
}

/// Where a subshell's output goes.
#[derive(Clone, Copy, PartialEq)]
pub enum SubOut {
    /// `$( ... )`: kept, and returned
    Capture,
    /// `>/dev/null`
    Null,
}

fn to_null(fd: libc::c_int) {
    unsafe {
        let n = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
        if n >= 0 {
            libc::dup2(n, fd);
            libc::close(n);
        }
    }
}

/// `$( f )` or `( f ) >/dev/null`: a part of this program that bash ran in
/// a subshell of its own, one that may end it (a die, errexit), run in a
/// fork so its end is only the subshell's. Its status (128 + the signal
/// for one a signal ended), and what it printed when captured, as `$(...)`
/// keeps it. `err_null`: its stderr to /dev/null. Called only where this
/// program runs no thread of its own.
pub fn subshell<F: FnOnce()>(f: F, out: SubOut, err_null: bool) -> (i32, Vec<u8>) {
    crate::common::flush();
    let _ = std::io::stderr().flush();
    let mut fds = [-1 as libc::c_int; 2];
    if out == SubOut::Capture && unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return (1, Vec::new());
    }
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        eprintln!("pulsar: fork: {}", std::io::Error::last_os_error());
        if fds[0] >= 0 {
            unsafe {
                libc::close(fds[0]);
                libc::close(fds[1]);
            }
        }
        return (1, Vec::new());
    }
    if pid == 0 {
        match out {
            SubOut::Capture => unsafe {
                libc::dup2(fds[1], 1);
                libc::close(fds[0]);
                libc::close(fds[1]);
            },
            SubOut::Null => to_null(1),
        }
        if err_null {
            to_null(2);
        }
        f();
        crate::common::exit(0)
    }
    let mut got = Vec::new();
    if out == SubOut::Capture {
        unsafe { libc::close(fds[1]) };
        let mut r = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(fds[0]) };
        let _ = r.read_to_end(&mut got);
    }
    let mut st: libc::c_int = 0;
    loop {
        let w = unsafe { libc::waitpid(pid, &mut st, 0) };
        if w == pid {
            break;
        }
        if w < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return (1, got);
        }
    }
    let code = if libc::WIFEXITED(st) { libc::WEXITSTATUS(st) } else { 128 + libc::WTERMSIG(st) };
    (code, if out == SubOut::Capture { trimmed_bytes(&got) } else { got })
}

/// `f >/dev/null`, run here: what `f` writes to stdout goes nowhere, and
/// stdout is back as it was after (an exit inside ends the program with
/// it still pointing nowhere, as bash's does).
pub fn stdout_null<T>(f: impl FnOnce() -> T) -> T {
    crate::common::flush();
    let saved = unsafe { libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 10) };
    if saved >= 0 {
        to_null(1);
    }
    let r = f();
    crate::common::flush();
    if saved >= 0 {
        unsafe {
            libc::dup2(saved, 1);
            libc::close(saved);
        }
    }
    r
}
