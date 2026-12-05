//! Running commands as the bash did: by name through PATH, an exit status
//! of 128 + the signal for one a signal ended, "command not found" (127)
//! or the reason (126) for one that couldn't start, a command
//! substitution's output with its trailing newlines (and any NUL) dropped,
//! and pipelines whose status is pipefail's: the last stage that failed.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};

/// An exit status as $? has it.
pub fn code(st: ExitStatus) -> i32 {
    match st.code() {
        Some(c) => c,
        None => 128 + st.signal().unwrap_or(0),
    }
}

/// bash's words and status for a command that couldn't start: "command
/// not found" (127) for a name it looked up in PATH, the reason for a path
/// that isn't there (127) or can't be run (126).
pub fn not_started_words(name: &OsStr, e: &std::io::Error) -> (String, i32) {
    match e.kind() {
        std::io::ErrorKind::NotFound if !name.as_encoded_bytes().contains(&b'/') => ("command not found".to_string(), 127),
        std::io::ErrorKind::NotFound => (crate::common::strerror(e), 127),
        _ => (crate::common::strerror(e), 126),
    }
}

/// The status, and bash's words on stderr, for a command that couldn't
/// start. `quiet` when its stderr went to /dev/null in the original.
pub fn not_started(name: &OsStr, e: &std::io::Error, quiet: bool) -> i32 {
    let (msg, st) = not_started_words(name, e);
    // a file it found but couldn't run is named by the path it found
    let n = match (st, found_in_path(name)) {
        (126, Some(p)) => p,
        _ => name.to_string_lossy().into_owned(),
    };
    if !quiet {
        eprintln!("pulsar: {n}: {msg}");
    }
    st
}

/// Where bash's PATH search lands for a name with no slash: the first
/// executable file in a PATH folder, else the first file of that name that
/// isn't a folder (which it then fails to run).
fn found_in_path(name: &OsStr) -> Option<String> {
    let n = name.to_string_lossy();
    if n.contains('/') {
        return None;
    }
    crate::common::path_search(&n)
}

/// Runs a command with stdio as set on it; its status.
pub fn status(c: &mut Command) -> i32 {
    status_q(c, false)
}

/// Like status, the command's stderr thrown away (`2>/dev/null`, which
/// covers bash's own complaint about a command it can't start, too).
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

/// `$(cmd)`: its status and its output as a command substitution keeps it.
/// stderr as set on the command (inherited unless the caller said otherwise).
pub fn subst(c: &mut Command, input: Option<&[u8]>, quiet: bool) -> (i32, String) {
    let (st, out) = capture(c, input, quiet);
    (st, subst_text(&out))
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
/// the writing, not this program: bash's writer (a printf in a pipeline, a
/// here-string) is a process apart, or a write that gets EPIPE, and bash
/// goes on. So SIGPIPE is blocked in that thread, and the one its write
/// raised is taken off it; the program's own stdout still dies of SIGPIPE
/// as bash does.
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
/// early is an error there, as it is for bash's own writer, not the end of
/// the program); the set, to take a pending one off.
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
/// its own (writer), then closed: a here-string's, a `<(...)`'s.
pub fn fed(data: Vec<u8>) -> (std::os::fd::OwnedFd, std::thread::JoinHandle<()>) {
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        eprintln!("pulsar: pipe error: {}", crate::common::strerror(&std::io::Error::last_os_error()));
        crate::common::exit(1);
    }
    let r = unsafe { std::os::fd::OwnedFd::from_raw_fd(fds[0]) };
    let w = unsafe { File::from_raw_fd(fds[1]) };
    (r, writer(w, data))
}

/// bash's warning for a `$(...)` whose output held a NUL byte, which it
/// drops: once per substitution, on the shell's own stderr (a `2>/dev/null`
/// inside the substitution doesn't silence it). For the groups that print
/// it; see subst_text.
pub fn warn_nul(out: &[u8]) {
    if out.contains(&0) {
        crate::common::flush();
        eprintln!("pulsar: warning: command substitution: ignored null byte in input");
    }
}

/// `$(cmd)` as subst has it, with bash's warning for a NUL in the output.
pub fn subst_warn(c: &mut Command, input: Option<&[u8]>, quiet: bool) -> (i32, String) {
    let (st, out) = capture(c, input, quiet);
    warn_nul(&out);
    (st, subst_text(&out))
}

/// subst_text with bash's warning for a NUL in the output.
pub fn subst_text_warn(out: &[u8]) -> String {
    warn_nul(out);
    subst_text(out)
}

/// What `$(...)` makes of output: trailing newlines gone, NUL bytes dropped.
pub fn subst_text(out: &[u8]) -> String {
    String::from_utf8_lossy(&subst_bytes(out)).into_owned()
}

/// subst_text's bytes, for what is kept as bytes (paths, names).
pub use pulsar_core::sh::subst_bytes;

/// subst_bytes with bash's warning for a NUL in the output.
pub fn subst_bytes_warn(out: &[u8]) -> Vec<u8> {
    warn_nul(out);
    subst_bytes(out)
}

/// Where a pipeline's input comes from.
pub enum Input {
    Inherit,
    Bytes(Vec<u8>),
    File(File),
    /// a `< file` that could not be opened: the first stage never ran
    /// (status 1); bash said why on stderr
    Failed,
}

/// Where its output goes.
pub enum Output {
    Inherit,
    Capture,
    File(File),
}

/// One stage: the command, and whether its stderr went to /dev/null.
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

/// `a | b | c` under pipefail: the status of the last stage that failed
/// (0 if none), and what the last stage printed when captured. A stage
/// that can't start is a failed stage with no output, as in bash; the
/// others still run.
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
        eprintln!("pulsar: fork: {}", crate::common::strerror(&std::io::Error::last_os_error()));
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
    (code, if out == SubOut::Capture { subst_bytes(&got) } else { got })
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
