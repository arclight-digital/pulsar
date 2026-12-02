//! Running git the way the original's subprocess.run(text=True,
//! capture_output=True) did: standard input inherited unless there is input
//! to give, both outputs captured and read as strict UTF-8, an optional
//! timeout after which the child is killed, and a return code that is minus
//! the signal for a child a signal ended.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Where the original raised instead of returning: the command could not
/// start, ran past its timeout, or wrote what isn't UTF-8.
#[derive(Debug)]
pub struct Raised(pub String);

/// print(line, file=sys.stderr): a stderr that can't be written (the
/// reader gone) raised there, and so this fails.
pub fn say(line: &str) -> Result<(), Raised> {
    let mut e = std::io::stderr().lock();
    e.write_all(format!("{line}\n").as_bytes()).map_err(|e| Raised(e.to_string()))
}

pub fn returncode(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| -status.signal().unwrap_or(0))
}

pub fn run(mut cmd: Command, input: Option<&[u8]>, timeout: Option<Duration>) -> Result<Out, Raised> {
    let shown = describe(&cmd);
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::inherit() });
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| Raised(format!("{shown}: {e}")))?;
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
        Raised(format!("Command {shown} timed out after {} seconds", timeout.unwrap().as_secs()))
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
        None => child.wait().map_err(|e| Raised(format!("{shown}: {e}")))?,
        Some(d) => loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() >= d => return Err(timed_out(&mut child)),
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => return Err(Raised(format!("{shown}: {e}"))),
            }
        },
    };
    let [stdout, stderr] = outs;
    match (crate::py::text(&stdout), crate::py::text(&stderr)) {
        (Some(stdout), Some(stderr)) => Ok(Out { code: returncode(status), stdout, stderr }),
        _ => Err(Raised(format!("{shown}: its output is not UTF-8"))),
    }
}

fn describe(cmd: &Command) -> String {
    let mut v = vec![format!("'{}'", cmd.get_program().to_string_lossy())];
    v.extend(cmd.get_args().map(|a| format!("'{}'", a.to_string_lossy())));
    format!("[{}]", v.join(", "))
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
    if out.code != 0 {
        return Err(Raised(format!("Command {shown} returned non-zero exit status {}.", out.code)));
    }
    Ok(out)
}
