//! The signing itself: the module written to module.ko in a folder of its
//! own (the tempfile crate: mode 0700, in $TMPDIR or /tmp, removed when the
//! request is done), then
//!
//!     <sign-file> -d <hash> <key> <cert> <dir>/module.ko
//!
//! run by std::process::Command, and <dir>/module.ko.p7s read back.
//! sign-file -d writes the detached signature and leaves the module alone.
//!
//! sign-file has 60 seconds; past that it is killed and the request fails.
//!
//! What went wrong, for the log: the stderr of a sign-file that failed, or
//! one line saying why (an error from the system, sign-file taking more
//! than 60 seconds, "no detached signature at ...", "... not DER").

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::Config;

pub enum SignError {
    /// sign-file ran and failed: its stderr
    Called(Vec<u8>),
    /// anything else: why
    Other(String),
}

/// At most four modules signed at once; a flood waits instead of each
/// holding its body and a sign-file of its own. (std has no semaphore.)
pub struct Semaphore {
    free: Mutex<usize>,
    cv: Condvar,
}

pub struct Slot<'a>(&'a Semaphore);

impl Semaphore {
    pub const fn new(n: usize) -> Semaphore {
        Semaphore { free: Mutex::new(n), cv: Condvar::new() }
    }

    pub fn acquire(&self) -> Slot<'_> {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.cv.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
        Slot(self)
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.cv.notify_one();
    }
}

pub static SIGNING: Semaphore = Semaphore::new(4);

/// How long sign-file may take.
const LIMIT: Duration = Duration::from_secs(60);

/// sign-file -d on `module`: Ok(()) when it exits 0, Called(its stderr)
/// for any other end.
fn run(cfg: &Config, hash_algo: &str, module: &Path) -> Result<(), SignError> {
    let mut child = Command::new(crate::os(&cfg.sign_file))
        .arg("-d")
        .arg(hash_algo)
        .arg(crate::os(&cfg.key))
        .arg(crate::os(&cfg.cert))
        .arg(module)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| SignError::Other(format!("can't start sign-file: {e}")))?;
    let deadline = Instant::now() + LIMIT;
    // its stderr is read on a thread of its own, so a full pipe never
    // stalls it
    let mut pipe = child.stderr.take().expect("stderr is piped");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = pipe.read_to_end(&mut said);
        let _ = tx.send(said);
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SignError::Other("sign-file took more than 60 seconds".into()));
            }
        }
    };
    if status.success() {
        return Ok(());
    }
    // what it said; nothing if a program it started still holds the pipe
    // when the 60 seconds are over
    Err(SignError::Called(rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap_or_default()))
}

/// The detached DER signature of `module`.
pub fn sign(cfg: &Config, module: &[u8], hash_algo: &str) -> Result<Vec<u8>, SignError> {
    let other = |e: std::io::Error| SignError::Other(e.to_string());
    let dir = tempfile::Builder::new().permissions(std::fs::Permissions::from_mode(0o700)).tempdir().map_err(other)?;
    let path = dir.path().join("module.ko");
    std::fs::write(&path, module).map_err(other)?;
    run(cfg, hash_algo, &path)?;
    // a link where the folder was (sign-file's doing, say): a signature
    // read through it is not handed out
    if !dir.path().symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(SignError::Other(format!("{} is not the folder it was", dir.path().display())));
    }
    let sig = dir.path().join("module.ko.p7s");
    let data = match std::fs::read(&sig) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(SignError::Other(format!("no detached signature at {}", sig.display())));
        }
        Err(e) => return Err(other(e)),
    };
    dir.close().map_err(other)?;
    if !data.starts_with(b"\x30") {
        return Err(SignError::Other("sign-file produced something that is not DER".into()));
    }
    Ok(data)
}
