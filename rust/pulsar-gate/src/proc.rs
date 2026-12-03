//! subprocess as the Python originals use it: run() with check=True (a
//! failure is CalledProcessError), capture_output and text, call(), and a
//! command that can't start as the OSError Python raises. A child that dies
//! of a signal has the negative returncode Python gives it.
//!
//! Signals: the Python originals take SIGINT as KeyboardInterrupt (the
//! child being waited for is killed, the clean-up runs, and the program dies
//! of SIGINT), and boot-check takes SIGTERM as sys.exit(143) the same way.
//! catch() installs a handler that only records the signal; every wait here
//! looks at it.

use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use crate::{py, Fail, R};

static PENDING: AtomicI32 = AtomicI32::new(0);

extern "C" fn record(sig: libc::c_int) {
    PENDING.store(sig, Ordering::SeqCst);
}

pub fn at_start() {}

/// Record `sig` instead of dying of it.
pub fn catch(sig: libc::c_int) {
    // SAFETY: the handler only stores to an atomic
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = record as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = libc::SA_RESTART;
        libc::sigaction(sig, &sa, std::ptr::null_mut());
    }
}

/// SIGPIPE back to its default (a shell's), for the bash originals' ports.
pub fn default_sigpipe() {
    // SAFETY: resetting a disposition
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// A recorded signal as the Python original's exception: SIGINT is
/// KeyboardInterrupt, SIGTERM boot-check's sys.exit(143).
pub fn check() -> R<()> {
    match PENDING.load(Ordering::SeqCst) {
        0 => Ok(()),
        libc::SIGTERM => Err(Fail::Code(143)),
        _ => Err(Fail::Crash("KeyboardInterrupt".into())),
    }
}

/// Whether a SIGINT was recorded (finish() then dies of it, as Python does).
pub fn interrupted() -> bool {
    PENDING.load(Ordering::SeqCst) == libc::SIGINT
}

/// time.sleep(secs), cut short by a recorded signal.
pub fn sleep(secs: f64) -> R<()> {
    let end = std::time::Instant::now() + Duration::from_secs_f64(secs);
    loop {
        check()?;
        let now = std::time::Instant::now();
        if now >= end {
            return Ok(());
        }
        std::thread::sleep((end - now).min(Duration::from_millis(50)));
    }
}

/// repr() of an argv list, as CalledProcessError shows it.
pub fn repr_argv<S: AsRef<str>>(argv: &[S]) -> String {
    py::repr_strs(argv)
}

/// returncode: the exit status, or minus the signal.
pub fn returncode(st: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    st.code().unwrap_or_else(|| -st.signal().unwrap_or(0))
}

/// signal.Signals' names (the realtime ones between have none)
const SIGNAMES: [(i32, &str); 33] = [
    (1, "SIGHUP"),
    (2, "SIGINT"),
    (3, "SIGQUIT"),
    (4, "SIGILL"),
    (5, "SIGTRAP"),
    (6, "SIGABRT"),
    (7, "SIGBUS"),
    (8, "SIGFPE"),
    (9, "SIGKILL"),
    (10, "SIGUSR1"),
    (11, "SIGSEGV"),
    (12, "SIGUSR2"),
    (13, "SIGPIPE"),
    (14, "SIGALRM"),
    (15, "SIGTERM"),
    (16, "SIGSTKFLT"),
    (17, "SIGCHLD"),
    (18, "SIGCONT"),
    (19, "SIGSTOP"),
    (20, "SIGTSTP"),
    (21, "SIGTTIN"),
    (22, "SIGTTOU"),
    (23, "SIGURG"),
    (24, "SIGXCPU"),
    (25, "SIGXFSZ"),
    (26, "SIGVTALRM"),
    (27, "SIGPROF"),
    (28, "SIGWINCH"),
    (29, "SIGIO"),
    (30, "SIGPWR"),
    (31, "SIGSYS"),
    (34, "SIGRTMIN"),
    (64, "SIGRTMAX"),
];

/// CalledProcessError's text, as Python 3.15 words it (the Python the
/// originals run under on a developer's Pulsar machine).
pub fn called_process_error<S: AsRef<str>>(argv: &[S], code: i32) -> Fail {
    let cmd = repr_argv(argv);
    let text = if code < 0 {
        match SIGNAMES.iter().find(|(n, _)| *n == -code) {
            Some((n, name)) => format!("Command '{cmd}' died with <Signals.{name}: {n}>."),
            None => format!("Command '{cmd}' died with unknown signal {}.", -code),
        }
    } else {
        format!("Command {cmd} returned non-zero exit status {code}.")
    };
    Fail::Crash(format!("subprocess.CalledProcessError: {text}"))
}

pub fn command<S: AsRef<str>>(argv: &[S]) -> Command {
    let mut c = Command::new(argv[0].as_ref());
    c.args(argv[1..].iter().map(|a| a.as_ref()));
    c
}

/// Start it, or the OSError Python raises for a command that can't start.
pub fn spawn<S: AsRef<str>>(argv: &[S], mut c: Command) -> R<Child> {
    c.spawn().map_err(|e| Fail::Crash(py::os_line(&e, Some(std::path::Path::new(argv[0].as_ref())))))
}

/// Wait for it; a recorded signal kills it first and is the error.
pub fn wait(child: &mut Child) -> R<i32> {
    loop {
        if let Some(st) = child.try_wait().map_err(|e| Fail::Crash(py::os_line(&e, None)))? {
            return Ok(returncode(st));
        }
        if let Err(f) = check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(f);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn reader(r: Option<impl Read + Send + 'static>) -> Option<std::thread::JoinHandle<Vec<u8>>> {
    r.map(|mut r| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            b
        })
    })
}

/// What a finished run gave.
pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// text=True: decoded, \r\n and \r read as \n
fn text(b: Vec<u8>) -> String {
    py::newlines(&String::from_utf8_lossy(&b))
}

/// subprocess.run(argv, capture_output=True, text=True)
pub fn capture_any<S: AsRef<str>>(argv: &[S]) -> R<Out> {
    let mut c = command(argv);
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = spawn(argv, c)?;
    let o = reader(child.stdout.take());
    let e = reader(child.stderr.take());
    let code = wait(&mut child)?;
    let stdout = o.map(|h| h.join().unwrap_or_default()).unwrap_or_default();
    let stderr = e.map(|h| h.join().unwrap_or_default()).unwrap_or_default();
    Ok(Out { code, stdout: text(stdout), stderr: text(stderr) })
}

/// subprocess.run(argv, capture_output=True, text=True, check=True).stdout
pub fn capture<S: AsRef<str>>(argv: &[S]) -> R<String> {
    let o = capture_any(argv)?;
    if o.code != 0 {
        return Err(called_process_error(argv, o.code));
    }
    Ok(o.stdout)
}

/// Where a child's stdout goes.
#[derive(Clone, Copy, PartialEq)]
pub enum Sink {
    Inherit,
    Null,
    /// stdout=sys.stderr
    Stderr,
}

fn stdio(s: Sink) -> Stdio {
    match s {
        Sink::Inherit => Stdio::inherit(),
        Sink::Null => Stdio::null(),
        Sink::Stderr => match std::io::stderr().as_fd_dup() {
            Some(f) => Stdio::from(f),
            None => Stdio::inherit(),
        },
    }
}

trait DupFd {
    fn as_fd_dup(&self) -> Option<std::os::fd::OwnedFd>;
}

impl DupFd for std::io::Stderr {
    fn as_fd_dup(&self) -> Option<std::os::fd::OwnedFd> {
        use std::os::fd::AsFd;
        self.as_fd().try_clone_to_owned().ok()
    }
}

/// subprocess.call(argv, stdout=...): the returncode.
pub fn call_to<S: AsRef<str>>(argv: &[S], out: Sink) -> R<i32> {
    crate::flush();
    let mut c = command(argv);
    c.stdout(stdio(out));
    let mut child = spawn(argv, c)?;
    wait(&mut child)
}

/// subprocess.call(argv)
pub fn call<S: AsRef<str>>(argv: &[S]) -> R<i32> {
    call_to(argv, Sink::Inherit)
}

/// subprocess.run(argv, check=True, stdout=...)
pub fn run<S: AsRef<str>>(argv: &[S], out: Sink) -> R<()> {
    let code = call_to(argv, out)?;
    if code != 0 {
        return Err(called_process_error(argv, code));
    }
    Ok(())
}

/// subprocess.run(argv, capture_output=True) in a clean-up: whatever
/// happens is ignored.
pub fn quiet<S: AsRef<str>>(argv: &[S]) {
    let mut c = command(argv);
    c.stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(mut child) = c.spawn() {
        let _ = child.wait();
    }
}

/// os.getpid()
pub fn pid() -> u32 {
    std::process::id()
}

/// tempfile.mkdtemp(prefix=, dir=): a new 0700 folder, its name the prefix
/// and eight random characters.
pub fn mkdtemp(prefix: &str, dir: &str) -> R<String> {
    use std::os::unix::fs::DirBuilderExt;
    const CH: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    for _ in 0..100 {
        let mut r = [0u8; 8];
        random(&mut r);
        let name: String = r.iter().map(|b| CH[*b as usize % CH.len()] as char).collect();
        let p = py::path_join(dir, &format!("{prefix}{name}"));
        match std::fs::DirBuilder::new().mode(0o700).create(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Fail::Crash(py::os_line(&e, Some(std::path::Path::new(&p))))),
        }
    }
    Err(Fail::Crash("FileExistsError: [Errno 17] No usable temporary directory name found".into()))
}

/// Random bytes from the kernel.
pub fn random(buf: &mut [u8]) {
    let mut done = 0;
    while done < buf.len() {
        // SAFETY: getrandom writes at most the length it is given
        let n = unsafe { libc::getrandom(buf[done..].as_mut_ptr().cast(), buf.len() - done, 0) };
        if n <= 0 {
            continue;
        }
        done += n as usize;
    }
}

/// secrets.token_hex(n)
pub fn token_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    random(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}
