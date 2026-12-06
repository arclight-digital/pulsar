//! Running lsblk and systemd-repart (std::process::Command), and the
//! signals that stop this program: Ctrl-C (SIGINT), and SIGTERM and SIGHUP,
//! which is how pulsar-install-system stops it.
//!
//! A command's output is read on threads of its own, so a stop ends the
//! wait at once even while something the command started still holds its
//! pipe open. On a stop the command is killed (SIGKILL) and waited for
//! before this returns: nothing is left running, and above all not a
//! systemd-repart that is writing. Only then does this program end, by the
//! signal that stopped it.

use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::Duration;

/// The signal that has come to stop this program, 0 for none.
static STOPPED_BY: AtomicI32 = AtomicI32::new(0);

/// From here on SIGINT, SIGTERM and SIGHUP are noticed (interrupted()) and
/// no longer end the program by themselves (signal-hook installs the
/// handler). Not one that was ignored at start: it stays ignored.
pub fn catch_interrupt() {
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: sigaction only reading the disposition. signal-hook has
        // no call that reads one, and it would catch a signal that was ignored.
        let ignored = unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(sig, std::ptr::null(), &mut old) != 0 || old.sa_sigaction == libc::SIG_IGN
        };
        if ignored {
            continue;
        }
        // the first one is the one it ends by, which signal-hook's flags
        // (the last one stored) do not keep.
        // SAFETY: the handler only stores to an atomic, which a signal
        // handler may do.
        let _ = unsafe {
            signal_hook::low_level::register(sig, move || {
                let _ = STOPPED_BY.compare_exchange(0, sig, SeqCst, SeqCst);
            })
        };
    }
}

/// Whether a signal to stop has come.
pub fn interrupted() -> bool {
    STOPPED_BY.load(SeqCst) != 0
}

/// What stopped it, for the line on stderr.
pub fn stopped_by() -> &'static str {
    match STOPPED_BY.load(SeqCst) {
        libc::SIGTERM => "stopped by SIGTERM",
        libc::SIGHUP => "stopped by SIGHUP",
        _ => "interrupted",
    }
}

/// End the program by the signal that stopped it, so whoever waits sees it.
pub fn die_of_interrupt() -> ! {
    let sig = match STOPPED_BY.load(SeqCst) {
        0 => libc::SIGINT,
        sig => sig,
    };
    let _ = signal_hook::low_level::emulate_default_handler(sig);
    std::process::exit(128 + sig)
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
