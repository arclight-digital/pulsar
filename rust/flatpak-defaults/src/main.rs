//! flatpak-defaults: install the default Flatpaks from
//! /usr/share/pulsar/flatpaks.list, then stamp /var/lib/pulsar so it never
//! runs again. Shared by pulsar-flatpaks.service (first online boot) and
//! `pulsar setup apps` (on demand); both run as root and install system-wide.
//!
//! One app at a time, skipping what is already here. A single batched
//! `flatpak install` failed whole on 2026-08-11 when easyeffects, preinstalled
//! from Silverblue's `fedora` OCI remote, was also asked for from flathub: a
//! cross-remote collision is a hard error, and in a batch it took the other
//! apps with it while the unit retried every 120s for six days. So presence is
//! checked first, and each missing app is installed on its own, so one app
//! that cannot install costs that app rather than the set. `--or-update`
//! keeps a rerun after a half-install converging instead of erroring.
//!
//! Two remotes, chosen per app: the list's second column names the remote
//! and defaults to flathub. Both ship as /etc/flatpak/remotes.d files, so
//! neither is added here.
//!
//! The stamp is success-only, and success is measured: every listed app has
//! to be present when the loop finishes, not merely every install exit 0. A
//! failed run leaves no stamp and the service retries. The stamp means "the
//! defaults landed once", not "the defaults are present"; removing one later
//! is the user's choice and is never reverted.
//!
//! A private session bus, because the `fedora` remote needs one: installing
//! from an oci+https:// remote goes through org.flatpak.Authenticator.Oci on
//! the SESSION bus, and a system service has none ("Cannot autolaunch D-Bus
//! without X11 $DISPLAY", the first machine installed from a Pulsar ISO on
//! 2026-09-25). So the program re-runs itself under dbus-run-session, always
//! on a throwaway bus of its own, never whatever bus is around: under sudo
//! from a desktop that would be the user's, and a root install that works
//! only while someone is logged in is the same bug.
//! (Port of scripts/flatpak-defaults.sh; same checks, same lines, same
//! commands: env, dbus-run-session, flatpak and gdbus are still run by name.)

use std::ffi::{CStr, CString, OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;

use libc::c_int;

const ME: &[u8] = b"flatpak-defaults: ";

/// `${VAR:-default}`: unset and empty both mean the default.
fn env_or(var: &str, default: &str) -> Vec<u8> {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => v.into_vec(),
        _ => default.as_bytes().to_vec(),
    }
}

fn os(b: &[u8]) -> &OsStr {
    OsStr::from_bytes(b)
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn errno() -> c_int {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

fn strerror(n: c_int) -> String {
    unsafe { CStr::from_ptr(libc::strerror(n)) }.to_string_lossy().into_owned()
}

fn io_strerror(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => strerror(n),
        None => e.to_string(),
    }
}

// ---------------------------------------------------------------------------
// What the program was started with. bash keeps a closed standard fd closed
// and a SIGPIPE it was given ignored, and hands both on to what it runs;
// std's start-up code, which runs before main, reopens closed fds 0-2 on
// /dev/null and ignores SIGPIPE. So both are read first, from an ELF
// initializer, and put back where bash would have them.
//
// SIGQUIT too. Every bash ignores it for itself, so Ctrl-\ or kill -QUIT
// does not stop the script mid-install and skip its EXIT trap. In each
// command it runs, bash puts back the disposition it was started with
// (bash 5.3.15: a plain command, one in $(...) or a pipeline, and an exec
// all start with QUIT at the default unless bash was started with it
// ignored).
// ---------------------------------------------------------------------------

/// Bit n set: fd n (0, 1 or 2) was closed at start.
static CLOSED_AT_START: AtomicU8 = AtomicU8::new(0);
static PIPE_IGNORED_AT_START: AtomicBool = AtomicBool::new(false);
static QUIT_IGNORED_AT_START: AtomicBool = AtomicBool::new(false);

extern "C" fn record_start_state() {
    let mut closed = 0;
    for fd in 0..3 {
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
            closed |= 1 << fd;
        }
    }
    CLOSED_AT_START.store(closed, Relaxed);
    PIPE_IGNORED_AT_START.store(ignored(libc::SIGPIPE), Relaxed);
    QUIT_IGNORED_AT_START.store(ignored(libc::SIGQUIT), Relaxed);
}

// The dynamic loader runs .init_array before main, so before std's start-up.
#[used]
#[link_section = ".init_array"]
static RECORD_START_STATE: extern "C" fn() = record_start_state;

fn closed_at_start(fd: c_int) -> bool {
    CLOSED_AT_START.load(Relaxed) & (1 << fd) != 0
}

/// Whether `sig` is ignored (SIG_IGN) right now.
fn ignored(sig: c_int) -> bool {
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    }
}

/// Makes `cmd` start as bash would start it: each of `inherited` (the
/// standard fds it gets from this process rather than a pipe or /dev/null)
/// closed if it was closed at start, SIGPIPE ignored if it was ignored at
/// start (std sets SIGPIPE back to the default in every child, and resets
/// the signal mask, before this runs), and SIGQUIT, which this process
/// ignores and an exec would hand on ignored, back at the default unless it
/// was ignored at start.
fn as_bash<'a>(cmd: &'a mut Command, inherited: &'static [c_int]) -> &'a mut Command {
    let closed = CLOSED_AT_START.load(Relaxed);
    let pipe_ignored = PIPE_IGNORED_AT_START.load(Relaxed);
    let quit_ignored = QUIT_IGNORED_AT_START.load(Relaxed);
    unsafe {
        cmd.pre_exec(move || {
            for &fd in inherited {
                if closed & (1 << fd) != 0 {
                    libc::close(fd);
                }
            }
            if pipe_ignored {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            }
            if !quit_ignored {
                libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            }
            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// The EXIT trap. The authenticator OUTLIVES the bus: dbus-run-session stops
// dbus-daemon on the way out, but the service it activated is not its child
// and lingers as an orphan holding our stdout. Under the unit that is only
// untidy (the cgroup is reaped); under `sudo pulsar setup apps | tee log` the
// pipe never closes and the command never returns. So, while there still is
// a bus, ask it who owns the name and stop that process. No owner (nothing
// came from an OCI remote) is the ordinary case, not an error.
//
// Like bash's EXIT trap it runs once: on every exit of the second pass, and
// on the terminating signals bash runs an EXIT trap for, after which the
// process dies of that signal as bash does.
// ---------------------------------------------------------------------------

static TRAP_RAN: Mutex<bool> = Mutex::new(false);

fn stop_authenticator() {
    // Held for the whole trap, so an exit racing a signal waits for it.
    let mut ran = TRAP_RAN.lock().unwrap_or_else(|e| e.into_inner());
    if *ran {
        return;
    }
    *ran = true;
    let out = as_bash(&mut Command::new("gdbus"), &[0])
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.DBus",
            "--object-path",
            "/org/freedesktop/DBus",
            "--method",
            "org.freedesktop.DBus.GetConnectionUnixProcessID",
            "org.flatpak.Authenticator.Oci",
        ])
        .stdin(Stdio::inherit())
        .stderr(Stdio::null())
        .output();
    let Ok(out) = out else { return };
    // sed -n 's/^(uint32 \([0-9][0-9]*\),)$/\1/p': every matching line's
    // digits. More than one line makes a pid kill refuses, so nothing dies.
    let pids: Vec<&[u8]> = out
        .stdout
        .split(|&c| c == b'\n')
        .filter_map(|l| l.strip_prefix(b"(uint32 ")?.strip_suffix(b",)"))
        .filter(|d| !d.is_empty() && d.iter().all(u8::is_ascii_digit))
        .collect();
    let [pid] = pids[..] else { return };
    // bash's kill takes the number only if it fits a pid_t; 2>/dev/null and
    // `|| true`, so any failure is silent.
    let Some(pid) = std::str::from_utf8(pid).ok().and_then(|s| s.parse::<i64>().ok()) else { return };
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

/// bash's terminating signals that come from outside the process (a unit
/// stop, a hangup, Ctrl-C, a closed pipe, a resource limit): with an EXIT
/// trap set, bash runs it and then dies of the signal. The fault signals
/// (SEGV, BUS, ILL, FPE, TRAP, SYS, ABRT) are left at their defaults.
const TRAP_SIGNALS: [c_int; 10] = [
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGPIPE,
    libc::SIGALRM,
    libc::SIGTERM,
    libc::SIGXCPU,
    libc::SIGXFSZ,
    libc::SIGVTALRM,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// Bit n set: signal n is trapped.
static TRAPPED: AtomicU64 = AtomicU64::new(0);

fn trapped(sig: c_int) -> bool {
    TRAPPED.load(Relaxed) & (1 << sig) != 0
}

fn sigset(sigs: &[c_int]) -> libc::sigset_t {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for &s in sigs {
            libc::sigaddset(&mut set, s);
        }
        set
    }
}

/// Blocks the trap's signals and waits for them on a thread of their own.
/// Commands this runs start with an empty mask (std resets it), so they see
/// the signals as they would under bash. A signal ignored at start is left
/// out and stays ignored, here and in every command: a non-interactive bash
/// cannot trap it, and a blocked signal is queued even while ignored, so
/// waiting on it would act on a signal the caller (nohup, `cmd &`) meant to
/// be ignored.
fn trap_signals() {
    let sigs: Vec<c_int> = TRAP_SIGNALS
        .iter()
        .copied()
        .filter(|&s| {
            // std has changed SIGPIPE's since start; the others are as given
            let at_start = if s == libc::SIGPIPE { PIPE_IGNORED_AT_START.load(Relaxed) } else { ignored(s) };
            !at_start
        })
        .collect();
    TRAPPED.store(sigs.iter().fold(0, |m, &s| m | 1 << s), Relaxed);
    let set = sigset(&sigs);
    unsafe {
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
    std::thread::spawn(move || loop {
        let mut sig: c_int = 0;
        if unsafe { libc::sigwait(&set, &mut sig) } == 0 {
            die_of(sig);
        }
    });
}

/// Runs the trap, then dies of `sig`.
fn die_of(sig: c_int) -> ! {
    stop_authenticator();
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        let one = sigset(&[sig]);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &one, std::ptr::null_mut());
        libc::raise(sig);
    }
    std::process::exit(128 + sig);
}

/// Runs the trap and exits.
fn finish(code: i32) -> ! {
    stop_authenticator();
    std::process::exit(code);
}

// ---------------------------------------------------------------------------
// Output, as echo writes it.
// ---------------------------------------------------------------------------

/// One line to fd 1 or 2, unbuffered. A fd that was closed at start fails
/// with EBADF, as it does for bash.
fn write_line(fd: c_int, line: &[u8]) -> Result<(), c_int> {
    if closed_at_start(fd) {
        return Err(libc::EBADF);
    }
    let buf = cat(&[line, b"\n"]);
    let mut rest = &buf[..];
    while !rest.is_empty() {
        let n = unsafe { libc::write(fd, rest.as_ptr().cast(), rest.len()) };
        if n < 0 {
            match errno() {
                libc::EINTR => continue,
                e => return Err(e),
            }
        }
        rest = &rest[n as usize..];
    }
    Ok(())
}

/// What a failed echo does under `set -e`. The write raised SIGPIPE (or
/// SIGXFSZ): bash dies of it after the trap. Otherwise bash says
/// "echo: write error" on stderr, except for a broken pipe, and exits 1.
fn write_failed(fd: c_int, e: c_int) -> ! {
    if e == libc::EPIPE && trapped(libc::SIGPIPE) {
        die_of(libc::SIGPIPE);
    }
    if e == libc::EFBIG && trapped(libc::SIGXFSZ) {
        die_of(libc::SIGXFSZ);
    }
    if fd != 2 && e != libc::EPIPE {
        let _ = write_line(2, format!("flatpak-defaults: write error: {}", strerror(e)).as_bytes());
    }
    finish(1);
}

fn say(line: &[u8]) {
    if let Err(e) = write_line(1, line) {
        write_failed(1, e);
    }
}

fn warn(line: &[u8]) {
    if let Err(e) = write_line(2, line) {
        write_failed(2, e);
    }
}

// ---------------------------------------------------------------------------
// The first pass: re-run under a private bus.
// ---------------------------------------------------------------------------

/// `command -v`: bash reports the first PATH entry holding a file of that
/// name, preferring an executable one but taking any file that is not a
/// directory. An empty entry is the current folder; with no PATH at all
/// bash searches its own default.
fn on_path(cmd: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/local/bin:/usr/bin"));
    path.as_bytes().split(|&c| c == b':').any(|d| {
        let d = if d.is_empty() { Path::new(".") } else { Path::new(os(d)) };
        std::fs::metadata(d.join(cmd)).map_or(false, |m| !m.is_dir())
    })
}

fn reexec(args: Vec<OsString>) -> ! {
    // Both messages are followed by an exit whatever the write did, as the
    // script's `{ echo ... >&2; exit 1; }` and its failed exec are.
    if !on_path("dbus-run-session") {
        let _ = write_line(
            2,
            b"flatpak-defaults: dbus-run-session is missing; the fedora remote cannot be installed from without it",
        );
        std::process::exit(1);
    }
    // "$0": the path this was started by. A bare name (found on PATH) is
    // resolved to the running binary, since bash's $0 is the found path.
    let mut args = args.into_iter();
    let argv0 = args.next().unwrap_or_default();
    let me = if argv0.as_bytes().contains(&b'/') {
        argv0
    } else {
        std::env::current_exe().map(|p| p.into_os_string()).unwrap_or(argv0)
    };
    let err = as_bash(&mut Command::new("env"), &[0, 1, 2])
        .args(["-u", "DBUS_SESSION_BUS_ADDRESS", "PULSAR_FLATPAK_PRIVATE_BUS=1", "dbus-run-session", "--"])
        .arg(me)
        .args(args)
        .exec();
    // A failed exec ends a non-interactive bash: 127 not found, 126 otherwise.
    let _ = write_line(2, format!("flatpak-defaults: env: {}", io_strerror(&err)).as_bytes());
    std::process::exit(if err.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 });
}

// ---------------------------------------------------------------------------
// The second pass, on the private bus.
// ---------------------------------------------------------------------------

fn cstr(p: &[u8]) -> CString {
    // An environment value holds no NUL, so this cannot fail.
    CString::new(p).unwrap_or_default()
}

/// `[ -r "$LIST" ]`: access(2) with the effective ids, as test does.
fn readable(p: &[u8]) -> bool {
    let Ok(c) = CString::new(p) else { return false };
    unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::R_OK, libc::AT_EACCESS) == 0 }
}

/// `sed -e 's/#.*//' -e 's/[[:space:]]*$//' -e '/^$/d'`: comments and
/// trailing whitespace off, blank lines out.
fn specs(text: &[u8]) -> Vec<&[u8]> {
    text.split(|&c| c == b'\n')
        .map(|l| {
            let l = match l.iter().position(|&c| c == b'#') {
                Some(i) => &l[..i],
                None => l,
            };
            let end = l.iter().rposition(|c| !b" \t\n\r\x0b\x0c".contains(c)).map_or(0, |i| i + 1);
            &l[..end]
        })
        .filter(|l| !l.is_empty())
        .collect()
}

/// Fields as bash's `read` (default IFS) and awk's default FS split them:
/// runs of spaces and tabs, leading ones ignored.
fn fields(line: &[u8]) -> Vec<&[u8]> {
    line.split(|&c| c == b' ' || c == b'\t').filter(|f| !f.is_empty()).collect()
}

/// What is installed, --system scope only, because that is the only scope
/// this installs into: a user-scope copy is not a conflict and must not skip
/// a system-wide default or stamp as though it had landed.
///
/// NOT --app. A Vulkan layer like MangoHud is a RUNTIME EXTENSION, and --app
/// cannot see one, so the check would answer "missing" every time, the stamp
/// would never be written and the unit would retry forever.
///
/// Both spellings for every ref, the bare id and id//branch, so a list entry
/// matches whether or not it pins a branch. Snapshotted rather than queried
/// per app: each app is checked twice, against one answer that changes only
/// when we change it.
fn snapshot() -> Vec<Vec<u8>> {
    let out = as_bash(&mut Command::new("flatpak"), &[0])
        .args(["list", "--system", "--columns=application,branch"])
        .stdin(Stdio::inherit())
        .stderr(Stdio::null())
        .output()
        .map(|o| o.stdout)
        .unwrap_or_default();
    let mut refs = Vec::new();
    for rec in out.split(|&c| c == b'\n') {
        let f = fields(rec);
        if let Some(id) = f.first() {
            refs.push(id.to_vec());
            if let Some(branch) = f.get(1) {
                refs.push(cat(&[id, b"//", branch]));
            }
        }
    }
    refs
}

// ---------------------------------------------------------------------------
// File names in install's and touch's errors, quoted as coreutils quotes
// them, in the locale's character type as coreutils loads it (LC_ALL,
// LC_CTYPE, LANG; an uninstalled locale is the C locale).
// ---------------------------------------------------------------------------

extern "C" {
    fn mbrtowc(pwc: *mut libc::wchar_t, s: *const libc::c_char, n: usize, ps: *mut libc::mbstate_t) -> usize;
    fn iswprint(wc: libc::c_uint) -> c_int;
}

/// Whether the locale's charset is UTF-8, after loading the locale's
/// character type (only that category: messages stay in English).
fn utf8_locale() -> bool {
    static UTF8: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *UTF8.get_or_init(|| unsafe {
        libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        let cs = CStr::from_ptr(libc::nl_langinfo(libc::CODESET)).to_bytes().to_ascii_uppercase();
        cs == b"UTF-8" || cs == b"UTF8"
    })
}

/// `name` cut into characters of the locale: Ok for a printable one, Err for
/// each byte of a character that is not printable or not valid.
fn chars(name: &[u8]) -> Vec<Result<&[u8], u8>> {
    utf8_locale();
    let mut out = Vec::new();
    let mut i = 0;
    let mut st: libc::mbstate_t = unsafe { std::mem::zeroed() };
    while i < name.len() {
        let mut wc: libc::wchar_t = 0;
        let n = unsafe { mbrtowc(&mut wc, name[i..].as_ptr().cast(), name.len() - i, &mut st) };
        if n == 0 || n > name.len() - i {
            // invalid (-1), incomplete (-2) or a NUL: one byte, escaped
            st = unsafe { std::mem::zeroed() };
            out.push(Err(name[i]));
            i += 1;
        } else if unsafe { iswprint(wc as libc::c_uint) } != 0 {
            out.push(Ok(&name[i..i + n]));
            i += n;
        } else {
            out.extend(name[i..i + n].iter().map(|&b| Err(b)));
            i += n;
        }
    }
    out
}

/// A byte as a C escape: the named ones, else three octal digits.
fn escape(b: u8) -> String {
    match b {
        0x07 => "\\a".into(),
        0x08 => "\\b".into(),
        b'\t' => "\\t".into(),
        b'\n' => "\\n".into(),
        0x0b => "\\v".into(),
        0x0c => "\\f".into(),
        b'\r' => "\\r".into(),
        _ => format!("\\{b:03o}"),
    }
}

/// install's quote(): ‘name’ in a UTF-8 locale and 'name' otherwise, with
/// backslash escapes for backslash, the closing quote, and anything not
/// printable.
fn quote(name: &[u8]) -> Vec<u8> {
    let (open, close): (&[u8], &[u8]) = if utf8_locale() { ("‘".as_bytes(), "’".as_bytes()) } else { (b"'", b"'") };
    let mut out = open.to_vec();
    for c in chars(name) {
        match c {
            Ok(c) if c == close || c == b"\\" => out.extend(cat(&[b"\\", c])),
            Ok(c) => out.extend(c),
            Err(b) => out.extend(escape(b).bytes()),
        }
    }
    out.extend(close);
    out
}

/// touch's quoteaf() (shell-escape-always): 'name', whatever the locale,
/// with what is not printable in $'...' runs and a single quote as '\''. A
/// name whose only special character is the single quote is put in double
/// quotes instead.
fn quoteaf(name: &[u8]) -> Vec<u8> {
    let chars = chars(name);
    let has_quote = chars.iter().any(|c| *c == Ok(&b"'"[..]));
    // The characters a double-quoted word shows as is.
    let plain = |i: usize, c: &Result<&[u8], u8>| match c {
        Ok([b]) => {
            b.is_ascii_alphanumeric()
                || b" %+,-./:@]_'".contains(b)
                || (i == 0 && (*b == b'#' || *b == b'~'))
        }
        Ok(_) => true,
        Err(_) => false,
    };
    if has_quote && chars.iter().enumerate().all(|(i, c)| plain(i, c)) {
        return cat(&[b"\"", name, b"\""]);
    }
    let mut out = b"'".to_vec();
    let mut in_escape = false;
    for c in chars {
        match c {
            Err(b) => {
                if !in_escape {
                    out.extend(b"'$'");
                    in_escape = true;
                }
                out.extend(escape(b).bytes());
            }
            Ok(c) => {
                if in_escape {
                    out.extend(b"''");
                    in_escape = false;
                }
                if c == b"'" {
                    out.extend(b"'\\''");
                } else {
                    out.extend(c);
                }
            }
        }
    }
    out.push(b'\'');
    out
}

fn stat(p: &[u8]) -> Result<libc::stat, c_int> {
    let c = cstr(p);
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::stat(c.as_ptr(), &mut st) } == 0 {
        Ok(st)
    } else {
        Err(errno())
    }
}

fn is_dir(st: &libc::stat) -> bool {
    st.st_mode & libc::S_IFMT == libc::S_IFDIR
}

fn mkdir(p: &[u8]) -> Result<(), c_int> {
    let c = cstr(p);
    if unsafe { libc::mkdir(c.as_ptr(), 0o755) } == 0 {
        Ok(())
    } else {
        Err(errno())
    }
}

fn chmod_755(p: &[u8]) -> Result<(), c_int> {
    let c = cstr(p);
    if unsafe { libc::chmod(c.as_ptr(), 0o755) } == 0 {
        Ok(())
    } else {
        Err(errno())
    }
}

/// `install -d DIR`, as coreutils does it. Each folder above DIR is made if
/// missing (0755, whatever the umask) and then entered, and a failure there
/// names that folder: a file in the way is "Not a directory", a dangling
/// symlink "File exists". Then DIR itself is made, and set to 0755 unless it
/// already is.
fn install_d(dir: &[u8]) -> Result<(), Vec<u8>> {
    let fail = |name: &[u8], what: &str, e: c_int| {
        cat(&[b"install: ", what.as_bytes(), b" ", &quote(name), b": ", strerror(e).as_bytes()])
    };
    // The folders above: every component that more components follow.
    let mut i = 0;
    loop {
        while i < dir.len() && dir[i] == b'/' {
            i += 1;
        }
        let start = i;
        while i < dir.len() && dir[i] != b'/' {
            i += 1;
        }
        if !dir[i..].iter().any(|&c| c != b'/') {
            break;
        }
        let (component, prefix) = (&dir[start..i], &dir[..i]);
        if component == b"." {
            continue;
        }
        let mut made = Ok(());
        if component != b".." {
            made = mkdir(prefix);
            if made.is_ok() {
                let _ = chmod_755(prefix);
            }
        }
        // Entering it: what chdir would say.
        let entered = match stat(prefix) {
            Ok(st) if !is_dir(&st) => Err(libc::ENOTDIR),
            Ok(_) => {
                let c = cstr(prefix);
                match unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::X_OK, libc::AT_EACCESS) } {
                    0 => Ok(()),
                    _ => Err(errno()),
                }
            }
            Err(e) => Err(e),
        };
        if let Err(e) = entered {
            let e = match made {
                Err(m) if e == libc::ENOENT => m,
                _ => e,
            };
            return Err(fail(prefix, "cannot create directory", e));
        }
    }
    if let Err(e) = mkdir(dir) {
        if !stat(dir).is_ok_and(|st| is_dir(&st)) {
            return Err(fail(dir, "cannot create directory", e));
        }
    }
    match stat(dir) {
        Ok(st) if st.st_mode & 0o7777 == 0o755 => Ok(()),
        _ => chmod_755(dir).map_err(|e| fail(dir, "cannot change permissions of", e)),
    }
}

/// `touch FILE`: created if missing (0666 less the umask), never truncated,
/// its times set to now; a folder of that name just gets new times.
fn touch(file: &[u8]) -> Result<(), Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    let opened = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(os(file));
    // As touch does: a failed open is reported only if setting the times by
    // name fails too (an existing stamp that is not writable still retimes).
    let c = cstr(file);
    if unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), std::ptr::null(), 0) } != 0 {
        let e = errno();
        return Err(match &opened {
            Err(open) => cat(&[b"touch: cannot touch ", &quoteaf(file), b": ", io_strerror(open).as_bytes()]),
            Ok(_) => cat(&[b"touch: setting times of ", &quoteaf(file), b": ", strerror(e).as_bytes()]),
        });
    }
    Ok(())
}

fn run() -> i32 {
    let list = env_or("PULSAR_FLATPAKS_LIST", "/usr/share/pulsar/flatpaks.list");
    let stamp_dir = env_or("PULSAR_STATE_DIR", "/var/lib/pulsar");
    let stamp = cat(&[&stamp_dir, b"/flatpaks-installed"]);

    if !readable(&list) {
        warn(&cat(&[ME, b"no list at ", &list]));
        return 1;
    }

    // An empty result is a broken list, not a quiet no-op: the build asserts
    // the shipped list is non-empty, so hitting this at runtime means someone
    // edited it down to nothing.
    let text = match std::fs::read(os(&list)) {
        Ok(t) => t,
        Err(e) => {
            warn(format!("sed: read error on {}: {}", Path::new(os(&list)).display(), io_strerror(&e)).as_bytes());
            Vec::new()
        }
    };
    let specs = specs(&text);
    if specs.is_empty() {
        warn(&cat(&[ME, &list, b" lists no apps"]));
        return 1;
    }

    // "<app-id> [remote]": anything after the second column is ignored rather
    // than folded into the remote, so a stray third field cannot become a
    // remote that does not exist.
    let apps: Vec<(&[u8], &[u8])> = specs
        .iter()
        .map(|s| {
            let f = fields(s);
            (f[0], f.get(1).copied().unwrap_or(b"flathub"))
        })
        .collect();

    let mut snap = snapshot();
    for &(app, remote) in &apps {
        if snap.iter().any(|r| r == app) {
            say(&cat(&[ME, app, b" is already installed; leaving it alone"]));
            continue;
        }
        // Not fatal on its own. The verdict is the presence check below: an
        // install that failed because something else already provides the
        // app is not a failure of this program.
        let ok = match as_bash(&mut Command::new("flatpak"), &[0, 1, 2])
            .args(["install", "--system", "--noninteractive", "--or-update"])
            .arg(os(remote))
            .arg(os(app))
            .status()
        {
            Ok(s) => s.success(),
            // bash says so on stderr before the script's own line.
            Err(e) => {
                let why = match e.kind() {
                    std::io::ErrorKind::NotFound => "command not found".to_string(),
                    _ => io_strerror(&e),
                };
                warn(format!("flatpak-defaults: flatpak: {why}").as_bytes());
                false
            }
        };
        if ok {
            say(&cat(&[ME, b"installed ", app, b" from ", remote]));
        } else {
            warn(&cat(&[ME, b"could not install ", app, b" from ", remote]));
        }
    }

    // Ask the system what is actually there rather than trusting the loop.
    snap = snapshot();
    let missing: Vec<&[u8]> = apps.iter().map(|&(a, _)| a).filter(|a| !snap.iter().any(|r| r == a)).collect();
    if !missing.is_empty() {
        warn(format!("flatpak-defaults: {} of {} apps are still missing:", missing.len(), apps.len()).as_bytes());
        for a in &missing {
            warn(&cat(&[b"  ", a]));
        }
        warn(b"flatpak-defaults: no stamp written, so the service will try again");
        return 1;
    }

    // One after the other: under set -e a failed install -d never reaches
    // touch.
    if let Err(msg) = install_d(&stamp_dir) {
        warn(&msg);
        return 1;
    }
    if let Err(msg) = touch(&stamp) {
        warn(&msg);
        return 1;
    }
    say(&cat(&[format!("flatpak-defaults: {} apps present; stamped ", apps.len()).as_bytes(), &stamp]));
    0
}

fn main() {
    // std ignored SIGPIPE before main; bash would have kept the default.
    if !PIPE_IGNORED_AT_START.load(Relaxed) {
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }
    // bash ignores SIGQUIT in both passes; as_bash gives it back to what
    // this runs.
    unsafe {
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
    }
    let args: Vec<OsString> = std::env::args_os().collect();
    if std::env::var_os("PULSAR_FLATPAK_PRIVATE_BUS").map_or(true, |v| v.is_empty()) {
        reexec(args);
    }
    trap_signals();
    finish(run());
}
