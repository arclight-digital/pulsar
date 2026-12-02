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

use std::ffi::{CString, OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;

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
    let out = Command::new("gdbus")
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

/// The signals bash runs an EXIT trap for and then dies of, when sent from
/// outside (a unit stop, a hangup, Ctrl-C).
const TRAP_SIGNALS: [libc::c_int; 6] =
    [libc::SIGHUP, libc::SIGINT, libc::SIGTERM, libc::SIGALRM, libc::SIGUSR1, libc::SIGUSR2];

fn sigset(sigs: &[libc::c_int]) -> libc::sigset_t {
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
/// the signals as they would under bash. A signal that was ignored on entry
/// is never delivered and so never waited for, as bash leaves it ignored.
fn trap_signals() {
    let set = sigset(&TRAP_SIGNALS);
    unsafe {
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
    std::thread::spawn(move || loop {
        let mut sig: libc::c_int = 0;
        if unsafe { libc::sigwait(&set, &mut sig) } != 0 {
            continue;
        }
        stop_authenticator();
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            let one = sigset(&[sig]);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &one, std::ptr::null_mut());
            libc::raise(sig);
        }
        std::process::exit(128 + sig);
    });
}

/// Runs the trap and exits.
fn finish(code: i32) -> ! {
    stop_authenticator();
    std::process::exit(code);
}

/// One line to stdout or stderr. A write that fails ends the program with
/// status 1, the way `set -e` ends the script when echo fails.
fn say(line: &[u8]) {
    let mut o = std::io::stdout().lock();
    if o.write_all(line).and_then(|_| o.write_all(b"\n")).and_then(|_| o.flush()).is_err() {
        drop(o);
        finish(1);
    }
}

fn warn(line: &[u8]) {
    let mut e = std::io::stderr().lock();
    if e.write_all(line).and_then(|_| e.write_all(b"\n")).is_err() {
        drop(e);
        finish(1);
    }
}

fn strerror(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => unsafe { std::ffi::CStr::from_ptr(libc::strerror(n)) }.to_string_lossy().into_owned(),
        None => e.to_string(),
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
    use std::os::unix::process::CommandExt;
    if !on_path("dbus-run-session") {
        eprintln!("flatpak-defaults: dbus-run-session is missing; the fedora remote cannot be installed from without it");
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
    let err = Command::new("env")
        .args(["-u", "DBUS_SESSION_BUS_ADDRESS", "PULSAR_FLATPAK_PRIVATE_BUS=1", "dbus-run-session", "--"])
        .arg(me)
        .args(args)
        .exec();
    // A failed exec ends a non-interactive bash: 127 not found, 126 otherwise.
    eprintln!("flatpak-defaults: env: {}", strerror(&err));
    std::process::exit(if err.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 });
}

// ---------------------------------------------------------------------------
// The second pass, on the private bus.
// ---------------------------------------------------------------------------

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
    let out = Command::new("flatpak")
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

/// A file name quoted as coreutils quotes it in an error: curly quotes when
/// the locale's charset is UTF-8, plain ones otherwise.
fn quote(p: &Path) -> String {
    let ctype = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ctype.contains("utf-8") || ctype.contains("utf8") {
        format!("\u{2018}{}\u{2019}", p.display())
    } else {
        format!("'{}'", p.display())
    }
}

/// `install -d DIR`: missing folders created, and DIR itself (new or not)
/// set to 0755, whatever the umask. Errors as install words them.
fn install_d(dir: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = Path::new(os(dir));
    let mut prefix = std::path::PathBuf::new();
    for c in dir.components() {
        prefix.push(c);
        if c == std::path::Component::RootDir {
            continue;
        }
        match std::fs::create_dir(&prefix) {
            Ok(()) => {
                if prefix != dir {
                    let _ = std::fs::set_permissions(&prefix, std::fs::Permissions::from_mode(0o755));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && prefix.is_dir() => {}
            Err(e) => {
                return Err(format!("install: cannot create directory {}: {}", quote(&prefix), strerror(&e)))
            }
        }
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("install: cannot change permissions of {}: {}", quote(dir), strerror(&e)))
}

/// `touch FILE`: created if missing (0666 less the umask), never truncated,
/// its times set to now; a folder of that name just gets new times.
fn touch(file: &[u8]) -> Result<(), String> {
    let p = Path::new(os(file));
    use std::os::unix::fs::OpenOptionsExt;
    let opened = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(p);
    // As touch does: a failed open is reported only if setting the times by
    // name fails too (an existing stamp that is not writable still retimes).
    // An environment value holds no NUL, so the CString cannot fail.
    let c = CString::new(file).unwrap_or_default();
    if unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), std::ptr::null(), 0) } != 0 {
        let e = std::io::Error::last_os_error();
        return Err(match &opened {
            Err(open) => format!("touch: cannot touch {}: {}", quote(p), strerror(open)),
            Ok(_) => format!("touch: setting times of {}: {}", quote(p), strerror(&e)),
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
            warn(format!("sed: read error on {}: {}", Path::new(os(&list)).display(), strerror(&e)).as_bytes());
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
        let ok = Command::new("flatpak")
            .args(["install", "--system", "--noninteractive", "--or-update"])
            .arg(os(remote))
            .arg(os(app))
            .status()
            .map_or(false, |s| s.success());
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

    for step in [install_d(&stamp_dir), touch(&stamp)] {
        if let Err(msg) = step {
            warn(msg.as_bytes());
            return 1;
        }
    }
    say(&cat(&[format!("flatpak-defaults: {} apps present; stamped ", apps.len()).as_bytes(), &stamp]));
    0
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().collect();
    if std::env::var_os("PULSAR_FLATPAK_PRIVATE_BUS").map_or(true, |v| v.is_empty()) {
        reexec(args);
    }
    trap_signals();
    finish(run());
}
