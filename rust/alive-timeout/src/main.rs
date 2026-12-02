//! alive-timeout hold|release: suspend mutter's frozen-window check for the
//! duration of a game, and put it back afterwards.
//!
//! mutter pings every window with _NET_WM_PING and, after org.gnome.mutter
//! check-alive-timeout milliseconds without an answer, offers to kill it. A
//! game that blocks its main loop through a level load, a shader pass or an
//! unskippable cutscene does not answer, so the dialog lands over a game that
//! is working. The image raises the default to 20s in
//! zz0-pulsar.gschema.override; the rest of the margin is bought only while a
//! game runs, from gamemode's [custom] start/end hooks, so the desktop keeps a
//! working not-responding dialog the rest of the time.
//!
//! `hold` saves what was there and sets 0; `release` puts the saved value
//! back, not the image default (`gsettings reset` would discard a value the
//! user set). "What was there" includes nothing: a key the user never set
//! (dconf has no value for it) is saved as `default` and released with a
//! reset, so the default of the day is never frozen into dconf over every
//! later image default. A hold that leaked (gamemoded killed, the end hook
//! never ran) leaves its state file behind, and `hold` keeps it, so the next
//! release restores the value from before the first hold.
//!
//! A failed hook must never be the reason a game does not start, so every
//! failure exits 0; only a meaningless verb exits 2.
//!
//! The original was a bash script, and the lines it printed come from three
//! places: its own echoes, coreutils (mkdir -p, rm -f) and bash itself (a
//! redirection that fails, a NUL byte in a command substitution, an unset
//! HOME under set -u). All three are kept, with the original's line numbers
//! in bash's, and gsettings and dconf are found the way bash's `command -v`
//! finds them.
//! (Port of scripts/alive-timeout.sh; same verbs, same lines, same exit codes.)

use std::ffi::{c_char, CString, OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SCHEMA: &str = "org.gnome.mutter";
const KEY: &str = "check-alive-timeout";
const HELD: &str = "0";

// The two libc calls std has no wrapper for: SIGPIPE's disposition (below),
// and eaccess(3), which bash's PATH search tests execute permission with.
extern "C" {
    fn signal(signum: i32, handler: usize) -> usize;
    fn eaccess(path: *const c_char, mode: i32) -> i32;
}
const SIGPIPE: i32 = 13;
const SIG_DFL: usize = 0;
const SIG_IGN: usize = 1;
const X_OK: i32 = 1;

// bash keeps the SIGPIPE disposition it started with: by default a write to
// a closed pipe kills it; ignored (systemd ignores it for services by
// default, and a service's children inherit that), echo fails with EPIPE,
// silently, and the script's status is 1. std sets it to ignored before
// main, so the inherited one is read first, from .init_array, which runs
// before std's start-up.
static SIGPIPE_WAS_IGNORED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn read_sigpipe() {
    let was = unsafe {
        let was = signal(SIGPIPE, SIG_IGN);
        signal(SIGPIPE, was);
        was
    };
    SIGPIPE_WAS_IGNORED.store(was == SIG_IGN, std::sync::atomic::Ordering::Relaxed);
}

#[used]
#[link_section = ".init_array"]
static READ_SIGPIPE: extern "C" fn() = read_sigpipe;

/// The script's name as bash put it in its own error lines ($0).
fn argv0() -> OsString {
    std::env::args_os().next().unwrap_or_else(|| "alive-timeout".into())
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// One line on stderr. A failed write is ignored, as bash's echo >&2 is.
fn err(line: &[u8]) {
    let mut e = io::stderr().lock();
    let _ = e.write_all(&cat(&[line, b"\n"]));
    let _ = e.flush();
}

/// A line bash itself prints: "$0: line N: message".
fn bash_err(lineno: u32, msg: &[u8]) {
    err(&cat(&[argv0().as_bytes(), format!(": line {lineno}: ").as_bytes(), msg]));
}

/// echo on line `lineno`: false when the write failed, after bash's
/// "echo: write error" line (which bash leaves out for a broken pipe), so the
/// caller can return echo's status.
fn say(lineno: u32, line: &[u8]) -> bool {
    let mut o = io::stdout().lock();
    match o.write_all(&cat(&[line, b"\n"])).and_then(|_| o.flush()) {
        Ok(()) => true,
        Err(e) => {
            if e.kind() != io::ErrorKind::BrokenPipe {
                bash_err(lineno, format!("echo: write error: {}", strerror(&e)).as_bytes());
            }
            false
        }
    }
}

fn die_soft(msg: &[u8]) -> ! {
    err(&cat(&[b"alive-timeout: ", msg]));
    std::process::exit(0);
}

/// The C library's text for an error, without Rust's " (os error N)".
fn strerror(e: &io::Error) -> String {
    let s = e.to_string();
    match s.rfind(" (os error ") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// A file name as coreutils quotes it in an error: curly quotes in a UTF-8
/// locale, plain ones otherwise.
fn quoted(p: &[u8]) -> Vec<u8> {
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if locale.contains("utf-8") || locale.contains("utf8") {
        cat(&["\u{2018}".as_bytes(), p, "\u{2019}".as_bytes()])
    } else {
        cat(&[b"'", p, b"'"])
    }
}

fn os(b: &[u8]) -> &OsStr {
    OsStr::from_bytes(b)
}

/// ${VAR:-...}: the value when set and not empty.
fn nonempty(var: &str) -> Option<Vec<u8>> {
    std::env::var_os(var).map(OsString::into_vec).filter(|v| !v.is_empty())
}

fn executable(p: &Path) -> bool {
    CString::new(p.as_os_str().as_bytes()).map_or(false, |c| unsafe { eaccess(c.as_ptr(), X_OK) } == 0)
}

/// `command -v name`, as bash answers it: the first file on PATH (an empty
/// entry is the current folder) that is not a folder and is executable, or
/// failing that the first that is not a folder at all, which then fails to
/// run. With PATH unset, bash's own default.
fn lookup(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").map(OsString::into_vec).unwrap_or_else(|| b"/usr/local/bin:/usr/bin".to_vec());
    let mut fallback = None;
    for dir in path.split(|&b| b == b':') {
        let dir = if dir.is_empty() { &b"."[..] } else { dir };
        let candidate = PathBuf::from(os(&cat(&[dir, b"/", name.as_bytes()])));
        match std::fs::metadata(&candidate) {
            Ok(m) if !m.is_dir() => {
                if executable(&candidate) {
                    return Some(candidate);
                }
                fallback.get_or_insert(candidate);
            }
            _ => {}
        }
    }
    fallback
}

/// A command run by its name ($0 is the bare name, as bash passes it), with
/// stderr thrown away (every call in the original has 2>/dev/null).
fn command(path: &Path, name: &str, args: &[&OsStr]) -> Command {
    let mut c = Command::new(path);
    c.arg0(name).args(args).stdin(Stdio::inherit()).stderr(Stdio::null());
    c
}

/// $(...): the output with NUL bytes dropped (bash warns about them) and
/// trailing newlines cut.
fn substitution(lineno: u32, mut out: Vec<u8>) -> Vec<u8> {
    if out.contains(&0) {
        bash_err(lineno, b"warning: command substitution: ignored null byte in input");
        out.retain(|&b| b != 0);
    }
    while out.last() == Some(&b'\n') {
        out.pop();
    }
    out
}

/// x=$(cmd) || ...: the output, or None when cmd failed or could not run.
fn capture(lineno: u32, path: &Path, name: &str, args: &[&OsStr]) -> Option<Vec<u8>> {
    let out = command(path, name, args).stdout(Stdio::piped()).output().ok()?;
    let text = substitution(lineno, out.stdout);
    out.status.success().then_some(text)
}

/// cmd 2>/dev/null as a condition; its stdout is the script's.
fn succeeds(path: &Path, name: &str, args: &[&OsStr]) -> bool {
    command(path, name, args).stdout(Stdio::inherit()).status().map_or(false, |s| s.success())
}

/// mkdir -p, with coreutils' error line when it fails: each missing parent
/// is made in turn, and the one that cannot be made or entered is named.
fn mkdir_p(dir: &[u8], loud: bool) -> bool {
    let fail = |at: &[u8], e: &io::Error| {
        if loud {
            err(&cat(&[b"mkdir: cannot create directory ", &quoted(at), b": ", strerror(e).as_bytes()]));
        }
        false
    };
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o777);
    // Every parent: each prefix that ends just before a slash with more of
    // the name after it, the leading "/" aside.
    let parents = dir.iter().enumerate().filter(|&(i, &b)| {
        b == b'/' && i > 0 && dir[i - 1] != b'/' && dir[i..].iter().any(|&c| c != b'/')
    });
    for (i, _) in parents {
        let prefix = &dir[..i];
        if let Err(e) = builder.create(os(prefix)) {
            match std::fs::metadata(os(prefix)) {
                Ok(m) if m.is_dir() && executable(Path::new(os(prefix))) => {}
                Ok(m) if m.is_dir() => return fail(prefix, &io::Error::from_raw_os_error(13)),
                Ok(_) if e.kind() == io::ErrorKind::AlreadyExists => {
                    return fail(prefix, &io::Error::from_raw_os_error(20))
                }
                _ => return fail(prefix, &e),
            }
        }
    }
    match builder.create(os(dir)) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && Path::new(os(dir)).is_dir() => true,
        Err(e) => fail(dir, &e),
    }
}

/// rm -f: a missing file is fine, anything else gets coreutils' line.
fn rm_f(path: &[u8]) {
    match std::fs::remove_file(os(path)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            err(&cat(&[b"rm: cannot remove ", &quoted(path), b": ", strerror(&e).as_bytes()]));
        }
        _ => {}
    }
}

/// `> file`, truncating or creating it, with bash's line when it cannot be
/// opened and printf's when it cannot be written.
fn write_file(lineno: u32, path: &[u8], data: &[u8]) -> bool {
    let mut f = match std::fs::File::create(os(path)) {
        Ok(f) => f,
        Err(e) => {
            bash_err(lineno, &cat(&[path, b": ", strerror(&e).as_bytes()]));
            return false;
        }
    };
    if data.is_empty() {
        return true;
    }
    match f.write_all(data) {
        Ok(()) => true,
        Err(e) => {
            bash_err(lineno, format!("printf: write error: {}", strerror(&e)).as_bytes());
            false
        }
    }
}

fn gs<'a>(args: &[&'a str]) -> Vec<&'a OsStr> {
    args.iter().map(|&a| OsStr::new(a)).collect()
}

fn is_file(p: &[u8]) -> bool {
    std::fs::metadata(os(p)).map_or(false, |m| m.is_file())
}

fn main() {
    if !SIGPIPE_WAS_IGNORED.load(std::sync::atomic::Ordering::Relaxed) {
        unsafe { signal(SIGPIPE, SIG_DFL) };
    }

    // ${PULSAR_ALIVE_STATE_DIR:-${XDG_STATE_HOME:-${HOME}/.local/state}/pulsar},
    // under set -u, so an unset HOME is fatal only when it is needed.
    let state_dir = nonempty("PULSAR_ALIVE_STATE_DIR").unwrap_or_else(|| {
        let base = nonempty("XDG_STATE_HOME").unwrap_or_else(|| match std::env::var_os("HOME") {
            Some(home) => cat(&[home.as_bytes(), b"/.local/state"]),
            None => {
                bash_err(46, b"HOME: unbound variable");
                std::process::exit(1);
            }
        });
        cat(&[&base, b"/pulsar"])
    });
    let state = cat(&[&state_dir, b"/alive-timeout.saved"]);
    let migrated = cat(&[&state_dir, b"/alive-timeout.migrated"]);

    let Some(gsettings) = lookup("gsettings") else {
        die_soft(b"no gsettings; nothing to do");
    };

    let verb = std::env::args_os().nth(1).unwrap_or_default();
    let ok = match verb.as_bytes() {
        b"hold" => {
            if is_file(&state) {
                // A previous hold leaked. Keep its saved value: that is the
                // one that predates any hold and the only one worth restoring.
                say(61, b"alive-timeout: a previous hold did not release; keeping its saved value");
            } else {
                let Some(mut current) = capture(63, &gsettings, "gsettings", &gs(&["get", SCHEMA, KEY])) else {
                    die_soft(format!("could not read {SCHEMA} {KEY}").as_bytes());
                };
                // dconf answers only with the user's own value, empty when
                // unset. Without dconf, save what gsettings says.
                if let Some(dconf) = lookup("dconf") {
                    let dconf_key = format!("/org/gnome/mutter/{KEY}");
                    let mut user_value =
                        capture(69, &dconf, "dconf", &gs(&["read", &dconf_key])).unwrap_or_default();
                    // One-time repair: the old script froze GNOME's old 5000
                    // into dconf, over the image's 20000. Exactly 5000, seen
                    // before the stamp exists, is read as that leftover; a
                    // user who sets 5000 later keeps it.
                    if !Path::new(os(&migrated)).exists()
                        && user_value == b"uint32 5000"
                        && succeeds(&gsettings, "gsettings", &gs(&["reset", SCHEMA, KEY]))
                    {
                        user_value.clear();
                    }
                    if mkdir_p(&state_dir, false) {
                        write_file(78, &migrated, b"");
                    }
                    if user_value.is_empty() {
                        current = b"default".to_vec();
                    }
                }
                if !mkdir_p(&state_dir, true) {
                    die_soft(&cat(&[b"could not create ", &state_dir]));
                }
                if !write_file(82, &state, &cat(&[&current, b"\n"])) {
                    die_soft(&cat(&[b"could not write ", &state]));
                }
            }
            if !succeeds(&gsettings, "gsettings", &gs(&["set", SCHEMA, KEY, HELD])) {
                die_soft(format!("could not set {KEY}; the dialog may still appear").as_bytes());
            }
            say(86, b"alive-timeout: frozen-window check suspended for this game")
        }
        b"release" => {
            if !is_file(&state) {
                die_soft(format!("nothing held; leaving {KEY} alone").as_bytes());
            }
            // $(cat "$STATE" 2>/dev/null): empty when it cannot be read.
            let mut raw = Vec::new();
            if let Ok(mut f) = std::fs::File::open(os(&state)) {
                let _ = f.read_to_end(&mut raw);
            }
            let saved = substitution(90, raw);
            if saved == b"default" {
                if succeeds(&gsettings, "gsettings", &gs(&["reset", SCHEMA, KEY])) {
                    rm_f(&state);
                    say(96, b"alive-timeout: frozen-window check back to the default");
                } else {
                    die_soft(&cat(&[
                        format!("could not reset {KEY}; state kept at ").as_bytes(),
                        &state,
                        b" for the next release",
                    ]));
                }
                std::process::exit(0);
            }
            // Refuse to restore a value that is not a gsettings uint32: a
            // corrupt state file must not be written back into dconf.
            let digit = |b: Option<&u8>| b.map_or(false, u8::is_ascii_digit);
            let value: &[u8] = if saved.starts_with(b"uint32 ") && digit(saved.get(7)) {
                &saved[7..]
            } else if digit(saved.first()) {
                &saved
            } else {
                rm_f(&state);
                die_soft(&cat(&[b"saved value '", &saved, b"' is not a timeout; discarded"]));
            };
            if succeeds(&gsettings, "gsettings", &[OsStr::new("set"), OsStr::new(SCHEMA), OsStr::new(KEY), os(value)]) {
                rm_f(&state);
                say(109, &cat(&[b"alive-timeout: frozen-window check restored to ", value, b"ms"]))
            } else {
                die_soft(&cat(&[
                    format!("could not restore {KEY}; state kept at ").as_bytes(),
                    &state,
                    b" for the next release",
                ]));
            }
        }
        _ => {
            err(b"usage: alive-timeout.sh hold|release");
            std::process::exit(2);
        }
    };
    // The script's status is its last command's: the closing echo.
    std::process::exit(if ok { 0 } else { 1 });
}
