//! Running a command as the original's subprocess.run calls did: a name
//! looked up in PATH the way Python's _posixsubprocess does (each PATH entry
//! tried with execve, the first error that isn't "not there" reported), so a
//! stand-in with no #! line fails with "Exec format error" where execvp
//! would hand it to /bin/sh; only fds 0-2 passed on (close_fds); SIGPIPE
//! and SIGXFSZ back to their defaults; the signal mask this process started
//! with kept (Rust's spawn clears it). A command that can't start is the
//! OSError Python raised, in its words.
//!
//! Ctrl-C, once catch_interrupt() is called, is Python's KeyboardInterrupt
//! as subprocess.run met it: the command being waited for gets 0.25 s to
//! end (it had the same Ctrl-C, in the same process group), then SIGKILL,
//! and the run returns KeyboardInterrupt.
//!
//! Copied from rust/pulsar-screen/src/run.rs (the parts this program uses,
//! and an environment override for one command).

use std::ffi::{CString, OsStr};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};

use crate::pystr::repr;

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

/// An exception the original didn't catch: its traceback's last line.
#[derive(Debug)]
pub struct Raised {
    pub line: String,
    /// KeyboardInterrupt
    pub interrupt: bool,
}

impl Raised {
    pub fn new(class: &str, text: String) -> Raised {
        Raised { line: format!("{class}: {text}"), interrupt: false }
    }

    pub fn interrupt() -> Raised {
        Raised { line: "KeyboardInterrupt".into(), interrupt: true }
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
        libc::EEXIST => "FileExistsError",
        libc::ENOTDIR => "NotADirectoryError",
        libc::EISDIR => "IsADirectoryError",
        libc::EAGAIN => "BlockingIOError",
        _ => "OSError",
    }
}

/// The OSError for a call on `name`: "[Errno 2] No such file or directory: 'x'".
pub fn os_error(errno: i32, name: &OsStr) -> Raised {
    let shown = repr(&String::from_utf8_lossy(name.as_bytes()));
    Raised::new(os_error_class(errno), format!("{}: {shown}", errno_text(errno)))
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

/// Start `argv` with these standard streams, its environment this one's
/// with `env_set` (name, value) put in (dict(os.environ, NAME=value): a name
/// already there keeps its place).
fn spawn(argv: &[&OsStr], env_set: Option<(&str, &str)>, stdin: Stdio, stdout: Stdio, stderr: Stdio) -> Result<Child, Raised> {
    if interrupted() {
        return Err(Raised::interrupt());
    }
    let nul = || Raised::new("ValueError", "embedded null byte".into());
    let to_c = |b: Vec<u8>| CString::new(b).map_err(|_| nul());
    let argv_c: Vec<CString> = argv.iter().map(|a| to_c(a.as_bytes().to_vec())).collect::<Result<_, _>>()?;
    let paths: Vec<CString> = candidates(argv[0].as_bytes()).into_iter().map(to_c).collect::<Result<_, _>>()?;
    let mut env: Vec<(Vec<u8>, Vec<u8>)> = std::env::vars_os().map(|(k, v)| (k.into_vec(), v.into_vec())).collect();
    if let Some((name, value)) = env_set {
        match env.iter_mut().find(|(k, _)| k == name.as_bytes()) {
            Some(slot) => slot.1 = value.as_bytes().to_vec(),
            None => env.push((name.as_bytes().to_vec(), value.as_bytes().to_vec())),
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
    let mut cmd = Command::new(argv[0]);
    cmd.stdin(stdin).stdout(stdout).stderr(stderr);
    unsafe {
        cmd.pre_exec(move || Err(exec.exec()));
    }
    cmd.spawn().map_err(|e| os_error(e.raw_os_error().unwrap_or(0), argv[0]))
}

/// A finished command: its exit code (minus the signal that killed it, as
/// Popen.returncode), and what it wrote.
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn returncode(st: std::process::ExitStatus) -> i32 {
    st.code().unwrap_or_else(|| -st.signal().unwrap_or(0))
}

/// subprocess.run(argv, capture_output=True[, env=...]): stdin shared, both
/// outputs read to their end, then the exit.
pub fn capture(argv: &[&OsStr], env_set: Option<(&str, &str)>) -> Result<Output, Raised> {
    let mut child = spawn(argv, env_set, Stdio::inherit(), Stdio::piped(), Stdio::piped())?;
    let waiting = Waiting::on(&child);
    let mut err_pipe = child.stderr.take().unwrap();
    let err_reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err_pipe.read_to_end(&mut b);
        b
    });
    let mut stdout = Vec::new();
    let _ = child.stdout.take().unwrap().read_to_end(&mut stdout);
    let stderr = err_reader.join().unwrap_or_default();
    let code = child.wait().map(returncode).unwrap_or(-1);
    waiting.done()?;
    Ok(Output { code, stdout, stderr })
}

/// subprocess.run(argv, stderr=subprocess.DEVNULL): stdin and stdout
/// shared; the exit code.
pub fn call_quiet(argv: &[&OsStr]) -> Result<i32, Raised> {
    let mut child = spawn(argv, None, Stdio::inherit(), Stdio::inherit(), Stdio::null())?;
    let waiting = Waiting::on(&child);
    let code = child.wait().map(returncode).unwrap_or(-1);
    waiting.done()?;
    Ok(code)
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

extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPTED.store(true, SeqCst);
    let pid = CHILD.load(SeqCst);
    if pid <= 0 {
        return;
    }
    unsafe {
        let errno = *libc::__errno_location();
        let mut ended = false;
        for _ in 0..25 {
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

/// KeyboardInterrupt if Ctrl-C has come: the original could be stopped
/// between any two steps; here between the program's own steps.
pub fn check_interrupt() -> Result<(), Raised> {
    if interrupted() { Err(Raised::interrupt()) } else { Ok(()) }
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
    fn done(self) -> Result<(), Raised> {
        drop(self);
        check_interrupt()
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        CHILD.store(0, SeqCst);
    }
}

/// How the original ended on KeyboardInterrupt: stdout flushed, the
/// traceback (its last line here), the flush of stdout at exit, then SIGINT
/// at its default, to itself, so whoever waits sees it killed by SIGINT.
pub fn die_of_interrupt() -> ! {
    crate::out::flush_held();
    let _ = crate::out::eprint("KeyboardInterrupt");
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
