//! Running the pulsar CLI as the original's subprocess.run did: the CLI
//! found the way Python finds it (a name without a slash looked up in PATH,
//! each candidate tried in turn, the first error that isn't "not there"
//! reported), its stdin this server's own, only fds 0-2 passed on, SIGPIPE
//! and SIGXFSZ back to default, the caller's signal mask kept, and its
//! output read as strict UTF-8 with newlines translated. execve is called
//! directly, so a CLI with no #! line fails with "Exec format error" as it
//! did, where execvp would hand it to /bin/sh.

use crate::json::Value;
use crate::pystr::PyStr;
use std::ffi::{CString, OsStr, OsString};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// subprocess.run's timeout here.
const TIMEOUT_SECS: u64 = 300;

/// The CLI running now, if any, for the Ctrl-C handler to kill as Python did.
pub static CHILD: AtomicI32 = AtomicI32::new(0);

/// The signal mask this process started with, restored in each child
/// (Python's children keep it; Rust's spawn clears it).
static START_MASK: std::sync::OnceLock<libc::sigset_t> = std::sync::OnceLock::new();

pub fn remember_signal_mask() {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        if libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut set) == 0 {
            let _ = START_MASK.set(set);
        }
    }
}

/// "[Errno 2] No such file or directory", as Python's OSError starts.
pub fn errno_text(errno: i32) -> String {
    let full = std::io::Error::from_raw_os_error(errno).to_string();
    let text = full.strip_suffix(&format!(" (os error {errno})")).unwrap_or(&full).to_string();
    format!("[Errno {errno}] {text}")
}

/// An OSError's last traceback line, "ConnectionResetError: [Errno 104]
/// Connection reset by peer": the subclass Python raises for that errno.
pub fn os_error(errno: i32) -> String {
    let name = match errno {
        libc::EPERM | libc::EACCES => "PermissionError",
        libc::ENOENT => "FileNotFoundError",
        libc::ESRCH => "ProcessLookupError",
        libc::EINTR => "InterruptedError",
        libc::ECHILD => "ChildProcessError",
        libc::EAGAIN | libc::EALREADY | libc::EINPROGRESS => "BlockingIOError",
        libc::EEXIST => "FileExistsError",
        libc::ENOTDIR => "NotADirectoryError",
        libc::EISDIR => "IsADirectoryError",
        libc::EPIPE | libc::ESHUTDOWN => "BrokenPipeError",
        libc::ECONNABORTED => "ConnectionAbortedError",
        libc::ECONNRESET => "ConnectionResetError",
        libc::ETIMEDOUT => "TimeoutError",
        libc::ECONNREFUSED => "ConnectionRefusedError",
        _ => "OSError",
    };
    format!("{name}: {}", errno_text(errno))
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
            // close_fds=True: nothing past stderr reaches the CLI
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
            // the first error that wasn't "not there", as Python reports
            std::io::Error::from_raw_os_error(if saved != 0 { saved } else { last })
        }
    }
}

/// Where Python would look for `exe`: itself when it has a slash, else each
/// PATH entry joined to it (os.get_exec_path, os.path.join).
fn candidates(exe: &[u8]) -> Vec<Vec<u8>> {
    if exe.contains(&b'/') {
        return vec![exe.to_vec()];
    }
    let path = std::env::var_os("PATH").map(|p| p.into_vec()).unwrap_or_else(|| b"/bin:/usr/bin".to_vec());
    path.split(|&b| b == b':')
        .map(|dir| {
            let mut p = dir.to_vec();
            if p.is_empty() {
                // "" joins to the bare name: relative to the current folder
                p.extend_from_slice(exe);
                return p;
            }
            if !p.ends_with(b"/") {
                p.push(b'/');
            }
            p.extend_from_slice(exe);
            p
        })
        .collect()
}

/// subprocess.run([cli, *args], capture_output=True, text=True, timeout=300,
/// env=dict(os.environ, NO_COLOR="1", **env)), as the original's run():
/// Ok((text, is_error)), with text the stripped stdout or else stderr, and
/// a CLI that can't start or times out an answer with is_error. Err is
/// what Python raised past run(): an argument that isn't a str, holds a
/// NUL or a surrogate, or output that isn't UTF-8.
pub fn run(cli: &OsStr, args: &[Value], ok_codes: &[i32], env: Option<(&str, &PyStr)>) -> Result<(PyStr, bool), PyStr> {
    run_for(cli, args, ok_codes, env, TIMEOUT_SECS)
}

/// run() with the timeout given (the tests' one is short).
pub fn run_for(
    cli: &OsStr,
    args: &[Value],
    ok_codes: &[i32],
    env: Option<(&str, &PyStr)>,
    timeout_secs: u64,
) -> Result<(PyStr, bool), PyStr> {
    let cli_str = PyStr::decode_escape(cli.as_bytes());
    let mut argv = vec![cli.as_bytes().to_vec()];
    let mut shown = vec![cli_str.clone()];
    for a in args {
        match a {
            Value::Str(s) => {
                argv.push(s.fsencode()?);
                shown.push(s.clone());
            }
            other => {
                return Err(PyStr::from(format!(
                    "expected str, bytes or os.PathLike object, not {}",
                    crate::json::type_name(other)
                )))
            }
        }
    }
    let mut envp: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let mut put = |k: &str, v: OsString| match envp.iter_mut().find(|(n, _)| n == k) {
        Some(slot) => slot.1 = v,
        None => envp.push((OsString::from(k), v)),
    };
    put("NO_COLOR", OsString::from("1"));
    if let Some((k, v)) = env {
        put(k, OsString::from_vec(v.utf8()));
    }
    let could_not = |e: String| -> Result<(PyStr, bool), PyStr> { Ok((PyStr::from("could not run pulsar: ").plus(&PyStr::from(e)), true)) };
    let to_c = |b: Vec<u8>| CString::new(b).map_err(|_| PyStr::from("embedded null byte"));
    let paths: Vec<CString> = candidates(cli.as_bytes()).into_iter().map(to_c).collect::<Result<_, _>>()?;
    let argv_c: Vec<CString> = argv.into_iter().map(to_c).collect::<Result<_, _>>()?;
    let envp_c: Vec<CString> = envp
        .into_iter()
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
    };
    let mut cmd = Command::new(OsStr::from_bytes(cli.as_bytes()));
    cmd.stdin(Stdio::inherit()).stdout(Stdio::piped()).stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(move || Err(exec.exec()));
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let errno = e.raw_os_error().unwrap_or(0);
            return could_not(format!("{}: {}", errno_text(errno), cli_str.repr()));
        }
    };
    let pid = child.id() as i32;
    CHILD.store(pid, Ordering::SeqCst);
    // as files over the pipe ends, so both sit in one array
    let pipes = [
        std::fs::File::from(std::os::fd::OwnedFd::from(child.stdout.take().unwrap())),
        std::fs::File::from(std::os::fd::OwnedFd::from(child.stderr.take().unwrap())),
    ];
    let fds = [pipes[0].as_raw_fd(), pipes[1].as_raw_fd()];
    let (stx, srx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = stx.send(child.wait());
    });
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let left = || deadline.saturating_duration_since(Instant::now());
    // the output to its end first (both pipes read as they fill, as
    // communicate() did), then the exit, all within the timeout
    let mut out: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
    let mut open = [true, true];
    let mut timed_out = false;
    while open.iter().any(|&o| o) {
        let wait = left();
        if wait.is_zero() {
            timed_out = true;
            break;
        }
        let mut polled: Vec<libc::pollfd> = (0..2)
            .filter(|&i| open[i])
            .map(|i| libc::pollfd { fd: fds[i], events: libc::POLLIN, revents: 0 })
            .collect();
        let ms = wait.as_millis().clamp(1, i32::MAX as u128) as i32;
        let n = unsafe { libc::poll(polled.as_mut_ptr(), polled.len() as libc::nfds_t, ms) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        for p in polled.iter().filter(|p| p.revents != 0) {
            let i = if p.fd == fds[0] { 0 } else { 1 };
            let mut buf = [0u8; 32768];
            match (&pipes[i]).read(&mut buf) {
                Ok(0) => open[i] = false,
                Ok(n) => out[i].extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => open[i] = false,
            }
        }
    }
    let status = if timed_out {
        None
    } else {
        match srx.recv_timeout(left()) {
            Ok(st) => Some(st),
            Err(_) => {
                timed_out = true;
                None
            }
        }
    };
    if timed_out {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        let _ = srx.recv();
        CHILD.store(0, Ordering::SeqCst);
        // closed as Popen's `with` closed them: whatever still holds the
        // other ends (a grandchild) gets EPIPE on its next write
        drop(pipes);
        let list = format!("[{}]", shown.iter().map(|s| s.repr()).collect::<Vec<_>>().join(", "));
        return could_not(format!("Command '{list}' timed out after {timeout_secs} seconds"));
    }
    CHILD.store(0, Ordering::SeqCst);
    drop(pipes);
    let code = match status.unwrap() {
        Ok(st) => st.code().unwrap_or_else(|| -st.signal().unwrap_or(0)),
        Err(_) => -1,
    };
    let [stdout, stderr] = out;
    let stdout = PyStr::decode_strict(&stdout)?.universal_newlines();
    let stderr = PyStr::decode_strict(&stderr)?.universal_newlines();
    let text = stdout.strip();
    let text = if text.is_empty() { stderr.strip() } else { text };
    Ok((text, !ok_codes.contains(&code)))
}
