//! What the original had from Python's runtime and standard library: the
//! start-up (SIGXFSZ ignored, PEP 538's locale coercion), subprocess.run and
//! Popen for lsblk and `systemctl reboot`, tempfile.mkstemp for the
//! passphrase's file, the home directory, signal names, and the log's clock.

use std::ffi::CStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::{os_err, py, PyErr};

/// What CPython does at start that a child or a write can tell: SIGXFSZ
/// ignored (Rust's runtime ignores only SIGPIPE, as Python does too), and
/// PEP 538.
pub fn start() {
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
    }
    coerce_c_locale();
}

/// PEP 538, as Python 3.15 does it at start: with LC_ALL unset or empty,
/// and LC_CTYPE's locale (by LC_CTYPE, then LANG) C, POSIX or one that
/// isn't there, LC_CTYPE=C.UTF-8 goes in the environment (the first of
/// C.UTF-8, C.utf8 and UTF-8 that setlocale takes and that has a codeset),
/// so every command run gets it. The locale is then put back to C; GTK
/// sets it from the environment when it starts, as it did under Python.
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

/// signal.Signals(n): its name, as the enum gives it.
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

/// A command started as Python's subprocess starts one: SIGPIPE and
/// SIGXFSZ back at their defaults (restore_signals).
fn python_child(cmd: &mut Command) {
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            libc::signal(libc::SIGXFSZ, libc::SIG_DFL);
            Ok(())
        });
    }
}

/// str() of a list of strs.
fn list_repr(argv: &[&str]) -> String {
    format!("[{}]", argv.iter().map(|a| py::repr(a)).collect::<Vec<_>>().join(", "))
}

/// subprocess.run(argv, capture_output=True, text=True, check=True).stdout:
/// both outputs decoded as UTF-8 (strict), \r\n and \r read as \n.
pub fn run_text(argv: &[&str]) -> Result<String, PyErr> {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]).stdout(Stdio::piped()).stderr(Stdio::piped());
    python_child(&mut cmd);
    let out = cmd.output().map_err(|e| os_err(&e, Some(Path::new(argv[0]))))?;
    let stdout = py::decode_strict(&out.stdout, true).map_err(|e| PyErr::new("UnicodeDecodeError", e))?.0;
    py::decode_strict(&out.stderr, true).map_err(|e| PyErr::new("UnicodeDecodeError", e))?;
    if let Some(sig) = out.status.signal() {
        let text = match signal_name(sig) {
            Some(name) => format!("Command '{}' died with <Signals.{name}: {sig}>.", list_repr(argv)),
            None => format!("Command '{}' died with unknown signal {sig}.", list_repr(argv)),
        };
        return Err(PyErr::new("CalledProcessError", text));
    }
    let code = out.status.code().unwrap_or(0);
    if code != 0 {
        return Err(PyErr::new(
            "CalledProcessError",
            // Python 3.15: the command's repr, unquoted here (the signal
            // case above keeps its quotes)
            format!("Command {} returned non-zero exit status {code}.", list_repr(argv)),
        ));
    }
    Ok(stdout.replace("\r\n", "\n").replace('\r', "\n"))
}

/// subprocess.Popen(argv): started, not waited for.
pub fn popen(argv: &[&str]) -> Result<(), PyErr> {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]);
    python_child(&mut cmd);
    cmd.spawn().map(|_| ()).map_err(|e| os_err(&e, Some(Path::new(argv[0]))))
}

/// os.path.normpath of an absolute path, or of one made absolute from the
/// working directory (os.path.abspath).
pub fn abspath(p: &str) -> String {
    let joined = if p.starts_with('/') {
        p.to_string()
    } else {
        let cwd = std::env::current_dir().map(|c| String::from_utf8_lossy(c.as_os_str().as_bytes()).into_owned());
        format!("{}/{p}", cwd.unwrap_or_default())
    };
    let lead = if joined.starts_with("//") && !joined.starts_with("///") { "//" } else { "/" };
    let mut parts: Vec<&str> = Vec::new();
    for c in joined.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    format!("{lead}{}", parts.join("/"))
}

/// tempfile's _RandomNameSequence: 8 of these characters.
fn random_name() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    let mut bytes = [0u8; 8];
    let mut got = 0;
    while got < 8 {
        let n = unsafe { libc::getrandom(bytes[got..].as_mut_ptr().cast(), 8 - got, 0) };
        if n <= 0 {
            break;
        }
        got += n as usize;
    }
    bytes.iter().map(|b| CHARS[*b as usize % CHARS.len()] as char).collect()
}

fn open_excl(path: &str) -> std::io::Result<OwnedFd> {
    let c = std::ffi::CString::new(path.as_bytes()).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let flags = libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let fd = unsafe { libc::open(c.as_ptr(), flags, 0o600 as libc::c_uint) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// tempfile.gettempdir(): the first of $TMPDIR, $TEMP, $TMP, /tmp, /var/tmp,
/// /usr/tmp and the working directory a file can be made in.
fn gettempdir() -> Result<String, PyErr> {
    let mut dirs: Vec<String> = Vec::new();
    for v in ["TMPDIR", "TEMP", "TMP"] {
        if let Some(d) = std::env::var_os(v).filter(|d| !d.is_empty()) {
            dirs.push(String::from_utf8_lossy(d.as_bytes()).into_owned());
        }
    }
    dirs.extend(["/tmp", "/var/tmp", "/usr/tmp"].map(String::from));
    if let Ok(c) = std::env::current_dir() {
        dirs.push(String::from_utf8_lossy(c.as_os_str().as_bytes()).into_owned());
    }
    for dir in &dirs {
        let dir = if dir == "." { dir.clone() } else { abspath(dir) };
        for _ in 0..100 {
            let file = format!("{dir}/{}", random_name());
            match open_excl(&file) {
                Ok(fd) => {
                    let mut f = std::fs::File::from(fd);
                    let _ = f.write_all(b"blat");
                    drop(f);
                    let _ = std::fs::remove_file(&file);
                    return Ok(dir);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }
        }
    }
    Err(PyErr::new(
        "FileNotFoundError",
        format!("[Errno 2] No usable temporary directory found in [{}]", dirs.iter().map(|d| py::repr(d)).collect::<Vec<_>>().join(", ")),
    ))
}

/// tempfile.mkstemp(prefix=prefix, dir=dir): a new file only this user can
/// read, and its absolute path.
pub fn mkstemp(prefix: &str, dir: Option<&str>) -> Result<(std::fs::File, String), PyErr> {
    let dir = match dir {
        Some(d) => d.to_string(),
        None => gettempdir()?,
    };
    let dir = abspath(&dir);
    for _ in 0..10000 {
        let file = if dir.ends_with('/') { format!("{dir}{prefix}{}", random_name()) } else { format!("{dir}/{prefix}{}", random_name()) };
        match open_excl(&file) {
            Ok(fd) => return Ok((std::fs::File::from(fd), file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(os_err(&e, Some(Path::new(&file)))),
        }
    }
    Err(PyErr::new("FileExistsError", "[Errno 17] No usable temporary file name found".into()))
}

/// time.strftime('%Y-%m-%d %H:%M:%S %Z') of now, in local time.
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
    // GLib.SOURCE_CONTINUE
    gtk::glib::ffi::GTRUE
}

unsafe extern "C" fn signal_free(data: gtk::glib::ffi::gpointer) {
    drop(Box::from_raw(data as *mut SignalFn));
}

/// GLib.unix_signal_add(priority, sig, f): f on the main loop each time sig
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
