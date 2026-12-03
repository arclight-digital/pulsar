//! Running a command as the original's subprocess calls did: a name looked
//! up in PATH the way Python's _posixsubprocess does (each PATH entry tried
//! with execve, the first error that isn't "not there" reported), so a
//! stand-in with no #! line fails with "Exec format error" where execvp
//! would hand it to /bin/sh; only fds 0-2 passed on (close_fds); SIGPIPE
//! and SIGXFSZ back to their defaults; the signal mask this process started
//! with kept (Rust's spawn clears it); and a new session when asked
//! (start_new_session). A command that can't start is the OSError Python
//! raised, in its words.

use std::ffi::{CString, OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};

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

/// Why a command didn't run: the exception Python raised, as its last
/// traceback line (`line`) and as str() of it (`text`, what a caught one
/// shows in a notification).
#[derive(Debug)]
pub struct Raised {
    pub line: String,
    pub text: String,
}

impl Raised {
    pub fn new(class: &str, text: String) -> Raised {
        Raised { line: format!("{class}: {text}"), text }
    }
}

/// "[Errno 2] No such file or directory", as Python's OSError starts.
fn errno_text(errno: i32) -> String {
    let full = std::io::Error::from_raw_os_error(errno).to_string();
    let text = full.strip_suffix(&format!(" (os error {errno})")).unwrap_or(&full).to_string();
    format!("[Errno {errno}] {text}")
}

/// The OSError subclass Python raises for `errno`.
fn os_error_class(errno: i32) -> &'static str {
    match errno {
        libc::EPERM | libc::EACCES => "PermissionError",
        libc::ENOENT => "FileNotFoundError",
        libc::ENOTDIR => "NotADirectoryError",
        libc::EISDIR => "IsADirectoryError",
        libc::EAGAIN => "BlockingIOError",
        _ => "OSError",
    }
}

fn os_error(errno: i32, name: &OsStr) -> Raised {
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
    new_session: bool,
}

// only ever touched by the forked child, which has one thread
unsafe impl Send for Exec {}
unsafe impl Sync for Exec {}

impl Exec {
    fn exec(&self) -> std::io::Error {
        unsafe {
            if self.new_session {
                libc::setsid();
            }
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

/// Start `argv` with these standard streams.
pub fn spawn(argv: &[&OsStr], stdin: Stdio, stdout: Stdio, stderr: Stdio, new_session: bool) -> Result<Child, Raised> {
    let nul = || Raised::new("ValueError", "embedded null byte".into());
    let to_c = |b: Vec<u8>| CString::new(b).map_err(|_| nul());
    let argv_c: Vec<CString> = argv.iter().map(|a| to_c(a.as_bytes().to_vec())).collect::<Result<_, _>>()?;
    let paths: Vec<CString> = candidates(argv[0].as_bytes()).into_iter().map(to_c).collect::<Result<_, _>>()?;
    let envp_c: Vec<CString> = std::env::vars_os()
        .map(|(k, v)| {
            let mut b = k.into_vec();
            b.push(b'=');
            b.extend(v.into_vec());
            to_c(b)
        })
        .collect::<Result<_, _>>()?;
    let mut argv_ptrs: Vec<_> = argv_c.iter().map(|c| c.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    let mut envp_ptrs: Vec<_> = envp_c.iter().map(|c| c.as_ptr()).collect();
    envp_ptrs.push(std::ptr::null());
    let exec = Exec {
        paths,
        _argv: argv_c,
        argv_ptrs,
        _envp: envp_c,
        envp_ptrs,
        mask: START_MASK.get().copied(),
        new_session,
    };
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

/// subprocess.run(argv, capture_output=True): stdin shared, both outputs
/// read to their end, then the exit.
pub fn capture(argv: &[&OsStr]) -> Result<Output, Raised> {
    let mut child = spawn(argv, Stdio::inherit(), Stdio::piped(), Stdio::piped(), false)?;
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
    Ok(Output { code, stdout, stderr })
}

/// subprocess.run(argv): everything shared; the exit code.
pub fn call(argv: &[&OsStr]) -> Result<i32, Raised> {
    let mut child = spawn(argv, Stdio::inherit(), Stdio::inherit(), Stdio::inherit(), false)?;
    Ok(child.wait().map(returncode).unwrap_or(-1))
}

/// subprocess.run(argv, input=input, check=True, stdout=DEVNULL,
/// stderr=DEVNULL): `input` written (a reader that leaves early is no
/// error), then the exit, which must be 0 (CalledProcessError).
pub fn feed(argv: &[&OsStr], input: &[u8]) -> Result<(), Raised> {
    let mut child = spawn(argv, Stdio::piped(), Stdio::null(), Stdio::null(), false)?;
    if let Some(mut w) = child.stdin.take() {
        let _ = w.write_all(input);
    }
    let code = child.wait().map(returncode).unwrap_or(-1);
    if code == 0 {
        return Ok(());
    }
    let list = format!("[{}]", argv.iter().map(|a| repr(&a.to_string_lossy())).collect::<Vec<_>>().join(", "));
    let text = if code < 0 {
        match signal_name(-code) {
            // 3.15 quotes the command here, and not for an exit status
            Some(n) => format!("Command '{list}' died with <Signals.{n}: {}>.", -code),
            None => format!("Command '{list}' died with unknown signal {}.", -code),
        }
    } else {
        format!("Command {list} returned non-zero exit status {code}.")
    };
    Err(Raised::new("subprocess.CalledProcessError", text))
}

/// Popen(argv, start_new_session=True), not waited for.
pub fn detach(argv: &[&OsStr]) -> Result<(), Raised> {
    spawn(argv, Stdio::inherit(), Stdio::inherit(), Stdio::inherit(), true).map(drop)
}

/// signal.Signals' name for a signal number on Linux.
fn signal_name(n: i32) -> Option<&'static str> {
    const NAMES: [&str; 31] = [
        "SIGHUP", "SIGINT", "SIGQUIT", "SIGILL", "SIGTRAP", "SIGABRT", "SIGBUS", "SIGFPE", "SIGKILL", "SIGUSR1", "SIGSEGV",
        "SIGUSR2", "SIGPIPE", "SIGALRM", "SIGTERM", "SIGSTKFLT", "SIGCHLD", "SIGCONT", "SIGSTOP", "SIGTSTP", "SIGTTIN",
        "SIGTTOU", "SIGURG", "SIGXCPU", "SIGXFSZ", "SIGVTALRM", "SIGPROF", "SIGWINCH", "SIGIO", "SIGPWR", "SIGSYS",
    ];
    match n {
        1..=31 => Some(NAMES[n as usize - 1]),
        34 => Some("SIGRTMIN"),
        64 => Some("SIGRTMAX"),
        _ => None,
    }
}

/// shutil.which(cmd): the first PATH entry where `cmd` exists, is
/// executable (access(2) X_OK) and is not a folder. No PATH is
/// confstr(CS_PATH), /bin:/usr/bin; an empty one finds nothing; an empty
/// entry is the current folder.
pub fn which(cmd: &str) -> Option<OsString> {
    let path = std::env::var_os("PATH").map(|p| p.into_vec()).unwrap_or_else(|| b"/bin:/usr/bin".to_vec());
    if path.is_empty() {
        return None;
    }
    let mut seen: Vec<&[u8]> = Vec::new();
    for dir in path.split(|&b| b == b':') {
        if seen.contains(&dir) {
            continue;
        }
        seen.push(dir);
        let mut p = dir.to_vec();
        if !p.is_empty() && !p.ends_with(b"/") {
            p.push(b'/');
        }
        p.extend_from_slice(cmd.as_bytes());
        let Ok(c) = CString::new(p.clone()) else { continue };
        let found = std::fs::metadata(OsStr::from_bytes(&p)).is_ok_and(|m| !m.is_dir())
            && unsafe { libc::access(c.as_ptr(), libc::F_OK | libc::X_OK) } == 0;
        if found {
            return Some(OsString::from_vec(p));
        }
    }
    None
}
