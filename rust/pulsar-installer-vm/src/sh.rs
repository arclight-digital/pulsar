//! What the scripts got from the shell: commands run as `set -euo pipefail`
//! ran them (a pipeline's status is its last failing command's), `exec`, and
//! the shell's own messages for a command it could not start.
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};

/// The message part of an OS error, as the shell prints it ("No such file
/// or directory", without Rust's "(os error 2)").
pub fn strerror(e: &io::Error) -> String {
    let s = e.to_string();
    match s.find(" (os error ") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// A status as the shell reports it: the exit code, or 128 + the signal.
pub fn code(s: ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

/// The shell's message and status for a command it could not start: 127
/// for one it can't find, 126 for one it can't run.
pub fn not_started(who: &str, prog: &OsStr, e: &io::Error) -> i32 {
    let prog = prog.to_string_lossy();
    if e.kind() == io::ErrorKind::NotFound {
        eprintln!("{who}: {prog}: command not found");
        127
    } else {
        eprintln!("{who}: {prog}: {}", strerror(e));
        126
    }
}

/// `exec PROG ARGS...`: replaces this process; on failure, the shell's
/// `exec: PROG: not found` (127) or its reason (126).
pub fn exec(who: &str, prog: &str, args: &[&OsStr]) -> i32 {
    let e = Command::new(prog).args(args).exec();
    if e.kind() == io::ErrorKind::NotFound {
        eprintln!("{who}: exec: {prog}: not found");
        127
    } else {
        eprintln!("{who}: exec: {prog}: cannot execute: {}", strerror(&e));
        126
    }
}

/// Text written to stdout now, before the next command writes to it.
pub fn out(bytes: &[u8]) {
    let mut o = io::stdout().lock();
    let _ = o.write_all(bytes);
    let _ = o.flush();
}

/// One command of a pipeline: what it was started as, or the status the
/// shell gave it when it couldn't start.
enum Stage {
    Running(Child),
    Failed(i32),
}

/// A pipeline under pipefail: each command's stdout feeds the next; the
/// first reads `stdin`, the last writes `stdout`, and every stderr is this
/// one's. Returns the last command's stdout when `stdout` is piped, and the
/// pipeline's status: the last nonzero one, else 0. A command that can't
/// start gets the shell's message and 127 or 126, and the next reads
/// nothing, as with the shell.
pub fn pipeline(who: &str, cmds: Vec<Command>, stdin: Stdio, stdout: Stdio) -> (i32, Vec<u8>) {
    let n = cmds.len();
    let mut stages = Vec::with_capacity(n);
    let mut input = Some(stdin);
    let mut last_out = Some(stdout);
    for (i, mut c) in cmds.into_iter().enumerate() {
        c.stdin(input.take().unwrap_or_else(Stdio::null));
        if i + 1 == n {
            c.stdout(last_out.take().unwrap_or_else(Stdio::inherit));
        } else {
            c.stdout(Stdio::piped());
        }
        match c.spawn() {
            Ok(mut child) => {
                if i + 1 < n {
                    input = child.stdout.take().map(Stdio::from);
                }
                stages.push(Stage::Running(child));
            }
            Err(e) => {
                stages.push(Stage::Failed(not_started(who, c.get_program(), &e)));
                input = Some(Stdio::null());
            }
        }
    }
    // the last command's output first: the others can't finish while it
    // waits to write it
    let mut captured = Vec::new();
    if let Some(Stage::Running(child)) = stages.last_mut() {
        if let Some(mut o) = child.stdout.take() {
            let _ = io::Read::read_to_end(&mut o, &mut captured);
        }
    }
    let mut status = 0;
    for st in stages {
        let s = match st {
            Stage::Running(mut child) => {
                match child.wait() {
                    Ok(s) => code(s),
                    Err(_) => 1,
                }
            }
            Stage::Failed(s) => s,
        };
        if s != 0 {
            status = s;
        }
    }
    (status, captured)
}

/// One command, stdin, stdout and stderr this one's: its status.
pub fn run(who: &str, mut c: Command) -> i32 {
    match c.status() {
        Ok(s) => code(s),
        Err(e) => not_started(who, c.get_program(), &e),
    }
}

/// A command builder: `cmd("sudo", &["mount", ...])`.
pub fn cmd<S: AsRef<OsStr>>(prog: &str, args: &[S]) -> Command {
    let mut c = Command::new(prog);
    c.args(args);
    c
}

/// `$(...)`: the output with its trailing newlines gone.
pub fn subst(mut b: Vec<u8>) -> Vec<u8> {
    while b.last() == Some(&b'\n') {
        b.pop();
    }
    b
}
