//! run_detached(argv): subprocess.Popen(argv, start_new_session=True,
//! stdin, stdout and stderr all DEVNULL), not waited for. The name is
//! looked up in PATH the way Python's _posixsubprocess does (each PATH
//! entry tried with execve, the first error that isn't "not there"
//! reported), so a stand-in with no #! line fails with "Exec format error"
//! where execvp would hand it to /bin/sh; only fds 0-2 passed on
//! (close_fds); SIGPIPE and SIGXFSZ back to their defaults; the signal mask
//! this process started with kept. A command that can't start is the
//! OSError Python raised, in its words. Trimmed from rust/pulsar-screen's
//! run.rs.

use std::ffi::{CString, OsStr};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// The signal mask this process started with, given to each child.
static START_MASK: std::sync::OnceLock<libc::sigset_t> = std::sync::OnceLock::new();

pub fn remember_signal_mask() {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        if libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut set) == 0 {
            let _ = START_MASK.set(set);
        }
    }
}

/// "[Errno 2] No such file or directory: 'wl-copy'", str() of the OSError.
fn os_error(errno: i32, name: &OsStr) -> String {
    let shown = pulsar_menu::pyjson::py_repr_str(&String::from_utf8_lossy(name.as_bytes()));
    format!("[Errno {errno}] {}: {shown}", pulsar_menu::py::strerror(errno))
}

/// Where Python would look for `exe`: itself when it has a slash, else each
/// PATH entry joined to it (os.get_exec_path: /bin:/usr/bin without a PATH).
fn candidates(exe: &[u8]) -> Vec<Vec<u8>> {
    if exe.contains(&b'/') {
        return vec![exe.to_vec()];
    }
    let path = std::env::var_os("PATH").map(|p| p.into_vec()).unwrap_or_else(|| b"/bin:/usr/bin".to_vec());
    path.split(|&b| b == b':')
        .map(|dir| {
            let mut p = dir.to_vec();
            if !p.is_empty() && !p.ends_with(b"/") {
                p.push(b'/');
            }
            p.extend_from_slice(exe);
            p
        })
        .collect()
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
            libc::setsid();
            if let Some(mask) = &self.mask {
                libc::pthread_sigmask(libc::SIG_SETMASK, mask, std::ptr::null_mut());
            }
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

/// Start `argv` in a session of its own, its streams on /dev/null. Err is
/// str() of what Popen raised.
pub fn run_detached(argv: &[String]) -> Result<(), String> {
    let Some(first) = argv.first() else { return Err("list index out of range".into()) };
    let nul = || "embedded null byte".to_string();
    let to_c = |b: Vec<u8>| CString::new(b).map_err(|_| nul());
    let argv_c: Vec<CString> = argv.iter().map(|a| to_c(a.as_bytes().to_vec())).collect::<Result<_, _>>()?;
    let paths: Vec<CString> = candidates(first.as_bytes()).into_iter().map(to_c).collect::<Result<_, _>>()?;
    let envp_c: Vec<CString> = std::env::vars_os()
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
    let exec = Exec { paths, _argv: argv_c, argv_ptrs, _envp: envp_c, envp_ptrs, mask: START_MASK.get().copied() };
    let mut cmd = Command::new(first);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(move || Err(exec.exec()));
    }
    match cmd.spawn() {
        // not waited for, as the original's Popen was not
        Ok(_child) => Ok(()),
        Err(e) => Err(os_error(e.raw_os_error().unwrap_or(0), OsStr::new(first))),
    }
}
