//! The system calls: the start-up (SIGXFSZ ignored, a UTF-8 LC_CTYPE for the
//! commands run), lsblk and `systemctl reboot`, the passphrase's file
//! the home directory, signal names, and the log's clock.

use std::ffi::CStr;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::{io_err, Error};

/// At start: SIGXFSZ ignored (a log that grows past RLIMIT_FSIZE is an
/// error, not the end), and a UTF-8 LC_CTYPE.
pub fn start() {
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
    }
    coerce_c_locale();
}

/// The backend has always been started this way (PEP 538): with LC_ALL unset or empty,
/// and LC_CTYPE's locale (by LC_CTYPE, then LANG) C, POSIX or one that
/// isn't there, LC_CTYPE=C.UTF-8 goes in the environment (the first of
/// C.UTF-8, C.utf8 and UTF-8 that setlocale takes and that has a codeset),
/// so every command run gets it. The locale is then put back to C; GTK
/// sets it from the environment when it starts.
/// Called before any thread starts. (From rust/pulsar-shortcuts/src/lib.rs.)
fn coerce_c_locale() {
    if std::env::var_os("LC_ALL").is_some_and(|v| !v.is_empty()) {
        return;
    }
    unsafe {
        let ctype = libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        if ctype.is_null() || CStr::from_ptr(ctype).to_bytes() == b"C" {
            for target in [c"C.UTF-8", c"C.utf8", c"UTF-8"] {
                if libc::setlocale(libc::LC_CTYPE, target.as_ptr()).is_null() {
                    continue;
                }
                let codeset = libc::nl_langinfo(libc::CODESET);
                if codeset.is_null() || *codeset == 0 {
                    continue;
                }
                std::env::set_var("LC_CTYPE", target.to_str().unwrap_or("C.UTF-8"));
                break;
            }
        }
        libc::setlocale(libc::LC_CTYPE, c"C".as_ptr());
    }
}

/// The home directory the password database gives this user.
pub fn passwd_home() -> Option<String> {
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        let mut buf = vec![0 as libc::c_char; 16384];
        if libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) != 0 || out.is_null() {
            return None;
        }
        if pw.pw_dir.is_null() {
            return None;
        }
        Some(String::from_utf8_lossy(CStr::from_ptr(pw.pw_dir).to_bytes()).into_owned())
    }
}

/// The signal's name.
pub fn signal_name(n: i32) -> Option<&'static str> {
    Some(match n {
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
    })
}

/// A command gets SIGPIPE and SIGXFSZ back at their defaults: Rust ignores
/// the first and start() the second, and a child would inherit that.
fn child_signals(cmd: &mut Command) {
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            libc::signal(libc::SIGXFSZ, libc::SIG_DFL);
            Ok(())
        });
    }
}

/// What a command printed on stdout, as text. A command that can't be
/// started, ends with anything but 0, or prints what isn't UTF-8 is an
/// error, in one line.
pub fn stdout_of(argv: &[&str]) -> Result<String, Error> {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]).stdout(Stdio::piped()).stderr(Stdio::piped());
    child_signals(&mut cmd);
    let out = cmd.output().map_err(|e| Error(format!("can't run {}: {e}", argv[0])))?;
    if let Some(sig) = out.status.signal() {
        return Err(Error(format!("{} was ended by signal {sig}", argv[0])));
    }
    if !out.status.success() {
        return Err(Error(format!("{} exited {}", argv[0], out.status.code().unwrap_or(-1))));
    }
    String::from_utf8(out.stdout).map_err(|_| Error(format!("{} printed text that is not UTF-8", argv[0])))
}

/// A command started, not waited for.
pub fn start_command(argv: &[&str]) -> Result<(), Error> {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]);
    child_signals(&mut cmd);
    cmd.spawn().map(|_| ()).map_err(|e| Error(format!("can't run {}: {e}", argv[0])))
}

/// A new, empty file for the disk passphrase, in `dir` (the system's
/// temporary folder without one), that only this user can read, and its
/// path. The backend is given the path as text, so one that isn't UTF-8 is
/// an error and leaves no file.
pub fn passphrase_file(dir: Option<&Path>) -> Result<(std::fs::File, String), Error> {
    let dir = dir.map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    let made = tempfile::Builder::new().prefix("pulsar-key-").rand_bytes(6).tempfile_in(&dir).map_err(|e| io_err(&e, &dir))?;
    let (file, path) = made.keep().map_err(|e| io_err(&e.error, &dir))?;
    match path.into_os_string().into_string() {
        Ok(p) => Ok((file, p)),
        Err(p) => {
            let _ = std::fs::remove_file(&p);
            Err(Error("the passphrase file's path is not UTF-8".into()))
        }
    }
}

/// Now, in local time: 2026-12-05 14:25:40 MST.
pub fn now_stamp() -> String {
    unsafe {
        tzset();
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        let mut buf = [0 as libc::c_char; 128];
        let n = libc::strftime(buf.as_mut_ptr(), buf.len(), c"%Y-%m-%d %H:%M:%S %Z".as_ptr(), &tm);
        String::from_utf8_lossy(std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n)).into_owned()
    }
}

extern "C" {
    fn tzset();
    // glib-unix.h, in libglib-2.0 (glib 0.22 left it to the glib-unix
    // crate, which the toolchain doesn't carry)
    fn g_unix_signal_add_full(
        priority: libc::c_int,
        signum: libc::c_int,
        handler: Option<unsafe extern "C" fn(gtk::glib::ffi::gpointer) -> gtk::glib::ffi::gboolean>,
        user_data: gtk::glib::ffi::gpointer,
        notify: Option<unsafe extern "C" fn(gtk::glib::ffi::gpointer)>,
    ) -> libc::c_uint;
}

type SignalFn = Box<dyn Fn()>;

unsafe extern "C" fn signal_trampoline(data: gtk::glib::ffi::gpointer) -> gtk::glib::ffi::gboolean {
    let f = &*(data as *const SignalFn);
    f();
    // keep the source
    gtk::glib::ffi::GTRUE
}

unsafe extern "C" fn signal_free(data: gtk::glib::ffi::gpointer) {
    drop(Box::from_raw(data as *mut SignalFn));
}

/// g_unix_signal_add: f on the main loop each time sig
/// arrives, for good.
pub fn unix_signal_add(sig: i32, priority: gtk::glib::Priority, f: SignalFn) {
    let data = Box::into_raw(Box::new(f));
    unsafe {
        g_unix_signal_add_full(
            gtk::glib::translate::IntoGlib::into_glib(priority),
            sig,
            Some(signal_trampoline),
            data as gtk::glib::ffi::gpointer,
            Some(signal_free),
        );
    }
}
