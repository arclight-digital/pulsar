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
//! env, dbus-run-session, flatpak and gdbus are run by name.

use std::ffi::{CStr, OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;

use libc::c_int;

const ME: &[u8] = b"flatpak-defaults: ";

/// A setting from the environment: unset and empty both mean the default.
fn env_or(var: &str, default: &str) -> Vec<u8> {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => v.into_vec(),
        _ => default.as_bytes().to_vec(),
    }
}

fn os(b: &[u8]) -> &OsStr {
    OsStr::from_bytes(b)
}

fn concat(parts: &[&[u8]]) -> Vec<u8> {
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
// What the program was started with. A standard fd that was closed stays
// closed, and a SIGPIPE that was ignored stays ignored, here and in what
// this runs; std's start-up code, which runs before main, reopens closed fds
// 0-2 on /dev/null and ignores SIGPIPE. So both are read first, from an ELF
// initializer, and put back as they were given.
//
// SIGQUIT too. This ignores it, so Ctrl-\ or kill -QUIT does not stop it
// mid-install and skip stopping the authenticator. Each command it runs
// gets the disposition this was started with.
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

/// Makes `cmd` start with what this was started with: each of `inherited` (the
/// standard fds it gets from this process rather than a pipe or /dev/null)
/// closed if it was closed at start, SIGPIPE ignored if it was ignored at
/// start (std sets SIGPIPE back to the default in every child, and resets
/// the signal mask, before this runs), and SIGQUIT, which this process
/// ignores and an exec would hand on ignored, back at the default unless it
/// was ignored at start.
fn as_started<'a>(cmd: &'a mut Command, inherited: &'static [c_int]) -> &'a mut Command {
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
// On the way out. The authenticator OUTLIVES the bus: dbus-run-session stops
// dbus-daemon on the way out, but the service it activated is not its child
// and lingers as an orphan holding our stdout. Under the unit that is only
// untidy (the cgroup is reaped); under `sudo pulsar setup apps | tee log` the
// pipe never closes and the command never returns. So, while there still is
// a bus, ask it who owns the name and stop that process. No owner (nothing
// came from an OCI remote) is the ordinary case, not an error.
//
// It runs once: on every exit of the second pass, and on the signals in
// TRAP_SIGNALS, after which the process dies of that signal.
// ---------------------------------------------------------------------------

static TRAP_RAN: Mutex<bool> = Mutex::new(false);

fn stop_authenticator() {
    // Held for the whole trap, so an exit racing a signal waits for it.
    let mut ran = TRAP_RAN.lock().unwrap_or_else(|e| e.into_inner());
    if *ran {
        return;
    }
    *ran = true;
    let out = as_started(&mut Command::new("gdbus"), &[0])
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
    // The answer is one line, "(uint32 PID,)". More than one such line is
    // no answer, so nothing is stopped.
    let pids: Vec<&[u8]> = out
        .stdout
        .split(|&c| c == b'\n')
        .filter_map(|l| l.strip_prefix(b"(uint32 ")?.strip_suffix(b",)"))
        .filter(|d| !d.is_empty() && d.iter().all(u8::is_ascii_digit))
        .collect();
    let [pid] = pids[..] else { return };
    // A number that doesn't fit a pid is no pid; any failure is silent.
    let Some(pid) = std::str::from_utf8(pid).ok().and_then(|s| s.parse::<i64>().ok()) else { return };
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

/// The terminating signals that come from outside the process (a unit
/// stop, a hangup, Ctrl-C, a closed pipe, a resource limit): the
/// authenticator is stopped and then this dies of the signal. The fault signals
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

/// From here on the trap's signals are handed (by signal-hook) to a thread
/// of their own, which runs the trap and dies of the first. A signal
/// ignored at start is left out and stays ignored, here and in every
/// command: the caller (nohup, `cmd &`) meant it to be.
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
    let Ok(mut arrived) = signal_hook::iterator::Signals::new(&sigs) else { return };
    TRAPPED.store(sigs.iter().fold(0, |m, &s| m | 1 << s), Relaxed);
    std::thread::spawn(move || {
        if let Some(sig) = arrived.forever().next() {
            die_of(sig);
        }
    });
}

/// Runs the trap, then dies of `sig`.
fn die_of(sig: c_int) -> ! {
    stop_authenticator();
    let _ = signal_hook::low_level::emulate_default_handler(sig);
    std::process::exit(128 + sig);
}

/// Runs the trap and exits.
fn finish(code: i32) -> ! {
    stop_authenticator();
    std::process::exit(code);
}

// ---------------------------------------------------------------------------
// Output: a line at a time, unbuffered.
// ---------------------------------------------------------------------------

/// One line to fd 1 or 2, unbuffered. A fd that was closed at start fails
/// with EBADF.
fn write_line(fd: c_int, line: &[u8]) -> Result<(), c_int> {
    if closed_at_start(fd) {
        return Err(libc::EBADF);
    }
    let buf = concat(&[line, b"\n"]);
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

/// A line that could not be written ends the run. The write raised SIGPIPE
/// (or SIGXFSZ): this dies of it after stopping the authenticator.
/// Otherwise it says "write error" on stderr, except for a broken pipe, and
/// exits 1.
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

fn reexec(args: Vec<OsString>) -> ! {
    // Both messages are followed by an exit whatever the write did.
    let path = std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/local/bin:/usr/bin"));
    if which::which_in("dbus-run-session", Some(&path), ".").is_err() {
        let _ = write_line(
            2,
            b"flatpak-defaults: dbus-run-session is missing; the fedora remote cannot be installed from without it",
        );
        std::process::exit(1);
    }
    // The path this was started by. A bare name (found on PATH) is
    // resolved to the running binary.
    let mut args = args.into_iter();
    let argv0 = args.next().unwrap_or_default();
    let me = if argv0.as_bytes().contains(&b'/') {
        argv0
    } else {
        std::env::current_exe().map(|p| p.into_os_string()).unwrap_or(argv0)
    };
    let err = as_started(&mut Command::new("env"), &[0, 1, 2])
        .args(["-u", "DBUS_SESSION_BUS_ADDRESS", "PULSAR_FLATPAK_PRIVATE_BUS=1", "dbus-run-session", "--"])
        .arg(me)
        .args(args)
        .exec();
    // An env that can't be run ends it: 127 not found, 126 otherwise.
    let _ = write_line(2, format!("flatpak-defaults: env: {}", io_strerror(&err)).as_bytes());
    std::process::exit(if err.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 });
}

// ---------------------------------------------------------------------------
// The second pass, on the private bus.
// ---------------------------------------------------------------------------

/// The list's lines: comments and trailing whitespace off, blank lines out.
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

/// A line's fields: runs of spaces and tabs split them, leading ones
/// ignored.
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
    let out = as_started(&mut Command::new("flatpak"), &[0])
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
                refs.push(concat(&[id, b"//", branch]));
            }
        }
    }
    refs
}

struct Opts {
    only: Option<Vec<u8>>,
    progress_json: bool,
}

fn parse_opts(args: &[OsString]) -> Result<Opts, String> {
    let mut only = None;
    let mut progress_json = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_bytes() {
            b"--only" => {
                let Some(v) = args.get(i + 1) else {
                    return Err("--only needs a tag (e.g. core)".into());
                };
                if v.is_empty() {
                    return Err("--only needs a non-empty tag".into());
                }
                only = Some(v.as_bytes().to_vec());
                i += 2;
            }
            b"--progress-json" => {
                progress_json = true;
                i += 1;
            }
            other => {
                return Err(format!("unknown option: {}", String::from_utf8_lossy(other)));
            }
        }
    }
    Ok(Opts { only, progress_json })
}

fn json_escape(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Where to write best-effort live status JSON for Welcome, Settings, and
/// `pulsar doctor`. Disabled for `--only` runs unless explicitly requested.
fn status_path(opts: &Opts) -> Option<Vec<u8>> {
    match std::env::var_os("PULSAR_FLATPAKS_STATUS") {
        Some(v) if v.is_empty() || v.as_bytes() == b"none" => None,
        Some(v) => Some(v.into_vec()),
        None if opts.only.is_none() => Some(b"/run/pulsar-flatpaks/status.json".to_vec()),
        None => None,
    }
}

fn write_status(path_bytes: Option<&[u8]>, state: &str, done: usize, total: usize, current: &[u8], missing: usize) {
    let Some(p) = path_bytes else { return };
    let path = Path::new(os(p));
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755));
    let body = format!(
        "{{\"state\":{},\"done\":{done},\"total\":{total},\"current\":{},\"missing\":{missing}}}\n",
        json_escape(state.as_bytes()),
        json_escape(current)
    );
    let tmp = concat(&[p, b".tmp.", std::process::id().to_string().as_bytes()]);
    let tmp_path = Path::new(os(&tmp));
    if std::fs::write(tmp_path, body.as_bytes()).is_ok() {
        let _ = std::fs::set_permissions(tmp_path, std::fs::Permissions::from_mode(0o644));
        let _ = std::fs::rename(tmp_path, path);
    }
}

fn emit_progress(opts: &Opts, event: &str, app: &[u8], remote: &[u8], done: usize, total: usize) {
    if !opts.progress_json {
        return;
    }
    let line = format!(
        "{{\"event\":{},\"app\":{},\"remote\":{},\"done\":{done},\"total\":{total}}}",
        json_escape(event.as_bytes()),
        json_escape(app),
        json_escape(remote),
    );
    say(line.as_bytes());
}

/// True only when PULSAR_FLATPAKS_NET_CHECK=1 and NetworkManager explicitly
/// reports connectivity `none`. Prevents looping over all 32 entries while
/// offline (which inverted priority when Wi-Fi connected mid-loop during GIS).
fn network_offline() -> bool {
    if std::env::var_os("PULSAR_FLATPAKS_NET_CHECK").as_deref() != Some(OsStr::new("1")) {
        return false;
    }
    let Ok(out) = as_started(&mut Command::new("nmcli"), &[0])
        .args(["-t", "-f", "CONNECTIVITY", "general"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    out.status.success() && String::from_utf8_lossy(&out.stdout).trim().eq_ignore_ascii_case("none")
}

fn run(opts: &Opts) -> i32 {
    let list = env_or("PULSAR_FLATPAKS_LIST", "/usr/share/pulsar/flatpaks.list");
    let stamp_dir = env_or("PULSAR_STATE_DIR", "/var/lib/pulsar");
    let stamp = concat(&[&stamp_dir, b"/flatpaks-installed"]);
    let status = status_path(opts);

    let Ok(text) = std::fs::read(os(&list)) else {
        warn(&concat(&[ME, b"no list at ", &list]));
        return 1;
    };
    // An empty result is a broken list, not a quiet no-op: the build asserts
    // the shipped list is non-empty, so hitting this at runtime means someone
    // edited it down to nothing.
    let specs = specs(&text);
    if specs.is_empty() {
        warn(&concat(&[ME, &list, b" lists no apps"]));
        return 1;
    }

    // "<app-id> [remote] [tag]": optional third column tags subsets such as
    // `core` (pre-bundled in the weekly ISO). Without --only, every entry runs.
    let apps: Vec<(&[u8], &[u8])> = specs
        .iter()
        .filter_map(|s| {
            let f = fields(s);
            if let Some(want) = &opts.only {
                if f.get(2).copied() != Some(want.as_slice()) {
                    return None;
                }
            }
            Some((f[0], f.get(1).copied().unwrap_or(b"flathub")))
        })
        .collect();
    if apps.is_empty() {
        if let Some(want) = &opts.only {
            warn(&concat(&[ME, &list, b" lists no ", want, b" apps"]));
        } else {
            warn(&concat(&[ME, &list, b" lists no apps"]));
        }
        return 1;
    }

    let mut snap = snapshot();
    let total = apps.len();
    let already = apps.iter().filter(|&&(app, _)| snap.iter().any(|r| r == app)).count();
    if already < total && network_offline() {
        write_status(status.as_deref(), "waiting-network", already, total, b"", total - already);
        warn(b"flatpak-defaults: waiting for a network connection; will retry");
        return 1;
    }

    let mut done = 0usize;
    for &(app, remote) in &apps {
        if snap.iter().any(|r| r == app) {
            done += 1;
            write_status(status.as_deref(), "running", done, total, app, total.saturating_sub(done));
            if opts.progress_json {
                emit_progress(opts, "skipped", app, remote, done, total);
            } else {
                say(&concat(&[ME, app, b" is already installed; leaving it alone"]));
            }
            continue;
        }
        write_status(status.as_deref(), "running", done, total, app, total.saturating_sub(done));
        emit_progress(opts, "start", app, remote, done, total);
        // Not fatal on its own. The verdict is the presence check below: an
        // install that failed because something else already provides the
        // app is not a failure of this program.
        let mut cmd = Command::new("flatpak");
        as_started(&mut cmd, &[0, 1, 2])
            .args(["install", "--system", "--noninteractive", "--or-update"])
            .arg(os(remote))
            .arg(os(app));
        if opts.progress_json {
            // keep stdout reserved for structured progress JSON lines
            cmd.stdout(Stdio::null());
        }
        let ok = match cmd.status() {
            Ok(s) => s.success(),
            // said on stderr before the line about the app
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
            done += 1;
            write_status(status.as_deref(), "running", done, total, app, total.saturating_sub(done));
            if opts.progress_json {
                emit_progress(opts, "installed", app, remote, done, total);
            } else {
                say(&concat(&[ME, b"installed ", app, b" from ", remote]));
            }
        } else {
            if opts.progress_json {
                emit_progress(opts, "failed", app, remote, done, total);
            }
            warn(&concat(&[ME, b"could not install ", app, b" from ", remote]));
            if network_offline() {
                warn(b"flatpak-defaults: network is offline; stopping pass so desktop apps stay first");
                break;
            }
        }
    }

    // Ask the system what is actually there rather than trusting the loop.
    snap = snapshot();
    let missing: Vec<&[u8]> = apps.iter().map(|&(a, _)| a).filter(|a| !snap.iter().any(|r| r == a)).collect();
    if !missing.is_empty() {
        let state = if network_offline() { "waiting-network" } else { "partial" };
        write_status(status.as_deref(), state, total - missing.len(), total, b"", missing.len());
        warn(format!("flatpak-defaults: {} of {} apps are still missing:", missing.len(), apps.len()).as_bytes());
        for a in &missing {
            warn(&concat(&[b"  ", a]));
        }
        warn(b"flatpak-defaults: no stamp written, so the service will try again");
        return 1;
    }

    // Subset runs (--only core) verify the subset landed without writing the
    // full-set stamp, so the remaining apps still install when online.
    if let Some(want) = &opts.only {
        write_status(status.as_deref(), "done", total, total, b"", 0);
        if !opts.progress_json {
            say(&concat(&[format!("flatpak-defaults: {} ", apps.len()).as_bytes(), want, b" apps present"]));
        }
        return 0;
    }

    // The stamp's folder, with what is above it, at 0755 (set only when it
    // isn't already: a 0755 folder this may not chmod still passes). A
    // folder that can't be made leaves no stamp.
    let dir = Path::new(os(&stamp_dir));
    let made = std::fs::create_dir_all(dir).and_then(|()| {
        if std::fs::metadata(dir)?.permissions().mode() & 0o7777 == 0o755 {
            return Ok(());
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))
    });
    if let Err(e) = made {
        warn(&concat(&[ME, b"cannot make ", &stamp_dir, b": ", io_strerror(&e).as_bytes()]));
        return 1;
    }
    // The stamp: made if missing, its content kept, its time set to now. One
    // that can't be opened for writing (or is a folder) still gets the time.
    let file = Path::new(os(&stamp));
    let stamped = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file)
        .or_else(|e| std::fs::File::open(file).map_err(|_| e))
        .and_then(|f| f.set_modified(std::time::SystemTime::now()));
    if let Err(e) = stamped {
        warn(&concat(&[ME, b"cannot stamp ", &stamp, b": ", io_strerror(&e).as_bytes()]));
        return 1;
    }
    write_status(status.as_deref(), "done", total, total, b"", 0);
    if !opts.progress_json {
        say(&concat(&[format!("flatpak-defaults: {} apps present; stamped ", apps.len()).as_bytes(), &stamp]));
    }
    0
}

fn main() {
    // std ignored SIGPIPE before main; this keeps what it was given.
    if !PIPE_IGNORED_AT_START.load(Relaxed) {
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }
    // SIGQUIT is ignored in both passes; as_started gives it back to what
    // this runs.
    unsafe {
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
    }
    let args: Vec<OsString> = std::env::args_os().collect();
    let opts = match parse_opts(&args) {
        Ok(o) => o,
        Err(e) => {
            let _ = write_line(2, format!("flatpak-defaults: {e}").as_bytes());
            std::process::exit(2);
        }
    };
    if std::env::var_os("PULSAR_FLATPAK_PRIVATE_BUS").map_or(true, |v| v.is_empty()) {
        reexec(args);
    }
    trap_signals();
    finish(run(&opts));
}
