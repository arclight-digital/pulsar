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
//! HOME under set -u, a child killed by a signal, its start-up warnings).
//! All three are kept, in the caller's language (text.rs), with the
//! original's line numbers in bash's. gsettings and dconf are found the way
//! bash's `command -v` finds them, and run with what bash gave its children:
//! SHLVL one higher, `_` naming the command, PWD set, the caller's closed
//! descriptors still closed and an inherited ignored SIGPIPE still ignored.
//! (Port of scripts/alive-timeout.sh; same verbs, same lines, same exit codes.)

mod sys;
mod text;

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use text::{tr, Arg};

const SCHEMA: &str = "org.gnome.mutter";
const KEY: &str = "check-alive-timeout";
const HELD: &str = "0";

// What the process started with, read from .init_array, which runs before
// std's start-up: std sets SIGPIPE to ignored, and reopens a closed stdin,
// stdout or stderr on /dev/null.
//
// bash keeps the SIGPIPE disposition it started with: by default a write to
// a closed pipe kills it; ignored (systemd ignores it for services, and a
// service's children inherit that), echo fails with EPIPE, silently, the
// script's status is 1, and its children start with it ignored too.
//
// A descriptor the caller closed stays closed under bash: echo to a closed
// stdout fails with EBADF, and gsettings and dconf start without it.
static SIGPIPE_WAS_IGNORED: AtomicBool = AtomicBool::new(false);
static CLOSED: [AtomicBool; 3] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];

extern "C" fn read_start_state() {
    let was = unsafe {
        let was = sys::signal(sys::SIGPIPE, sys::SIG_IGN);
        sys::signal(sys::SIGPIPE, was);
        was
    };
    SIGPIPE_WAS_IGNORED.store(was == sys::SIG_IGN, Relaxed);
    for (fd, closed) in CLOSED.iter().enumerate() {
        closed.store(unsafe { sys::fcntl(fd as i32, sys::F_GETFD) } == -1, Relaxed);
    }
}

#[used]
#[link_section = ".init_array"]
static READ_START_STATE: extern "C" fn() = read_start_state;

fn was_closed(fd: usize) -> bool {
    CLOSED[fd].load(Relaxed)
}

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

// bash words "$0: line N: " three ways, each its own catalog message, and
// a translation can tell them apart (French puts a space before the second
// colon in two of them): its own errors and warnings (error_prolog), a
// builtin's errors (builtin_error) and a job's status (report_signal).

/// A line bash itself prints: "$0: line N: message".
fn bash_err(lineno: u32, msg: &[u8]) {
    err(&cat(&[argv0().as_bytes(), b":", &tr("bash", " line "), format!("{lineno}: ").as_bytes(), msg]));
}

/// A builtin's failed write on line N: "$0: line N: printf: write error:
/// <reason>".
fn write_error(lineno: u32, builtin: &str, e: &io::Error) {
    let line = text::fill(&tr("bash", "line %d: "), &[Arg::D(lineno.into())]);
    let what = cat(&[builtin.as_bytes(), b": ", &tr("bash", "write error"), b": ", &errtext(e)]);
    err(&cat(&[argv0().as_bytes(), b": ", &line, &what]));
}

/// echo on line `lineno`: false when the write failed, after bash's
/// "echo: write error" line (which bash leaves out for a broken pipe), so the
/// caller can return echo's status.
fn say(lineno: u32, line: &[u8]) -> bool {
    let result = if was_closed(1) {
        Err(io::Error::from_raw_os_error(sys::EBADF))
    } else {
        let mut o = io::stdout().lock();
        o.write_all(&cat(&[line, b"\n"])).and_then(|_| o.flush())
    };
    match result {
        Ok(()) => true,
        Err(e) => {
            if e.kind() != io::ErrorKind::BrokenPipe {
                write_error(lineno, "echo", &e);
            }
            false
        }
    }
}

fn die_soft(msg: &[u8]) -> ! {
    err(&cat(&[b"alive-timeout: ", msg]));
    std::process::exit(0);
}

/// The C library's text for an error, in bash's locale.
fn errtext(e: &io::Error) -> Vec<u8> {
    match e.raw_os_error() {
        Some(n) => text::strerror(n),
        None => e.to_string().into_bytes(),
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
    let c = sys::cstring(p.as_os_str().as_bytes());
    unsafe { sys::eaccess(c.as_ptr(), sys::X_OK) == 0 }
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

/// What bash changed in the environment it passed on, worked out once at
/// start-up the way bash does.
struct Exports {
    shlvl: String,
    /// PWD, when bash replaced (or added) it.
    pwd: Option<OsString>,
    /// OLDPWD in the environment that is not a folder: bash drops it.
    drop_oldpwd: bool,
}

/// bash's legal_number: optional leading space and sign, digits, optional
/// trailing blanks, no overflow.
fn legal_number(s: &[u8]) -> Option<i64> {
    let t = s.iter().position(|b| !matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')).unwrap_or(s.len());
    let body = &s[t..];
    let end = body.iter().rposition(|b| !matches!(b, b' ' | b'\t')).map_or(0, |i| i + 1);
    let body = &body[..end];
    let digits = body.strip_prefix(b"-").or_else(|| body.strip_prefix(b"+")).unwrap_or(body);
    if s.is_empty() || digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(body).ok()?.trim_start_matches('+').parse().ok()
}

/// bash's start-up: SHLVL (adjust_shell_level), PWD (set_pwd) and OLDPWD,
/// with its "shell level too high" warning.
fn exports() -> Exports {
    let old = std::env::var_os("SHLVL").and_then(|v| legal_number(v.as_bytes())).unwrap_or(0);
    // shell_level is an int in bash: old_level + 1 wraps there.
    let mut level = old.wrapping_add(1) as i32;
    if level < 0 {
        level = 0;
    } else if level >= 1000 {
        let msg = text::fill(&tr("bash", "shell level (%d) too high, resetting to 1"), &[Arg::D(level.into())]);
        err(&cat(&[b"bash: ", &tr("bash", "warning: "), &msg]));
        level = 1;
    }

    // An imported PWD that is absolute and names the current folder stays;
    // anything else becomes the current folder.
    let same_as_cwd = |p: &OsStr| {
        let (Ok(a), Ok(b)) = (std::fs::metadata(p), std::fs::metadata(".")) else { return false };
        a.dev() == b.dev() && a.ino() == b.ino()
    };
    let pwd = match std::env::var_os("PWD") {
        Some(p) if p.as_bytes().first() == Some(&b'/') && same_as_cwd(&p) => None,
        _ => std::env::current_dir().ok().map(PathBuf::into_os_string),
    };
    let drop_oldpwd = std::env::var_os("OLDPWD").is_some_and(|p| !Path::new(&p).is_dir());
    Exports { shlvl: level.to_string(), pwd, drop_oldpwd }
}

fn bash_exports() -> &'static Exports {
    static E: std::sync::OnceLock<Exports> = std::sync::OnceLock::new();
    E.get_or_init(exports)
}

/// A command run by its name ($0 is the bare name, as bash passes it), with
/// stderr thrown away (every call in the original has 2>/dev/null), in the
/// environment and with the descriptors and SIGPIPE bash would have given it.
fn command(path: &Path, name: &str, args: &[&OsStr], substitution: bool) -> Command {
    let mut c = Command::new(path);
    c.arg0(name).args(args).stdin(Stdio::inherit()).stderr(Stdio::null());
    let e = bash_exports();
    c.env("SHLVL", &e.shlvl).env("_", path);
    if let Some(pwd) = &e.pwd {
        c.env("PWD", pwd);
    }
    if e.drop_oldpwd {
        c.env_remove("OLDPWD");
    }
    // A command substitution's pipe fills a closed stdin (capture), so only
    // a plain command starts without one.
    let close_stdin = !substitution && was_closed(0);
    let close_stdout = !substitution && was_closed(1);
    let ignore_sigpipe = SIGPIPE_WAS_IGNORED.load(Relaxed);
    if close_stdin || close_stdout || ignore_sigpipe {
        // Runs in the child after std has set up its stdio and reset
        // SIGPIPE to the default.
        unsafe {
            c.pre_exec(move || {
                if close_stdin {
                    sys::close(0);
                }
                if close_stdout {
                    sys::close(1);
                }
                if ignore_sigpipe {
                    sys::signal(sys::SIGPIPE, sys::SIG_IGN);
                }
                Ok(())
            });
        }
    }
    c
}

/// $(...): the output with NUL bytes dropped (bash warns about them) and
/// trailing newlines cut.
fn substitution(lineno: u32, mut out: Vec<u8>) -> Vec<u8> {
    if out.contains(&0) {
        let msg = tr("bash", "command substitution: ignored null byte in input");
        bash_err(lineno, &cat(&[&tr("bash", "warning: "), &msg]));
        out.retain(|&b| b != 0);
    }
    while out.last() == Some(&b'\n') {
        out.pop();
    }
    out
}

/// x=$(cmd) || ...: the output, or None when cmd failed or could not run.
/// bash says nothing about a command substitution killed by a signal.
/// With stdin closed, bash's pipe for $(...) takes descriptor 0, so the
/// command reads from the read end of its own output pipe; that is kept.
fn capture(lineno: u32, path: &Path, name: &str, args: &[&OsStr]) -> Option<Vec<u8>> {
    let (mut r, w) = io::pipe().ok()?;
    let mut c = command(path, name, args, true);
    c.stdout(w);
    if was_closed(0) {
        c.stdin(r.try_clone().ok()?);
    }
    let child = c.spawn();
    // The Command holds the write end: drop it so the read sees the end.
    drop(c);
    let mut child = child.ok()?;
    let mut out = Vec::new();
    let _ = r.read_to_end(&mut out);
    let status = child.wait().ok()?;
    let text = substitution(lineno, out);
    status.success().then_some(text)
}

/// cmd 2>/dev/null as a condition; its stdout is the script's. `source` is
/// the command as bash prints it back in a job-status line.
fn succeeds(path: &Path, name: &str, args: &[&OsStr], source: &str) -> bool {
    let Ok(mut child) = command(path, name, args, false).stdout(Stdio::inherit()).spawn() else {
        return false;
    };
    let pid = child.id();
    let Ok(status) = child.wait() else { return false };
    if let Some(sig) = status.signal() {
        report_signal(pid, sig, status.core_dumped(), source);
    }
    status.success()
}

/// The line a non-interactive bash prints when a foreground command dies by
/// a signal: none for SIGINT or SIGPIPE; for SIGTERM the status and the
/// command; for the rest "$0: line 56: <pid> <status> <command>" (line 56
/// being the case statement all four calls sit in). The status is padded
/// to 27 bytes, or followed by as many spaces as it overruns them.
fn report_signal(pid: u32, sig: i32, core: bool, source: &str) {
    if sig == sys::SIGINT || sig == sys::SIGPIPE {
        return;
    }
    let prefix = (sig != sys::SIGTERM).then(|| {
        let name = argv0();
        text::fill(&tr("bash", "%s: line %d: "), &[Arg::S(name.as_bytes()), Arg::D(56)])
    });
    let core = core.then(|| tr("bash", "(core dumped) "));
    err(&job_line(prefix.as_deref(), pid, &text::strsignal(sig), core.as_deref(), source));
}

/// The job-status line from its parts: the prefix and pid (absent for
/// SIGTERM), the status padded to 27 bytes, "(core dumped) " when the
/// command left a core, and the command.
fn job_line(prefix: Option<&[u8]>, pid: u32, status: &[u8], core: Option<&[u8]>, source: &str) -> Vec<u8> {
    let mut line = Vec::new();
    if let Some(prefix) = prefix {
        line.extend_from_slice(prefix);
        line.extend_from_slice(format!("{pid:>5} ").as_bytes());
    }
    line.extend_from_slice(status);
    line.extend(std::iter::repeat(b' ').take((27 - status.len() as isize).unsigned_abs()));
    line.extend_from_slice(core.unwrap_or_default());
    line.extend_from_slice(source.as_bytes());
    line
}

#[cfg(test)]
mod tests {
    use super::job_line;

    const SET: &str = r#"gsettings set "$SCHEMA" "$KEY" "$HELD" 2> /dev/null"#;

    // The forms bash 5.3 printed. The probes could not leave a core on the
    // build host, so the core-dumped form is the one the verifier recorded.
    #[test]
    fn job_lines_are_padded_and_marked_as_bash_marks_them() {
        let line = |prefix: Option<&[u8]>, pid, status: &str, core: Option<&[u8]>| {
            String::from_utf8(job_line(prefix, pid, status.as_bytes(), core, SET)).unwrap()
        };
        let p: &[u8] = b"/x/alive-timeout.sh: line 56: ";
        assert_eq!(
            line(Some(p), 4153787, "Segmentation fault", Some(b"(core dumped) ")),
            format!("/x/alive-timeout.sh: line 56: 4153787 Segmentation fault{}(core dumped) {SET}", " ".repeat(9))
        );
        // A pid under five digits is right-aligned in five.
        assert_eq!(line(Some(p), 10, "Killed", None), format!("/x/alive-timeout.sh: line 56:    10 Killed{}{SET}", " ".repeat(21)));
        assert_eq!(line(None, 1, "Terminated", None), format!("Terminated{}{SET}", " ".repeat(17)));
        // A status longer than 27 bytes is followed by as many spaces as it
        // overruns them (German's 44-byte SIGXFSZ, 17 spaces).
        let long = "Die maximale Dateigröße ist überschritten";
        assert_eq!(long.len(), 44);
        assert_eq!(line(Some(p), 99999, long, None), format!("/x/alive-timeout.sh: line 56: 99999 {long}{}{SET}", " ".repeat(17)));
        // Exactly 27: none.
        assert_eq!(line(None, 1, "Exception en point flottant", None), format!("Exception en point flottant{SET}"));
    }
}

/// Sets the umask for the life of the value, and puts the old one back.
struct Umask(u32);

impl Umask {
    fn set(mask: u32) -> Umask {
        Umask(unsafe { sys::umask(mask) })
    }
}

impl Drop for Umask {
    fn drop(&mut self) {
        unsafe { sys::umask(self.0) };
    }
}

/// mkdir -p, with coreutils' error line when it fails: each missing parent
/// is made in turn, and the one that cannot be made or entered is named.
/// coreutils makes the parents with u+wx whatever the umask, so it can go on
/// into them; the last folder gets 0777 less the umask.
fn mkdir_p(dir: &[u8], loud: bool) -> bool {
    let fail = |at: &[u8], e: &io::Error| {
        if loud {
            err(&text::mkdir_error(at, e.raw_os_error().unwrap_or(0)));
        }
        false
    };
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o777);
    let umask = Umask::set(0).0;
    {
        let _parents_umask = Umask::set(umask & !0o300);
        // Every parent: each prefix that ends just before a slash with more
        // of the name after it, the leading "/" aside.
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
    }
    let _final_umask = Umask::set(umask);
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
            err(&text::rm_error(path, e.raw_os_error().unwrap_or(0)));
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
            bash_err(lineno, &cat(&[path, b": ", &errtext(&e)]));
            return false;
        }
    };
    if data.is_empty() {
        return true;
    }
    match f.write_all(data) {
        Ok(()) => true,
        Err(e) => {
            write_error(lineno, "printf", &e);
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
    if !SIGPIPE_WAS_IGNORED.load(Relaxed) {
        unsafe { sys::signal(sys::SIGPIPE, sys::SIG_DFL) };
    }

    // bash's start-up, before the first line of the script runs.
    if let Some(warning) = text::bash_locale() {
        err(&warning);
    }
    bash_exports();

    // ${PULSAR_ALIVE_STATE_DIR:-${XDG_STATE_HOME:-${HOME}/.local/state}/pulsar},
    // under set -u, so an unset HOME is fatal only when it is needed.
    let state_dir = nonempty("PULSAR_ALIVE_STATE_DIR").unwrap_or_else(|| {
        let base = nonempty("XDG_STATE_HOME").unwrap_or_else(|| match std::env::var_os("HOME") {
            Some(home) => cat(&[home.as_bytes(), b"/.local/state"]),
            None => {
                bash_err(46, &text::fill(&tr("bash", "%s: unbound variable"), &[Arg::S(b"HOME")]));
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
                        && succeeds(
                            &gsettings,
                            "gsettings",
                            &gs(&["reset", SCHEMA, KEY]),
                            r#"gsettings reset "$SCHEMA" "$KEY" 2> /dev/null"#,
                        )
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
            if !succeeds(
                &gsettings,
                "gsettings",
                &gs(&["set", SCHEMA, KEY, HELD]),
                r#"gsettings set "$SCHEMA" "$KEY" "$HELD" 2> /dev/null"#,
            ) {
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
                if succeeds(
                    &gsettings,
                    "gsettings",
                    &gs(&["reset", SCHEMA, KEY]),
                    r#"gsettings reset "$SCHEMA" "$KEY" 2> /dev/null"#,
                ) {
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
            if succeeds(
                &gsettings,
                "gsettings",
                &[OsStr::new("set"), OsStr::new(SCHEMA), OsStr::new(KEY), os(value)],
                r#"gsettings set "$SCHEMA" "$KEY" "${saved#uint32 }" 2> /dev/null"#,
            ) {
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
