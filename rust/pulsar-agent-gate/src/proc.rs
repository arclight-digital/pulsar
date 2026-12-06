//! Running git: standard input inherited unless there is input to give,
//! both outputs captured and read as UTF-8 (output that isn't stops the
//! command: what git says here decides what is pushed), an optional timeout
//! after which the child is killed, and a code that is minus the signal for
//! a child a signal ended.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// What ends the command: one line for stderr, and status 1.
#[derive(Debug)]
pub struct Failed(pub String);

/// An I/O error, with the file or thing it was about when there is one.
pub fn os_error(e: &std::io::Error, what: Option<&OsStr>) -> Failed {
    match what {
        Some(w) => Failed(format!("{}: {e}", w.to_string_lossy())),
        None => Failed(e.to_string()),
    }
}

/// A line on stderr. A stderr that can't be written (the reader gone)
/// fails the command.
pub fn say(line: &str) -> Result<(), Failed> {
    let mut e = std::io::stderr().lock();
    e.write_all(format!("{line}\n").as_bytes()).map_err(|e| os_error(&e, None))
}

/// The exit status, or minus the signal that ended the child.
pub fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| -status.signal().unwrap_or(0))
}

/// The command line, for a message.
fn describe(cmd: &Command) -> String {
    let mut v = vec![cmd.get_program().to_string_lossy().into_owned()];
    v.extend(cmd.get_args().map(|a| a.to_string_lossy().into_owned()));
    v.join(" ")
}

pub fn run(mut cmd: Command, input: Option<&[u8]>, timeout: Option<Duration>) -> Result<Out, Failed> {
    let shown = describe(&cmd);
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::inherit() });
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        // a working folder that can't be entered is named, not the command
        match cmd.get_current_dir().and_then(|d| Some((d, std::fs::metadata(d).err()?))) {
            Some((d, why)) => os_error(&why, Some(d.as_os_str())),
            None => Failed(format!("{shown}: {e}")),
        }
    })?;
    if let Some(data) = input {
        let mut w = child.stdin.take().unwrap();
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = w.write_all(&data);
        });
    }
    // both outputs read to their end, then the exit waited for, all within
    // the timeout: a child that exits while something it started holds its
    // output open still times out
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
        // kill, wait for it (not for what it started), then fail
        let _ = child.kill();
        let _ = child.wait();
        Failed(format!("{shown}: timed out after {} seconds", timeout.unwrap().as_secs()))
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
    let text = |b: Vec<u8>| String::from_utf8(b).map_err(|_| Failed(format!("{shown}: its output is not UTF-8")));
    Ok(Out { code: exit_code(status), stdout: text(stdout)?, stderr: text(stderr)? })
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

/// git, whatever its exit status
pub fn git<S: AsRef<OsStr>>(args: &[S], cwd: Option<&Path>) -> Result<Out, Failed> {
    run(git_cmd(args, cwd), None, None)
}

/// git, killed after `secs`
pub fn git_timeout<S: AsRef<OsStr>>(args: &[S], cwd: Option<&Path>, secs: u64) -> Result<Out, Failed> {
    run(git_cmd(args, cwd), None, Some(Duration::from_secs(secs)))
}

/// git, where anything but exit 0 fails the command
pub fn git_check<S: AsRef<OsStr>>(args: &[S], cwd: Option<&Path>) -> Result<Out, Failed> {
    let cmd = git_cmd(args, cwd);
    let shown = describe(&cmd);
    let out = run(cmd, None, None)?;
    match out.code {
        0 => Ok(out),
        n if n > 0 => Err(Failed(format!("{shown}: exit status {n}"))),
        n => Err(Failed(format!("{shown}: ended by signal {}", -n))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_cant_start_names_itself() {
        let r = run(Command::new("/nonexistent-pag"), None, None).unwrap_err();
        assert_eq!(r.0, "/nonexistent-pag: No such file or directory (os error 2)");
    }

    #[test]
    fn a_working_folder_that_is_not_there_is_named() {
        let r = run(git_cmd(&["status"], Some(Path::new("/nonexistent-pag"))), None, None).unwrap_err();
        assert_eq!(r.0, "/nonexistent-pag: No such file or directory (os error 2)");
    }

    #[test]
    fn output_that_is_not_utf8_fails() {
        let mut c = Command::new("printf");
        c.arg(r"\377");
        assert_eq!(run(c, None, None).unwrap_err().0, r"printf \377: its output is not UTF-8");
    }

    #[test]
    fn a_timeout_kills_and_says_so() {
        let mut c = Command::new("sleep");
        c.arg("5");
        let r = run(c, None, Some(Duration::from_millis(50))).unwrap_err();
        assert_eq!(r.0, "sleep 5: timed out after 0 seconds");
    }
}
