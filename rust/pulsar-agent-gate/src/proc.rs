//! Running git the way the original's subprocess.run(text=True,
//! capture_output=True) did: standard input inherited unless there is input
//! to give, both outputs captured and read as strict UTF-8, an optional
//! timeout after which the child is killed, and a return code that is minus
//! the signal for a child a signal ended.
//!
//! And what the original showed when something raised that nothing caught:
//! the last line of Python's traceback, "<exception>: <what>", built here as
//! Python builds it (an OSError's subclass from its errno, "[Errno N] text"
//! and the file it names; subprocess's own exceptions with the command's
//! repr).

use crate::py;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Where the original raised instead of returning: the last line of the
/// traceback it printed, exception and message.
#[derive(Debug)]
pub struct Raised(pub String);

/// OSError's subclass for an errno, as Python picks it.
fn os_error_class(errno: i32) -> &'static str {
    match errno {
        libc::EAGAIN | libc::EALREADY | libc::EINPROGRESS => "BlockingIOError",
        libc::ECHILD => "ChildProcessError",
        libc::EPIPE | libc::ESHUTDOWN => "BrokenPipeError",
        libc::ECONNABORTED => "ConnectionAbortedError",
        libc::ECONNREFUSED => "ConnectionRefusedError",
        libc::ECONNRESET => "ConnectionResetError",
        libc::EEXIST => "FileExistsError",
        libc::ENOENT => "FileNotFoundError",
        libc::EISDIR => "IsADirectoryError",
        libc::ENOTDIR => "NotADirectoryError",
        libc::EINTR => "InterruptedError",
        libc::EACCES | libc::EPERM => "PermissionError",
        libc::ESRCH => "ProcessLookupError",
        libc::ETIMEDOUT => "TimeoutError",
        _ => "OSError",
    }
}

/// strerror(errno), as "[Errno N] <this>" shows it.
pub fn strerror(errno: i32) -> String {
    let full = std::io::Error::from_raw_os_error(errno).to_string();
    full.strip_suffix(&format!(" (os error {errno})")).unwrap_or(&full).to_string()
}

/// str() of the OSError Python raised for this error: "[Errno N] text",
/// and ": 'file'" when the call named one.
pub fn os_text(e: &std::io::Error, filename: Option<&[u8]>) -> String {
    match e.raw_os_error() {
        Some(n) => {
            let mut s = format!("[Errno {n}] {}", strerror(n));
            if let Some(f) = filename {
                s.push_str(&format!(": {}", py::repr_bytes_str(f)));
            }
            s
        }
        None if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => "timed out".into(),
        None => e.to_string(),
    }
}

/// The traceback's last line for an OSError.
pub fn os_error(e: &std::io::Error, filename: Option<&[u8]>) -> Raised {
    let class = match e.raw_os_error() {
        Some(n) => os_error_class(n),
        None if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => "TimeoutError",
        None => "OSError",
    };
    Raised(format!("{class}: {}", os_text(e, filename)))
}

/// print(line, file=sys.stderr): a stderr that can't be written (the
/// reader gone) raised there, and so this fails.
pub fn say(line: &str) -> Result<(), Raised> {
    let mut e = std::io::stderr().lock();
    e.write_all(format!("{line}\n").as_bytes()).map_err(|e| os_error(&e, None))
}

pub fn returncode(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| -status.signal().unwrap_or(0))
}

/// Why the child could not start, as _posixsubprocess reports it: a chdir
/// to the working folder that fails names the folder, an exec that fails
/// names the program.
fn spawn_error(cmd: &Command, e: &std::io::Error) -> Raised {
    if let Some(dir) = cmd.get_current_dir() {
        let chdir = match std::fs::metadata(dir) {
            Err(e) => Some(e),
            Ok(m) if !m.is_dir() => Some(std::io::Error::from_raw_os_error(libc::ENOTDIR)),
            Ok(_) => {
                let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).unwrap_or_default();
                (unsafe { libc::access(c.as_ptr(), libc::X_OK) } != 0).then(std::io::Error::last_os_error)
            }
        };
        if let Some(ce) = chdir {
            return os_error(&ce, Some(dir.as_os_str().as_bytes()));
        }
    }
    os_error(e, Some(cmd.get_program().as_bytes()))
}

pub fn run(mut cmd: Command, input: Option<&[u8]>, timeout: Option<Duration>) -> Result<Out, Raised> {
    let shown = describe(&cmd);
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::inherit() });
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Err(spawn_error(&cmd, &e)),
    };
    if let Some(data) = input {
        let mut w = child.stdin.take().unwrap();
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = w.write_all(&data);
        });
    }
    // both outputs read to their end, then the exit waited for, all within
    // the timeout (communicate(timeout=)): a child that exits while
    // something it started holds its output open still times out
    let (tx, rx) = std::sync::mpsc::channel();
    for (i, mut pipe) in [
        (0, Box::new(child.stdout.take().unwrap()) as Box<dyn Read + Send>),
        (1, Box::new(child.stderr.take().unwrap())),
    ] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = pipe.read_to_end(&mut b);
            let _ = tx.send((i, b));
        });
    }
    drop(tx);
    let deadline = timeout.map(|t| Instant::now() + t);
    let timed_out = |child: &mut std::process::Child| {
        // as subprocess.run: kill, wait for it (not for what it started),
        // then raise
        let _ = child.kill();
        let _ = child.wait();
        timeout_expired(&shown, timeout.unwrap())
    };
    let mut outs = [Vec::new(), Vec::new()];
    for _ in 0..2 {
        let got = match deadline {
            None => rx.recv().ok(),
            Some(d) => match rx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                Ok(v) => Some(v),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return Err(timed_out(&mut child)),
                Err(_) => None,
            },
        };
        if let Some((i, b)) = got {
            outs[i] = b;
        }
    }
    let status = match deadline {
        None => child.wait().map_err(|e| os_error(&e, None))?,
        Some(d) => loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() >= d => return Err(timed_out(&mut child)),
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => return Err(os_error(&e, None)),
            }
        },
    };
    let [stdout, stderr] = outs;
    // stdout is decoded first, then stderr
    let stdout = crate::py::text(&stdout).ok_or_else(|| Raised(py::decode_error(&stdout)))?;
    let stderr = crate::py::text(&stderr).ok_or_else(|| Raised(py::decode_error(&stderr)))?;
    Ok(Out { code: returncode(status), stdout, stderr })
}

fn timeout_expired(shown: &str, t: Duration) -> Raised {
    Raised(format!("subprocess.TimeoutExpired: Command '{shown}' timed out after {} seconds", t.as_secs()))
}

/// repr() of the command's argument list, as subprocess's exceptions show it.
fn describe(cmd: &Command) -> String {
    let mut v = vec![py::repr_bytes_str(cmd.get_program().as_bytes())];
    v.extend(cmd.get_args().map(|a| py::repr_bytes_str(a.as_bytes())));
    format!("[{}]", v.join(", "))
}

/// signal.Signals(n) as repr() shows it, for CalledProcessError's "died
/// with".
fn signal_repr(n: i32) -> Option<String> {
    let name = match n {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        10 => "SIGUSR1",
        11 => "SIGSEGV",
        12 => "SIGUSR2",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        16 => "SIGSTKFLT",
        17 => "SIGCHLD",
        18 => "SIGCONT",
        19 => "SIGSTOP",
        20 => "SIGTSTP",
        21 => "SIGTTIN",
        22 => "SIGTTOU",
        23 => "SIGURG",
        24 => "SIGXCPU",
        25 => "SIGXFSZ",
        26 => "SIGVTALRM",
        27 => "SIGPROF",
        28 => "SIGWINCH",
        29 => "SIGIO",
        30 => "SIGPWR",
        31 => "SIGSYS",
        34 => "SIGRTMIN",
        64 => "SIGRTMAX",
        _ => return None,
    };
    Some(format!("<Signals.{name}: {n}>"))
}

/// git with these arguments, in `cwd` (the process's own when None).
pub fn git_cmd<S: AsRef<OsStr>>(args: &[S], cwd: Option<&Path>) -> Command {
    let mut c = Command::new("git");
    c.args(args);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    c
}

/// git(..., check=False)
pub fn git<S: AsRef<OsStr>>(args: &[S], cwd: Option<&Path>) -> Result<Out, Raised> {
    run(git_cmd(args, cwd), None, None)
}

/// git(..., check=False, timeout=secs)
pub fn git_timeout<S: AsRef<OsStr>>(args: &[S], cwd: Option<&Path>, secs: u64) -> Result<Out, Raised> {
    run(git_cmd(args, cwd), None, Some(Duration::from_secs(secs)))
}

/// git(...) with check=True: a nonzero exit raised CalledProcessError.
pub fn git_check<S: AsRef<OsStr>>(args: &[S], cwd: Option<&Path>) -> Result<Out, Raised> {
    let cmd = git_cmd(args, cwd);
    let shown = describe(&cmd);
    let out = run(cmd, None, None)?;
    if out.code > 0 {
        return Err(Raised(format!(
            "subprocess.CalledProcessError: Command '{shown}' returned non-zero exit status {}.",
            out.code
        )));
    }
    if out.code < 0 {
        let how = signal_repr(-out.code).unwrap_or_else(|| format!("unknown signal {}", -out.code));
        return Err(Raised(format!("subprocess.CalledProcessError: Command '{shown}' died with {how}.")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_working_folder_is_named_as_python_names_it() {
        let r = run(git_cmd(&["status"], Some(Path::new("/nonexistent-pag"))), None, None).unwrap_err();
        assert_eq!(r.0, "FileNotFoundError: [Errno 2] No such file or directory: '/nonexistent-pag'");
        let mut c = Command::new("/nonexistent-pag-git");
        c.arg("x");
        let r = run(c, None, None).unwrap_err();
        assert_eq!(r.0, "FileNotFoundError: [Errno 2] No such file or directory: '/nonexistent-pag-git'");
    }

    #[test]
    fn subprocess_exceptions_show_the_command_as_a_list() {
        let c = git_cmd(&["ls-remote", "--", "it's"], None);
        let shown = describe(&c);
        assert_eq!(shown, r#"['git', 'ls-remote', '--', "it's"]"#);
        assert_eq!(
            timeout_expired(&shown, Duration::from_secs(60)).0,
            r#"subprocess.TimeoutExpired: Command '['git', 'ls-remote', '--', "it's"]' timed out after 60 seconds"#
        );
        assert_eq!(signal_repr(9).as_deref(), Some("<Signals.SIGKILL: 9>"));
    }

    #[test]
    fn os_errors_take_pythons_subclass_names() {
        let e = std::io::Error::from_raw_os_error(libc::ECONNRESET);
        assert_eq!(os_error(&e, None).0, "ConnectionResetError: [Errno 104] Connection reset by peer");
        let e = std::io::Error::from_raw_os_error(libc::EISDIR);
        assert_eq!(os_error(&e, Some(b"/t")).0, "IsADirectoryError: [Errno 21] Is a directory: '/t'");
        let e = std::io::Error::from_raw_os_error(libc::EIO);
        assert_eq!(os_error(&e, None).0, "OSError: [Errno 5] Input/output error");
    }
}
