//! Running lsblk and systemd-repart as the original's subprocess.run did: a
//! name looked up in PATH the way Python's _posixsubprocess does (each PATH
//! entry tried with execve, the first error that isn't "not there"
//! reported), so a stand-in with no #! line fails with "Exec format error"
//! where execvp would hand it to /bin/sh; only fds 0-2 passed on
//! (close_fds); SIGPIPE and SIGXFSZ back to their defaults; the signal mask
//! this process started with kept (Rust's spawn clears it). A command that
//! can't start is the OSError Python raised, in its words. (From
//! pulsar-screen's, with the environment the original gave repart.)
//!
//! Ctrl-C, once catch_interrupt() is called, is Python's KeyboardInterrupt
//! as subprocess.run met it: the command being waited for gets 0.25 s to
//! end (it had the same Ctrl-C, in the same process group), then SIGKILL,
//! and the run returns KeyboardInterrupt. Not while the one pipe of a
//! stdout-only run (the write) is read: there it is SIGKILL at once.

use std::ffi::CString;
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};

use crate::json::Exc;
use crate::pystr::PyStr;

/// The signal mask this process started with, given to each child.
static START_MASK: std::sync::OnceLock<libc::sigset_t> = std::sync::OnceLock::new();

pub fn remember_signal_mask() {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        if libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut set) == 0 {
            let _ = START_MASK.set(set);
        }
    }
}

/// Keep Ctrl-C off this thread (blocked here), so it reaches the thread
/// that runs the commands and interrupts its wait.
pub fn keep_interrupt_off_this_thread() {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
}

/// This thread's signal mask back to the one the program started with.
pub fn restore_signal_mask() {
    if let Some(mask) = START_MASK.get() {
        unsafe {
            libc::pthread_sigmask(libc::SIG_SETMASK, mask, std::ptr::null_mut());
        }
    }
}

/// Why something stopped the run: an exception Python would have raised,
/// or Ctrl-C.
#[derive(Debug)]
pub enum Stop {
    Raised(Exc),
    Interrupt,
}

impl From<Exc> for Stop {
    fn from(e: Exc) -> Stop {
        Stop::Raised(e)
    }
}

/// "[Errno 2] No such file or directory", as Python's OSError starts.
pub fn errno_text(errno: i32) -> String {
    let full = std::io::Error::from_raw_os_error(errno).to_string();
    let text = full.strip_suffix(&format!(" (os error {errno})")).unwrap_or(&full).to_string();
    format!("[Errno {errno}] {text}")
}

/// The OSError subclass Python raises for `errno`.
pub fn os_error_class(errno: i32) -> &'static str {
    match errno {
        libc::EPERM | libc::EACCES => "PermissionError",
        libc::EPIPE => "BrokenPipeError",
        libc::ENOENT => "FileNotFoundError",
        libc::ENOTDIR => "NotADirectoryError",
        libc::EISDIR => "IsADirectoryError",
        libc::EEXIST => "FileExistsError",
        libc::EAGAIN => "BlockingIOError",
        libc::EINTR => "InterruptedError",
        libc::ECHILD => "ChildProcessError",
        libc::ESRCH => "ProcessLookupError",
        libc::ETIMEDOUT => "TimeoutError",
        libc::ECONNREFUSED => "ConnectionRefusedError",
        libc::ECONNRESET => "ConnectionResetError",
        libc::ECONNABORTED => "ConnectionAbortedError",
        _ => "OSError",
    }
}

/// OSError(errno, strerror, filename), as Python raised it for a path.
pub fn os_error(errno: i32, name: &PyStr) -> Exc {
    Exc::new(os_error_class(errno), format!("{}: {}", errno_text(errno), name.repr()))
}

/// Where Python would look for `exe`: itself when it has a slash, else each
/// PATH entry joined to it (os.get_exec_path: /bin:/usr/bin without a PATH).
fn candidates(exe: &[u8]) -> Vec<Vec<u8>> {
    if exe.contains(&b'/') {
        return vec![exe.to_vec()];
    }
    let path = std::env::var_os("PATH").map(|p| p.into_vec()).unwrap_or_else(|| b"/bin:/usr/bin".to_vec());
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

/// Start `argv` with these standard streams; `set_env`, when given, is the
/// one variable the original's env=dict(os.environ, NAME=value) set.
fn spawn(argv: &[Vec<u8>], set_env: Option<(&str, &str)>, stdout: Stdio, stderr: Stdio) -> Result<Child, Stop> {
    if interrupted() {
        return Err(Stop::Interrupt);
    }
    let nul = || Stop::Raised(Exc::new("ValueError", "embedded null byte"));
    let to_c = |b: Vec<u8>| CString::new(b).map_err(|_| nul());
    let argv_c: Vec<CString> = argv.iter().map(|a| to_c(a.clone())).collect::<Result<_, _>>()?;
    let paths: Vec<CString> = candidates(&argv[0]).into_iter().map(to_c).collect::<Result<_, _>>()?;
    let mut env: Vec<(Vec<u8>, Vec<u8>)> = std::env::vars_os().map(|(k, v)| (k.into_vec(), v.into_vec())).collect();
    if let Some((k, v)) = set_env {
        // a key already there keeps its place, as in a dict
        match env.iter_mut().find(|(ek, _)| ek == k.as_bytes()) {
            Some(slot) => slot.1 = v.as_bytes().to_vec(),
            None => env.push((k.as_bytes().to_vec(), v.as_bytes().to_vec())),
        }
    }
    let envp_c: Vec<CString> = env
        .into_iter()
        .map(|(mut k, v)| {
            k.push(b'=');
            k.extend(v);
            to_c(k)
        })
        .collect::<Result<_, _>>()?;
    let mut argv_ptrs: Vec<_> = argv_c.iter().map(|c| c.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    let mut envp_ptrs: Vec<_> = envp_c.iter().map(|c| c.as_ptr()).collect();
    envp_ptrs.push(std::ptr::null());
    let exec = Exec { paths, _argv: argv_c, argv_ptrs, _envp: envp_c, envp_ptrs, mask: START_MASK.get().copied() };
    let mut cmd = Command::new(std::ffi::OsStr::from_bytes(&argv[0]));
    cmd.stdin(Stdio::inherit()).stdout(stdout).stderr(stderr);
    unsafe {
        cmd.pre_exec(move || Err(exec.exec()));
    }
    cmd.spawn().map_err(|e| Stop::Raised(os_error(e.raw_os_error().unwrap_or(0), &PyStr::decode_escape(&argv[0]))))
}

/// A finished command: its exit code (minus the signal that killed it, as
/// Popen.returncode), and what it wrote where it was captured.
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn returncode(st: std::process::ExitStatus) -> i32 {
    st.code().unwrap_or_else(|| -st.signal().unwrap_or(0))
}

/// subprocess.run(argv, capture_output=True[, env=...]): stdin shared,
/// both outputs read to their end, then the exit.
pub fn capture(argv: &[Vec<u8>], set_env: Option<(&str, &str)>) -> Result<Output, Stop> {
    let child = spawn(argv, set_env, Stdio::piped(), Stdio::piped())?;
    communicate(child)
}

/// subprocess.run(argv, stdout=PIPE, env=...): stderr shared, so the
/// command's log reaches the caller as it goes; stdout read to its end.
pub fn capture_stdout(argv: &[Vec<u8>], set_env: Option<(&str, &str)>) -> Result<Output, Stop> {
    let child = spawn(argv, set_env, Stdio::piped(), Stdio::inherit())?;
    communicate(child)
}

/// A pipe from the command, read by its descriptor.
trait ReadFd: Read {
    fn fd(&self) -> i32;
}

impl<T: Read + std::os::fd::AsRawFd> ReadFd for T {
    fn fd(&self) -> i32 {
        self.as_raw_fd()
    }
}

/// Popen.communicate(), then the exit: the captured pipes read together
/// (poll, one thread) to their ends. Ctrl-C ends the reading at once, as
/// KeyboardInterrupt did, though something the command started still holds
/// a pipe open; the command itself is waited for (the handler has ended it).
///
/// With one pipe (stdout=PIPE, stderr shared), communicate() takes its
/// shortcut, self.stdout.read(), which has no KeyboardInterrupt handler:
/// Ctrl-C there reaches run()'s bare except, which kills the command at
/// once. Only once the pipe has ended, in the wait after it, does the
/// command get its 0.25 s.
fn communicate(mut child: Child) -> Result<Output, Stop> {
    let single = child.stdout.is_some() != child.stderr.is_some();
    if single {
        GRACE.store(false, SeqCst);
    }
    let waiting = Waiting::on(&child);
    // the open pipes: stdout's, then stderr's, each with what it gave
    let mut pipes: Vec<(Box<dyn ReadFd>, Vec<u8>, bool)> = Vec::new();
    if let Some(p) = child.stdout.take() {
        pipes.push((Box::new(p), Vec::new(), true));
    }
    if let Some(p) = child.stderr.take() {
        pipes.push((Box::new(p), Vec::new(), false));
    }
    let mut done: Vec<(Vec<u8>, bool)> = Vec::new();
    let mut buf = vec![0u8; 65536];
    while !pipes.is_empty() {
        // a Ctrl-C between one poll and the next counts as much as one in it
        if interrupted() {
            let _ = child.wait();
            drop(waiting);
            return Err(Stop::Interrupt);
        }
        let mut fds: Vec<libc::pollfd> =
            pipes.iter().map(|(p, _, _)| libc::pollfd { fd: p.fd(), events: libc::POLLIN, revents: 0 }).collect();
        let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if r < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                if interrupted() {
                    let _ = child.wait();
                    drop(waiting);
                    return Err(Stop::Interrupt);
                }
                continue;
            }
            break;
        }
        let mut i = 0;
        while i < pipes.len() {
            if fds[i].revents == 0 {
                i += 1;
                continue;
            }
            match pipes[i].0.read(&mut buf) {
                Ok(n) if n > 0 => {
                    pipes[i].1.extend_from_slice(&buf[..n]);
                    i += 1;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => i += 1,
                // the end (or a pipe that broke): this one is finished
                _ => {
                    let (_, got, is_out) = pipes.remove(i);
                    fds.remove(i);
                    done.push((got, is_out));
                }
            }
        }
    }
    // the pipe has ended: the wait after it has the grace again
    GRACE.store(true, SeqCst);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    for (got, is_out) in done.into_iter().chain(pipes.into_iter().map(|(_, g, o)| (g, o))) {
        if is_out {
            stdout = got;
        } else {
            stderr = got;
        }
    }
    let code = child.wait().map(returncode).unwrap_or(-1);
    waiting.done()?;
    Ok(Output { code, stdout, stderr })
}

// ---------------------------------------------------------------------------
// Ctrl-C. Python's SIGINT handler raises KeyboardInterrupt; subprocess.run,
// waiting for a command, catches it, waits up to 0.25 s for the command to
// end (it had the same Ctrl-C from the terminal), kills it (SIGKILL), waits
// for it and raises it again. Here the handler does the waiting and the
// killing, and the run that was waiting returns KeyboardInterrupt.
// ---------------------------------------------------------------------------

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
/// The command being waited for, 0 for none.
static CHILD: AtomicI32 = AtomicI32::new(0);
/// Whether that command gets its 0.25 s (see communicate).
static GRACE: AtomicBool = AtomicBool::new(true);

extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPTED.store(true, SeqCst);
    let pid = CHILD.load(SeqCst);
    if pid <= 0 {
        return;
    }
    unsafe {
        let errno = *libc::__errno_location();
        // 25 looks 10 ms apart; with no grace, none: SIGKILL at once
        let looks = if GRACE.load(SeqCst) { 25 } else { 0 };
        let mut ended = false;
        for _ in 0..looks {
            // ended (or already reaped), without reaping it
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let r = libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT);
            if r != 0 || info.si_pid() != 0 {
                ended = true;
                break;
            }
            let ts = libc::timespec { tv_sec: 0, tv_nsec: 10_000_000 };
            libc::nanosleep(&ts, std::ptr::null_mut());
        }
        if !ended {
            libc::kill(pid, libc::SIGKILL);
        }
        *libc::__errno_location() = errno;
    }
}

/// From here on, Ctrl-C is KeyboardInterrupt. Not when SIGINT was ignored
/// at start: Python leaves it ignored.
pub fn catch_interrupt() {
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old) != 0 || old.sa_sigaction == libc::SIG_IGN {
            return;
        }
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_sigint as extern "C" fn(libc::c_int) as libc::sighandler_t;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
    }
}

/// Whether Ctrl-C has come.
pub fn interrupted() -> bool {
    INTERRUPTED.load(SeqCst)
}

/// Stop here if Ctrl-C has come (Python checks between its steps).
pub fn check_interrupt() -> Result<(), Stop> {
    if interrupted() {
        Err(Stop::Interrupt)
    } else {
        Ok(())
    }
}

/// A command being waited for, for the handler to end.
struct Waiting;

impl Waiting {
    fn on(child: &Child) -> Waiting {
        let pid = child.id() as i32;
        CHILD.store(pid, SeqCst);
        // Ctrl-C between its start and here: the handler didn't know it
        if interrupted() {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        Waiting
    }

    /// Waited for: KeyboardInterrupt if Ctrl-C came meanwhile.
    fn done(self) -> Result<(), Stop> {
        drop(self);
        check_interrupt()
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        CHILD.store(0, SeqCst);
        GRACE.store(true, SeqCst);
    }
}

/// How the original ended on KeyboardInterrupt: the traceback (its last
/// line here), the flush of stdout at exit, then SIGINT at its default, to
/// itself, so whoever waits sees it killed by SIGINT.
pub fn die_of_interrupt() -> ! {
    let _ = crate::out::eprint_bytes(b"KeyboardInterrupt\n");
    crate::out::flush_at_exit();
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        libc::raise(libc::SIGINT);
    }
    // as Python does when the signal doesn't end it
    std::process::exit(128 + libc::SIGINT)
}
