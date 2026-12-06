//! The signing itself: the module written to module.ko in a folder of its
//! own (the tempfile crate: mode 0700, in $TMPDIR or /tmp, removed when the
//! request is done), then
//!
//!     <sign-file> -d <hash> <key> <cert> <dir>/module.ko
//!
//! run by tokio::process::Command, and <dir>/module.ko.p7s read back.
//! sign-file -d writes the detached signature and leaves the module alone.
//!
//! sign-file has 60 seconds to exit and close its stderr; past that it is
//! killed and the request fails.
//!
//! What went wrong, for the log: the stderr of a sign-file that failed, or
//! one line saying why (an error from the system, sign-file taking more
//! than 60 seconds, "no detached signature at ...", "... not DER").

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::time::timeout;

use crate::Config;

pub enum SignError {
    /// sign-file ran and failed: its stderr
    Called(Vec<u8>),
    /// anything else: why
    Other(String),
}

/// At most four modules signed at once; a flood waits instead of each
/// starting a sign-file of its own.
pub static SIGNING: Semaphore = Semaphore::const_new(4);

/// How long sign-file may take.
const LIMIT: Duration = Duration::from_secs(60);

/// sign-file -d on `module`: Ok(()) when it exits 0, Called(its stderr)
/// for any other end.
async fn run(cfg: &Config, hash_algo: &str, module: &Path) -> Result<(), SignError> {
    let child = Command::new(crate::os(&cfg.sign_file))
        .arg("-d")
        .arg(hash_algo)
        .arg(crate::os(&cfg.key))
        .arg(crate::os(&cfg.cert))
        .arg(module)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| SignError::Other(format!("can't start sign-file: {e}")))?;
    // dropped at the limit, which kills it
    match timeout(LIMIT, child.wait_with_output()).await {
        Err(_) => Err(SignError::Other("sign-file took more than 60 seconds".into())),
        Ok(Err(e)) => Err(SignError::Other(format!("can't wait for sign-file: {e}"))),
        Ok(Ok(ended)) if ended.status.success() => Ok(()),
        Ok(Ok(ended)) => Err(SignError::Called(ended.stderr)),
    }
}

/// The detached DER signature of `module`.
pub async fn sign(cfg: &Config, module: Vec<u8>, hash_algo: &str) -> Result<Vec<u8>, SignError> {
    let other = |e: std::io::Error| SignError::Other(e.to_string());
    // off the thread that serves every connection: a module is up to
    // PULSAR_SIGNER_MAX_MB to write
    let dir = tokio::task::spawn_blocking(move || {
        let dir = tempfile::Builder::new().permissions(std::fs::Permissions::from_mode(0o700)).tempdir()?;
        std::fs::write(dir.path().join("module.ko"), module)?;
        Ok(dir)
    })
    .await
    .map_err(|e| SignError::Other(e.to_string()))?
    .map_err(other)?;
    run(cfg, hash_algo, &dir.path().join("module.ko")).await?;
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
