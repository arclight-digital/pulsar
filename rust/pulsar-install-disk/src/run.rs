//! Running lsblk and systemd-repart (std::process::Command), and Ctrl-C.
//!
//! A command's output is read on threads of its own, so a Ctrl-C ends the
//! wait at once even while something the command started still holds its
//! pipe open. On Ctrl-C the command is killed (SIGKILL) and waited for
//! before this returns: nothing is left running, and above all not a
//! systemd-repart that is writing.

use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::Duration;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPTED.store(true, SeqCst);
}

/// From here on, Ctrl-C is noticed (interrupted()) and no longer ends the
/// program by itself. Not when SIGINT was ignored at start: it stays
/// ignored.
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

/// End the program as Ctrl-C does: by SIGINT, so whoever waits sees it.
pub fn die_of_interrupt() -> ! {
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        libc::raise(libc::SIGINT);
    }
    std::process::exit(128 + libc::SIGINT)
}

/// Why a command gave no result.
pub enum Stop {
    Interrupt,
    /// it could not be started, or its output could not be read
    Io(io::Error),
}

pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    /// empty unless captured
    pub stderr: Vec<u8>,
}

type Pipe = Receiver<io::Result<Vec<u8>>>;

fn reader(pipe: Option<impl Read + Send + 'static>) -> Option<Pipe> {
    let mut pipe = pipe?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut got = Vec::new();
        let _ = tx.send(pipe.read_to_end(&mut got).map(|_| got));
    });
    Some(rx)
}

fn kill(child: &mut Child) -> Stop {
    let _ = child.kill();
    let _ = child.wait();
    Stop::Interrupt
}

const LOOK: Duration = Duration::from_millis(10);

fn collect(rx: Option<Pipe>, child: &mut Child) -> Result<Vec<u8>, Stop> {
    let Some(rx) = rx else { return Ok(Vec::new()) };
    loop {
        match rx.recv_timeout(LOOK) {
            Ok(got) => return got.map_err(Stop::Io),
            Err(RecvTimeoutError::Timeout) if interrupted() => return Err(kill(child)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(Stop::Io(io::Error::other("the reader ended early"))),
        }
    }
}

/// Run the command to its end: stdin shared, stdout captured, stderr
/// captured too or shared (`capture_stderr` false), so a command's log
/// reaches the caller as it goes.
pub fn run(cmd: &mut Command, capture_stderr: bool) -> Result<Output, Stop> {
    if interrupted() {
        return Err(Stop::Interrupt);
    }
    cmd.stdin(Stdio::inherit()).stdout(Stdio::piped()).stderr(if capture_stderr { Stdio::piped() } else { Stdio::inherit() });
    let mut child = cmd.spawn().map_err(Stop::Io)?;
    let (out, err) = (reader(child.stdout.take()), reader(child.stderr.take()));
    let stdout = collect(out, &mut child)?;
    let stderr = collect(err, &mut child)?;
    loop {
        match child.try_wait() {
            Ok(Some(_)) if interrupted() => return Err(Stop::Interrupt),
            Ok(Some(status)) => return Ok(Output { status, stdout, stderr }),
            Ok(None) if interrupted() => return Err(kill(&mut child)),
            Ok(None) => std::thread::sleep(LOOK),
            Err(e) => {
                let _ = child.kill();
                return Err(Stop::Io(e));
            }
        }
    }
}
