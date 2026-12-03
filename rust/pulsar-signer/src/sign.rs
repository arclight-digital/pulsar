//! The signing itself, as the original's _sign did it: the module written
//! to module.ko in a tempfile.TemporaryDirectory(), then
//!
//!     <sign-file> -d <hash> <key> <cert> <dir>/module.ko
//!
//! run as subprocess.run(check=True, capture_output=True, timeout=60) runs
//! it, and <dir>/module.ko.p7s read back. sign-file -d writes the detached
//! signature and leaves the module alone.
//!
//! The command starts as Python's _posixsubprocess starts one: a name with
//! no slash looked up in PATH (/bin:/usr/bin without one) by trying each
//! entry with execve, the first error that isn't "not there" the one
//! reported; only fds 0-2 passed on; SIGPIPE and SIGXFSZ back to their
//! defaults; stdin this process's own. Its output is read until both pipes
//! end and it is waited for, all within 60 seconds of the start; past that
//! it is killed and waited for, and the request fails with TimeoutExpired.
//!
//! What went wrong is the original's words: the stderr of a sign-file that
//! failed, or the repr() of the exception (an OSError, TimeoutExpired,
//! "no detached signature at ...", "... not DER").

use std::ffi::CString;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::py::{self, Unit};
use crate::Config;

pub enum SignError {
    /// sign-file ran and failed (CalledProcessError): its stderr
    Called(Vec<u8>),
    /// anything else: repr() of the exception
    Other(String),
}

/// threading.BoundedSemaphore(4): at most four modules signed at once; a
/// flood waits instead of each holding its body and a sign-file of its own.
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

const TMP_MAX: usize = 10000;
const NAME_CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";

/// tempfile's _RandomNameSequence: eight of its characters.
fn random_name() -> String {
    let mut bytes = [0u8; 8];
    unsafe {
        libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0);
    }
    bytes.iter().map(|&b| char::from(NAME_CHARS[b as usize % NAME_CHARS.len()])).collect()
}

fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut p = dir.to_vec();
    if !p.is_empty() && !p.ends_with(b"/") {
        p.push(b'/');
    }
    p.extend_from_slice(name);
    p
}

/// tempfile.gettempdir(), worked out on first use and kept once found.
static TEMPDIR: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// tempfile._get_default_tempdir: the first of $TMPDIR, $TEMP, $TMP, /tmp,
/// /var/tmp, /usr/tmp and the working folder that takes a test file.
fn gettempdir() -> Result<Vec<u8>, SignError> {
    let mut held = TEMPDIR.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = held.as_ref() {
        return Ok(d.clone());
    }
    let mut dirlist: Vec<Vec<u8>> = Vec::new();
    for var in ["TMPDIR", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            dirlist.push(v.as_bytes().to_vec());
        }
    }
    for d in ["/tmp", "/var/tmp", "/usr/tmp"] {
        dirlist.push(d.as_bytes().to_vec());
    }
    dirlist.push(std::env::current_dir().map(|d| d.as_os_str().as_bytes().to_vec()).unwrap_or_else(|_| b".".to_vec()));
    for dir in &dirlist {
        let dir = if dir == b"." { dir.clone() } else { py::abspath(dir) };
        for _ in 0..TMP_MAX {
            let file = join(&dir, random_name().as_bytes());
            let made = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(crate::os(&file));
            match made {
                Ok(mut f) => {
                    let wrote = std::io::Write::write_all(&mut f, b"blat");
                    drop(f);
                    let gone = std::fs::remove_file(crate::os(&file));
                    if wrote.is_ok() && gone.is_ok() {
                        *held = Some(dir.clone());
                        return Ok(dir);
                    }
                    break;
                }
                Err(e) if e.raw_os_error() == Some(libc::EEXIST) => continue,
                Err(_) => break,
            }
        }
    }
    let list: Vec<String> = dirlist.iter().map(|d| py::repr_bytes(d)).collect();
    let msg = format!("No usable temporary directory found in [{}]", list.join(", "));
    Err(SignError::Other(format!("FileNotFoundError({}, {})", libc::ENOENT, py::repr(&msg))))
}

/// tempfile.mkdtemp(): a new folder, mode 0700, named tmp + 8 characters.
fn mkdtemp() -> Result<Vec<u8>, SignError> {
    let dir = gettempdir()?;
    for _ in 0..TMP_MAX {
        let file = join(&dir, format!("tmp{}", random_name()).as_bytes());
        match std::fs::DirBuilder::new().mode(0o700).create(crate::os(&file)) {
            Ok(()) => return Ok(py::abspath(&file)),
            Err(e) if e.raw_os_error() == Some(libc::EEXIST) => continue,
            Err(e) => return Err(other_os(&e)),
        }
    }
    Err(SignError::Other(format!(
        "FileExistsError({}, {})",
        libc::EEXIST,
        py::repr("No usable temporary directory name found")
    )))
}

fn other_os(e: &std::io::Error) -> SignError {
    SignError::Other(py::os_repr(py::errno_of(e)))
}

/// What the child is given, made before the fork: nothing is allocated
/// after it.
struct Exec {
    paths: Vec<CString>,
    _argv: Vec<CString>,
    argv_ptrs: Vec<*const libc::c_char>,
    _envp: Vec<CString>,
    envp_ptrs: Vec<*const libc::c_char>,
}

// only ever touched by the forked child, which has one thread
unsafe impl Send for Exec {}
unsafe impl Sync for Exec {}

impl Exec {
    fn exec(&self) -> std::io::Error {
        unsafe {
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

/// Where Python looks for `exe`: itself when it has a slash, else each
/// PATH entry joined to it (os.get_exec_path: /bin:/usr/bin without PATH).
fn candidates(exe: &[u8]) -> Vec<Vec<u8>> {
    if exe.contains(&b'/') {
        return vec![exe.to_vec()];
    }
    let path = std::env::var_os("PATH").map_or_else(|| b"/bin:/usr/bin".to_vec(), |p| p.as_bytes().to_vec());
    path.split(|&b| b == b':').map(|dir| if dir.is_empty() { exe.to_vec() } else { join(dir, exe) }).collect()
}

/// subprocess.run(argv, check=True, capture_output=True, timeout=60):
/// Ok(()) for status 0, Called(stderr) for any other.
fn run(argv: &[Vec<u8>]) -> Result<(), SignError> {
    let c = |b: &[u8]| CString::new(b.to_vec()).map_err(|_| SignError::Other(format!("ValueError({})", py::repr("embedded null byte"))));
    let argv_c: Vec<CString> = argv.iter().map(|a| c(a)).collect::<Result<_, _>>()?;
    let paths: Vec<CString> = candidates(&argv[0]).iter().map(|p| c(p)).collect::<Result<_, _>>()?;
    let envp_c: Vec<CString> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let mut b = k.as_bytes().to_vec();
            b.push(b'=');
            b.extend_from_slice(v.as_bytes());
            CString::new(b).ok()
        })
        .collect();
    let mut argv_ptrs: Vec<_> = argv_c.iter().map(|a| a.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    let mut envp_ptrs: Vec<_> = envp_c.iter().map(|a| a.as_ptr()).collect();
    envp_ptrs.push(std::ptr::null());
    let exec = Exec { paths, _argv: argv_c, argv_ptrs, _envp: envp_c, envp_ptrs };
    let mut cmd = Command::new(crate::os(&argv[0]));
    cmd.stdin(Stdio::inherit()).stdout(Stdio::piped()).stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(move || Err(exec.exec()));
    }
    let mut child = cmd.spawn().map_err(|e| other_os(&e))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let timeout = || {
        let shown: Vec<String> = argv.iter().map(|a| py::repr_bytes(a)).collect();
        SignError::Other(format!("TimeoutExpired([{}], 60)", shown.join(", ")))
    };

    // communicate(): both pipes read to their end, within the deadline
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let mut stderr = Vec::new();
    let mut ended_in_time = true;
    while out.is_some() || err.is_some() {
        let mut fds: Vec<libc::pollfd> = Vec::new();
        for p in [out.as_ref().map(|o| o.as_raw_fd()), err.as_ref().map(|e| e.as_raw_fd())].into_iter().flatten() {
            fds.push(libc::pollfd { fd: p, events: libc::POLLIN, revents: 0 });
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            ended_in_time = false;
            break;
        }
        let ms = left.as_millis().clamp(1, i32::MAX as u128) as i32;
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if n <= 0 {
            continue;
        }
        let mut buf = [0u8; 32768];
        for f in &fds {
            if f.revents == 0 {
                continue;
            }
            if out.as_ref().map(|o| o.as_raw_fd()) == Some(f.fd) {
                match out.as_mut().unwrap().read(&mut buf) {
                    Ok(0) | Err(_) => out = None,
                    Ok(_) => {}
                }
            } else if err.as_ref().map(|e| e.as_raw_fd()) == Some(f.fd) {
                match err.as_mut().unwrap().read(&mut buf) {
                    Ok(0) | Err(_) => err = None,
                    Ok(k) => stderr.extend_from_slice(&buf[..k]),
                }
            }
        }
    }
    // then wait(timeout=what is left), polling as Popen.wait does
    let mut status = None;
    if ended_in_time {
        let mut delay = Duration::from_micros(500);
        loop {
            if let Ok(Some(st)) = child.try_wait() {
                status = Some(st);
                break;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(delay.min(left));
            delay = (delay * 2).min(Duration::from_millis(50));
        }
    }
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(timeout());
    };
    let code = status.code().unwrap_or_else(|| -status.signal().unwrap_or(0));
    if code != 0 {
        return Err(SignError::Called(stderr));
    }
    Ok(())
}

fn inner(tmp: &[u8], module: &[u8], hash_algo: &str, cfg: &Config) -> Result<Vec<u8>, SignError> {
    let path = py::pathlib_str(&join(tmp, b"module.ko"));
    std::fs::write(crate::os(&path), module).map_err(|e| other_os(&e))?;
    run(&[cfg.sign_file.clone(), b"-d".to_vec(), hash_algo.as_bytes().to_vec(), cfg.key.clone(), cfg.cert.clone(), path.clone()])?;
    let mut sig = path;
    sig.extend_from_slice(b".p7s");
    if std::fs::metadata(crate::os(&sig)).is_err() {
        let mut msg: Vec<Unit> = "no detached signature at ".chars().map(Unit::C).collect();
        msg.extend(py::units(&sig));
        return Err(SignError::Other(format!("FileNotFoundError({})", py::repr_units(&msg))));
    }
    std::fs::read(crate::os(&sig)).map_err(|e| other_os(&e))
}

/// shutil.rmtree as TemporaryDirectory's cleanup runs it: a part it may
/// not remove is made writable and tried again; one already gone is fine.
///
/// The folder itself replaced by a symbolic link (by sign-file, say) is
/// what rmtree's lstat/open/fstat check refuses: "Cannot call rmtree on a
/// symbolic link", the link left and the request failed, never the link
/// unlinked and the signature read through it handed out. A link that
/// leads nowhere fails the open with FileNotFoundError, which
/// TemporaryDirectory lets pass, and stays; one whose target can't be
/// opened is a PermissionError, and the clean-up's retry makes the target
/// 0700 and unlinks the link.
fn cleanup(dir: &[u8]) -> Result<(), SignError> {
    use std::os::unix::fs::PermissionsExt;
    let p = crate::os(dir);
    if std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
        return match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(p) {
            Ok(_) => Err(SignError::Other(format!("OSError({})", py::repr("Cannot call rmtree on a symbolic link")))),
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(libc::EACCES | libc::EPERM)) => {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).map_err(|e| other_os(&e))?;
                std::fs::remove_file(p).map_err(|e| other_os(&e))
            }
            Err(e) => Err(other_os(&e)),
        };
    }
    match std::fs::remove_dir_all(p) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(()),
        Err(_) => {
            fn open_up(p: &std::path::Path) {
                if let Ok(m) = std::fs::symlink_metadata(p) {
                    if m.is_dir() {
                        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700));
                        if let Ok(rd) = std::fs::read_dir(p) {
                            for e in rd.flatten() {
                                open_up(&e.path());
                            }
                        }
                    }
                }
            }
            open_up(std::path::Path::new(p));
            match std::fs::remove_dir_all(p) {
                Ok(()) => Ok(()),
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(()),
                Err(e) => Err(other_os(&e)),
            }
        }
    }
}

/// _sign(): the detached DER signature of `module`.
pub fn sign(cfg: &Config, module: &[u8], hash_algo: &str) -> Result<Vec<u8>, SignError> {
    let tmp = mkdtemp()?;
    let got = inner(&tmp, module, hash_algo, cfg);
    let cleaned = cleanup(&tmp);
    let data = match (got, cleaned) {
        (_, Err(e)) => return Err(e),
        (Err(e), Ok(())) => return Err(e),
        (Ok(d), Ok(())) => d,
    };
    if !data.starts_with(b"\x30") {
        return Err(SignError::Other(format!("ValueError({})", py::repr("sign-file produced something that is not DER"))));
    }
    Ok(data)
}
