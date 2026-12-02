//! doc-portal-watch: restart the document portal when it stops answering.
//! Run once a minute by pulsar-doc-portal-watch.timer, in the user's session.
//!
//! WHY THIS EXISTS. xdg-document-portal is how a Flatpak app gets at a file
//! the user opened with it: Nautilus or a file chooser registers the file, and
//! the app reads it through the portal's FUSE mount at $XDG_RUNTIME_DIR/doc.
//! On cherenkov (xdg-desktop-portal 1.22.1) it has broken two ways, and either
//! way every Flatpak app that is handed a file hangs (Loupe, NautilusPreviewer):
//!
//!   1. The mount vanishes while the service stays up (2026-10-01, 10-03).
//!   2. It deadlocks on itself (2026-10-04, 10-21, the same stack both times).
//!      document_add_full takes the document lock, app_has_file_access spawns
//!      a helper and runs a nested main loop until it exits, that loop
//!      dispatches a second AddFull, and the second document_add_full waits on
//!      the lock the first one holds. The mount stays, every read of it hangs,
//!      and the service ignores SIGTERM.
//!
//! Restarting the service clears both, so this does that, and only that. The
//! deadlock is upstream's; drop this once a portal release no longer hangs.
//!
//! HOW IT TELLS. Only a running portal is judged: it is D-Bus activated, and a
//! portal nothing has asked for yet is not broken. Then, in order:
//!   - the mount is gone from mountinfo. Read from mountinfo, never from the
//!     mount itself, which is what hangs.
//!   - GetMountPoint gets no answer within TIMEOUT seconds. Method calls run
//!     on the portal's main thread, the thread the deadlock holds, so this
//!     hangs exactly when file access does, and costs nothing when it works.
//!
//! HOW IT RESTARTS. SIGKILL, then start. A stop sends TERM, which the
//! deadlocked portal ignores, waits out the 45 s abort timeout and leaves a
//! core dump behind. Before the kill it saves the hung portal's stacks (if
//! eu-stack is there) for an upstream report.
//!
//! THE COST. A Flatpak app already running when the portal restarts keeps its
//! view of the old mount, which now fails with "Transport endpoint is not
//! connected": it cannot open or save files through the portal until it is
//! reopened. The notification names those apps, by their launchers' names, and
//! offers a "Quit and Reopen" button. Nothing is closed unless that is
//! clicked: the apps may be holding work (a game in Steam, a half-written
//! message), and closing them is the user's call.
//!
//! The button asks each app still running to quit through its own "quit"
//! action (org.freedesktop.Application.ActivateAction on the app's bus name),
//! which is what the app's Quit command and the dash's Quit both run, so an app
//! with unsaved work asks about it as it always does. It waits up to QUIT_WAIT
//! seconds, starts again each one that quit, and names the rest in a second
//! notification for the user to close: those either did not quit (a save
//! prompt may be up) or have no quit action to call (Steam, Electron apps).
//! Nothing is ever killed. A force-quit button for the rest would lose the very
//! work a save prompt is guarding, and closing an app by hand costs the user
//! one click more. One the user closed meanwhile stays closed, and a
//! background helper with no launcher (NautilusPreviewer) is only asked to
//! quit, and starts again the next time it is asked for.
//!
//! Every outside program the original ran by name still runs by that name
//! (systemctl, systemd-run, gdbus under timeout, flatpak, gio, notify-send,
//! eu-stack, id, date, sleep, sort), so the tests' stand-ins on PATH stand in
//! for them here too. sort stays a command because the order it gives follows
//! the user's locale (LC_COLLATE, Fedora's case folding), which std has no
//! way to reproduce. awk, grep, tr, mkdir and realpath are done in-process.
//! (Port of scripts/doc-portal-watch.sh; same checks, same commands, same lines.)

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const UNIT: &str = "xdg-document-portal.service";

/// The settings the original read at the top, each `${VAR:-default}`.
struct Config {
    timeout: String,
    mount: String,
    mountinfo: String,
    state: String,
    quit_wait: String,
    exports: String,
    /// When the program started, in whole seconds of wall clock: bash's
    /// SECONDS is the difference of two such readings.
    start: u64,
}

/// `${VAR:-}`: an empty variable counts as unset.
fn env(var: &str) -> Option<String> {
    std::env::var_os(var)
        .map(|v| v.to_string_lossy().into_owned())
        .filter(|v| !v.is_empty())
}

fn env_or(var: &str, default: impl FnOnce() -> String) -> String {
    env(var).unwrap_or_else(default)
}

/// One line on standard output. A write that fails (stdout closed) is let go,
/// as the original's echo failed and the script carried on.
fn log(msg: &str) {
    let _ = writeln!(std::io::stdout(), "doc-portal-watch: {msg}");
}

/// `$(cmd)`: its standard output less trailing newlines, and whether it
/// succeeded. Standard input stays the caller's, as in a shell; standard
/// error is the call site's to set (inherited where the original let it
/// through, null where it sent it to /dev/null).
fn capture(cmd: &mut Command) -> (bool, String) {
    match cmd.stdin(Stdio::inherit()).stdout(Stdio::piped()).output() {
        Ok(out) => (out.status.success(), subst(&out.stdout)),
        Err(_) => (false, String::new()),
    }
}

fn subst(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end_matches('\n').to_string()
}

/// A command's exit status as a shell reports it: 128 + the signal if killed.
fn rc(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// The lines of a command's output, as `mapfile -t` and grep read them: none
/// for no output, and no empty line after the last newline.
fn lines_of(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.strip_suffix('\n').unwrap_or(text).split('\n').map(str::to_string).collect()
}

/// `printf '%s\n' LINES | sort FLAG`, read back with `mapfile -t`.
fn sort(flag: &str, lines: &[String]) -> Vec<String> {
    let mut input = Vec::new();
    for l in lines {
        input.extend_from_slice(l.as_bytes());
        input.push(b'\n');
    }
    sort_bytes(flag, &input)
}

/// `... | sort FLAG` on raw input, read back with `mapfile -t`.
fn sort_bytes(flag: &str, input: &[u8]) -> Vec<String> {
    let Ok(mut child) = Command::new("sort")
        .arg(flag)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return Vec::new();
    };
    // sort reads all of its input before it writes anything, so this cannot
    // fill both pipes at once.
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    match child.wait_with_output() {
        Ok(out) => lines_of(&String::from_utf8_lossy(&out.stdout)),
        Err(_) => Vec::new(),
    }
}

/// `command -v NAME` for a program: some PATH folder holds a file of that
/// name (bash settles for one without the execute bit when it finds no other).
fn on_path(name: &str) -> bool {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':').any(|d| {
        let d = if d.is_empty() { "." } else { d };
        let p = Path::new(d).join(name);
        p.exists() && !p.is_dir()
    })
}

/// Seconds since the program started, as bash's SECONDS counts them.
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn seconds(cfg: &Config) -> i64 {
    now() as i64 - cfg.start as i64
}

/// A number as `[ ... -gt 0 ]` and `$(( ))` read a plain integer: blanks
/// around it, an optional sign, digits.
fn integer(s: &str) -> Option<i64> {
    s.trim_matches(|c: char| c == ' ' || c == '\t' || c == '\n').parse().ok()
}

/// QUIT_WAIT as `$((SECONDS + QUIT_WAIT))` reads a constant: blanks around
/// it, an optional sign, then 0x/0X for hex, a leading 0 for octal, BASE#DIGITS
/// for bases 2 to 64, else decimal, wrapping as bash's 64-bit arithmetic does.
/// Anything else (a variable name, an expression, a digit too big for its
/// base) is None.
fn arith_constant(s: &str) -> Option<i64> {
    let s = s.trim_matches(|c: char| c == ' ' || c == '\t' || c == '\n');
    let (neg, s) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let (base, digits) = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        (16, h)
    } else if let Some((b, d)) = s.split_once('#') {
        let b: u32 = b.parse().ok().filter(|b| (2..=64).contains(b))?;
        (b, d)
    } else if s.len() > 1 && s.starts_with('0') {
        (8, &s[1..])
    } else {
        (10, s)
    };
    if digits.is_empty() && base != 16 {
        return None;
    }
    let mut n: i64 = 0;
    for c in digits.chars() {
        // bash's digit values: 0-9, then a-z, A-Z, @, _ (letters of either
        // case are the same digit up to base 36).
        let v = match c {
            '0'..='9' => c as u32 - '0' as u32,
            'a'..='z' => c as u32 - 'a' as u32 + 10,
            'A'..='Z' if base <= 36 => c as u32 - 'A' as u32 + 10,
            'A'..='Z' => c as u32 - 'A' as u32 + 36,
            '@' => 62,
            '_' => 63,
            _ => return None,
        };
        if v >= base {
            return None;
        }
        n = n.wrapping_mul(base as i64).wrapping_add(v as i64);
    }
    Some(if neg { n.wrapping_neg() } else { n })
}

/// The folders Flatpak exports launchers to, word-split as the unquoted
/// `for d in $EXPORTS` splits them.
fn exports(cfg: &Config) -> Vec<String> {
    cfg.exports
        .split(|c| c == ' ' || c == '\t' || c == '\n')
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .collect()
}

fn launcher(cfg: &Config, app: &str) -> Option<String> {
    exports(cfg).into_iter().map(|d| format!("{d}/{app}.desktop")).find(|p| Path::new(p).exists())
}

/// The keys to try for the app's name, most specific first, as the desktop
/// entry spec looks them up for a locale like lang_COUNTRY.ENCODING@MODIFIER:
/// Name[de_DE@mod], Name[de_DE], Name[de@mod], Name[de], then Name.
fn name_keys(locale: &str) -> Vec<String> {
    let mut l = locale;
    let mut modifier = "";
    let mut country = "";
    if let Some(i) = l.find('@') {
        modifier = &l[i + 1..];
        l = &l[..i];
    }
    if let Some(i) = l.find('.') {
        l = &l[..i];
    }
    let mut lang = l;
    if let Some(i) = l.find('_') {
        lang = &l[..i];
        country = &l[i + 1..];
    }
    let mut keys = Vec::new();
    if !lang.is_empty() && lang != "C" && lang != "POSIX" {
        if !country.is_empty() && !modifier.is_empty() {
            keys.push(format!("Name[{lang}_{country}@{modifier}]"));
        }
        if !country.is_empty() {
            keys.push(format!("Name[{lang}_{country}]"));
        }
        if !modifier.is_empty() {
            keys.push(format!("Name[{lang}@{modifier}]"));
        }
        keys.push(format!("Name[{lang}]"));
    }
    keys.push("Name".to_string());
    keys
}

/// The Name= of a launcher in the [Desktop Entry] group, in the given locale:
/// the first value each key has (even an empty one) counts, and the first key
/// with a value that is not empty wins. Lines end at "\n" only; a "\r" stays.
fn desktop_name(desktop: &str, locale: &str) -> Option<String> {
    let text = std::fs::read(desktop).ok()?;
    let text = String::from_utf8_lossy(&text);
    let mut group = "";
    let mut val: HashMap<&str, &str> = HashMap::new();
    for line in text.split('\n') {
        if line.starts_with('[') {
            group = line;
            continue;
        }
        if group != "[Desktop Entry]" {
            continue;
        }
        let Some(i) = line.find('=') else { continue };
        let k = line[..i].trim_end_matches([' ', '\t']);
        let v = line[i + 1..].trim_start_matches([' ', '\t']);
        val.entry(k).or_insert(v);
    }
    name_keys(locale)
        .iter()
        .find_map(|k| val.get(k.as_str()).filter(|v| !v.is_empty()).map(|v| v.to_string()))
}

/// The app's Name= from its launcher, in the user's language when the launcher
/// has it, else the Flatpak ID: a helper with no launcher (NautilusPreviewer).
fn display_name(cfg: &Config, app: &str) -> String {
    let locale = env("LC_ALL").or_else(|| env("LC_MESSAGES")).or_else(|| env("LANG")).unwrap_or_default();
    launcher(cfg, app)
        .and_then(|d| desktop_name(&d, &locale))
        .unwrap_or_else(|| app.to_string())
}

/// "Steam" "Image Viewer" -> "Steam, Image Viewer". As the original's
/// `out+="${out:+, }$x"`, no separator goes in while the text is still empty,
/// so an empty name at the front leaves no ", " behind.
fn join(names: &[String]) -> String {
    let mut out = String::new();
    for x in names {
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(x);
    }
    out
}

/// The apps' names, alphabetical, for a notification.
fn names(cfg: &Config, apps: &[String]) -> String {
    let named: Vec<String> = apps.iter().map(|a| display_name(cfg, a)).collect();
    join(&sort("-f", &named))
}

/// `grep -x APP` on a line: the ID is a pattern, so each "." in it matches any
/// one character; the rest of a Flatpak ID's characters match themselves.
fn matches_id(app: &str, line: &str) -> bool {
    let (p, l): (Vec<char>, Vec<char>) = (app.chars().collect(), line.chars().collect());
    p.len() == l.len() && p.iter().zip(&l).all(|(p, l)| *p == '.' || p == l)
}

/// `flatpak ps --columns=application 2>/dev/null`: its output as it is (not
/// trimmed as `$(...)` would: the original piped it on), and whether it
/// succeeded.
fn flatpak_ps() -> (bool, Vec<u8>) {
    match Command::new("flatpak")
        .args(["ps", "--columns=application"])
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) => (out.status.success(), out.stdout),
        Err(_) => (false, Vec::new()),
    }
}

/// Whether APP is a running Flatpak app. `flatpak ps` has to succeed too: the
/// original's pipeline ran under pipefail. Every line counts, as grep reads
/// them, a blank one too (an instance with no app ID).
fn running(app: &str) -> bool {
    let (ok, out) = flatpak_ps();
    ok && lines_of(&String::from_utf8_lossy(&out)).iter().any(|l| matches_id(app, l))
}

/// Ask APP to quit through its own "quit" action, the one its Quit command
/// runs. Fails when there is nobody to ask: the app owns no bus name of its
/// own ID (Steam, Electron apps), or has no quit action. A call that times out
/// was asked: an app that puts up a modal save prompt from inside the action
/// answers only once the prompt is dealt with.
fn ask_to_quit(app: &str) -> bool {
    // Only an owned name: calling an unowned one could D-Bus activate the app.
    let (_, owner) = capture(
        Command::new("timeout")
            .args(["-k", "2", "10", "gdbus", "call", "--session", "--dest", "org.freedesktop.DBus"])
            .args(["--object-path", "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.NameHasOwner", app])
            .stderr(Stdio::null()),
    );
    if owner != "(true,)" {
        return false;
    }
    // GApplication's object path: org.gnome.Loupe -> /org/gnome/Loupe, - -> _
    let path: String = std::iter::once('/')
        .chain(app.chars().map(|c| match c {
            '.' => '/',
            '-' => '_',
            c => c,
        }))
        .collect();
    let out = Command::new("timeout")
        .args(["-k", "2", "10", "gdbus", "call", "--session", "--timeout", "5", "--dest", app])
        .args(["--object-path", &path, "--method", "org.freedesktop.Application.ActivateAction"])
        .args(["quit", "[]", "{}"])
        .stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    let Ok(out) = out else { return false };
    let err = subst(&out.stderr);
    let rc = rc(out.status);
    rc == 0 || rc == 124 || err.contains("Timeout was reached")
}

/// --offer APP...: the notification and its button. Run as a transient unit of
/// its own, because the click can come long after this check has finished.
fn offer(cfg: &Config, apps: &[String]) {
    let (ok, answer) = capture(
        Command::new("notify-send")
            .args(["--app-name=Pulsar", "--icon=dialog-warning", "--action=reopen=Quit and Reopen"])
            .arg("Pulsar restarted file access for Flatpak apps")
            .arg(format!("{} can't open or save files until reopened.", names(cfg, apps)))
            .stderr(Stdio::inherit()),
    );
    if !ok || answer != "reopen" {
        return;
    }
    let mut state: HashMap<&str, &str> = HashMap::new();
    let mut asked: Vec<&str> = Vec::new();
    for app in apps {
        // The list is from the restart; the click can come much later. One
        // the user has closed since is not started again.
        if !running(app) {
            log(&format!("{app} is closed already; not starting it"));
            continue;
        }
        if ask_to_quit(app) {
            log(&format!("asked {app} to quit"));
            state.insert(app, "asked");
            asked.push(app);
        } else {
            log(&format!("{app} has no quit action to call; leaving it open"));
            state.insert(app, "open");
        }
    }
    // Gone before it starts again, or the launch only opens another window in
    // the old sandbox, which still has the dead mount. Bounded: an app with a
    // save prompt up stays until the user answers it.
    let deadline = seconds(cfg).wrapping_add(arith_constant(&cfg.quit_wait).unwrap_or(0));
    let poll = env_or("PULSAR_DOC_PORTAL_POLL", || "0.5".to_string());
    while seconds(cfg) < deadline {
        if !asked.iter().any(|a| running(a)) {
            break;
        }
        let _ = Command::new("sleep").arg(&poll).status();
    }
    for app in &asked {
        if running(app) {
            log(&format!("{app} is still open; leaving it to the user"));
            state.insert(app, "open");
            continue;
        }
        if let Some(desktop) = launcher(cfg, app) {
            log(&format!("reopening {app}"));
            let _ = Command::new("gio").args(["launch", &desktop]).status();
        } else {
            log(&format!("{app} quit and has no launcher; not starting it"));
        }
    }
    let left: Vec<String> = apps.iter().filter(|a| state.get(a.as_str()) == Some(&"open")).cloned().collect();
    if left.is_empty() {
        return;
    }
    let _ = Command::new("notify-send")
        .args(["--app-name=Pulsar", "--icon=dialog-warning", "Close and reopen these apps yourself"])
        .arg(format!(
            "Still open: {}. They can't open or save files until you reopen them.",
            names(cfg, &left)
        ))
        .status();
}

/// Whether mountinfo lists a mount at MOUNT (field 5 is the mount point). A
/// mountinfo that can't be read counts as no mount, as the awk that read it
/// failed.
fn mounted(cfg: &Config) -> bool {
    let Ok(info) = std::fs::read(&cfg.mountinfo) else { return false };
    info.split(|b| *b == b'\n').any(|line| {
        line.split(|b| *b == b' ' || *b == b'\t').filter(|f| !f.is_empty()).nth(4) == Some(cfg.mount.as_bytes())
    })
}

/// Whether the portal answers GetMountPoint within TIMEOUT seconds.
fn answers(cfg: &Config) -> bool {
    Command::new("timeout")
        .args(["-k", "2", &cfg.timeout, "gdbus", "call", "--session"])
        .args(["--dest", "org.freedesktop.portal.Documents", "--object-path", "/org/freedesktop/portal/documents"])
        .args(["--method", "org.freedesktop.portal.Documents.GetMountPoint"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `realpath "$0"`: the path this program was started by, made absolute with
/// links resolved. bash's $0 is the path the script was run by; a binary's is
/// argv[0]. A bare name (found on PATH) has no folder to resolve it against,
/// so it is the running binary's own path. When the path can't be resolved,
/// realpath said why on standard error and printed nothing, and the original
/// passed that empty string on.
fn self_path() -> String {
    let arg0 = std::env::args_os().next().unwrap_or_default();
    if !arg0.as_encoded_bytes().contains(&b'/') {
        if let Ok(p) = std::env::current_exe() {
            return p.to_string_lossy().into_owned();
        }
    }
    match realpath(Path::new(&arg0), 0) {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(e) => {
            let why = e.to_string();
            let why = why.split(" (os error").next().unwrap_or(&why);
            eprintln!("realpath: {}: {why}", arg0.to_string_lossy());
            String::new()
        }
    }
}

/// GNU realpath's default: every component but the last has to exist. A last
/// component that is missing is kept as it is, and a link whose target is
/// missing resolves to that target by the same rule.
fn realpath(p: &Path, depth: u32) -> std::io::Result<std::path::PathBuf> {
    let err = match std::fs::canonicalize(p) {
        Ok(r) => return Ok(r),
        Err(e) => e,
    };
    if err.kind() != std::io::ErrorKind::NotFound || depth > 40 {
        return Err(err);
    }
    let parent = match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let Some(name) = p.file_name() else { return Err(err) };
    match std::fs::symlink_metadata(p) {
        // A dangling link: its target, read against the link's folder.
        Ok(m) if m.file_type().is_symlink() => realpath(&parent.join(std::fs::read_link(p)?), depth + 1),
        Ok(_) => Err(err),
        Err(_) => Ok(std::fs::canonicalize(parent)?.join(name)),
    }
}

fn systemctl(args: &[&str]) -> bool {
    Command::new("systemctl").arg("--user").args(args).status().is_ok_and(|s| s.success())
}

fn main() -> ExitCode {
    let start = now();
    let home = env_or("HOME", String::new);
    let cfg = Config {
        timeout: env_or("PULSAR_DOC_PORTAL_TIMEOUT", || "15".to_string()),
        mount: format!(
            "{}/doc",
            env_or("XDG_RUNTIME_DIR", || format!("/run/user/{}", capture(Command::new("id").arg("-u").stderr(Stdio::inherit())).1))
        ),
        mountinfo: env_or("PULSAR_MOUNTINFO", || "/proc/self/mountinfo".to_string()),
        state: format!("{}/pulsar", env_or("XDG_STATE_HOME", || format!("{home}/.local/state"))),
        quit_wait: env_or("PULSAR_DOC_PORTAL_QUIT_WAIT", || "20".to_string()),
        // Where Flatpak exports the launchers of user and system installs.
        exports: env_or("PULSAR_FLATPAK_EXPORTS", || {
            format!(
                "{}/flatpak/exports/share/applications /var/lib/flatpak/exports/share/applications",
                env_or("XDG_DATA_HOME", || format!("{home}/.local/share"))
            )
        }),
        start,
    };

    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if args.first().map(String::as_str) == Some("--offer") {
        offer(&cfg, &args[1..]);
        return ExitCode::SUCCESS;
    }

    if !systemctl(&["is-active", "--quiet", UNIT]) {
        return ExitCode::SUCCESS;
    }

    let reason = if !mounted(&cfg) {
        format!("its mount at {} is gone", cfg.mount)
    } else if !answers(&cfg) {
        format!("it did not answer GetMountPoint within {}s", cfg.timeout)
    } else {
        return ExitCode::SUCCESS;
    };

    log(&format!("restarting {UNIT}: {reason}"));

    let (_, pid) = capture(
        Command::new("systemctl")
            .args(["--user", "show", "-p", "MainPID", "--value", UNIT])
            .stderr(Stdio::inherit()),
    );
    let pid = if pid.is_empty() { "0".to_string() } else { pid };
    if on_path("eu-stack") && integer(&pid).is_some_and(|p| p > 0) {
        let _ = std::fs::create_dir_all(&cfg.state);
        let (_, stamp) = capture(Command::new("date").arg("+%Y%m%d-%H%M%S").stderr(Stdio::inherit()));
        let stacks = format!("{}/doc-portal-hang-{stamp}.txt", cfg.state);
        if let Ok(file) = std::fs::File::create(&stacks) {
            let saved = file.try_clone().is_ok_and(|err| {
                Command::new("timeout")
                    .args(["-k", "2", "30", "eu-stack", "-p", &pid])
                    .stdout(file)
                    .stderr(err)
                    .status()
                    .is_ok_and(|s| s.success())
            });
            if saved {
                log(&format!("its stacks are in {stacks}"));
            }
        }
    }

    // Read before the restart: these are the apps holding the old mount.
    // flatpak ps's output goes to sort -u as it is, blank lines and all.
    let (_, ps) = flatpak_ps();
    let apps = sort_bytes("-u", &ps);

    systemctl(&["kill", "--signal=SIGKILL", UNIT]);
    if !systemctl(&["restart", UNIT]) {
        log("the portal did not come back");
        return ExitCode::FAILURE;
    }
    log("restarted");

    // KillMode=process: the apps the button starts again are children of this
    // unit until Flatpak moves them into scopes of their own, and must outlive it.
    if !apps.is_empty() && on_path("notify-send") {
        let (_, epoch) = capture(Command::new("date").arg("+%s").stderr(Stdio::inherit()));
        let me = self_path();
        let offered = Command::new("systemd-run")
            .args(["--user", "--collect", "--quiet", "-p", "KillMode=process"])
            .arg(format!("--unit=pulsar-doc-portal-reopen-{epoch}"))
            .args(["--", &me, "--offer"])
            .args(&apps)
            .status()
            .is_ok_and(|s| s.success());
        if !offered {
            log(&format!("could not offer to reopen {}", apps.join(" ")));
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_wait_reads_as_bash_arithmetic_reads_a_constant() {
        for (s, want) in [
            ("20", Some(20)),
            (" 5 ", Some(5)),
            ("-1", Some(-1)),
            ("+3", Some(3)),
            ("0", Some(0)),
            ("010", Some(8)),
            ("0x3", Some(3)),
            ("0X1f", Some(31)),
            ("2#101", Some(5)),
            ("36#Z", Some(35)),
            ("64#_", Some(63)),
            ("08", None),
            ("2.5", None),
            ("", None),
            ("abc", None),
            ("1#1", None),
        ] {
            assert_eq!(arith_constant(s), want, "{s:?}");
        }
    }

    #[test]
    fn join_puts_no_separator_before_the_first_text() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(join(&v(&["Steam", "Image Viewer"])), "Steam, Image Viewer");
        assert_eq!(join(&v(&["", "Steam"])), "Steam");
        assert_eq!(join(&v(&["", "", "Steam", "Discord"])), "Steam, Discord");
        assert_eq!(join(&v(&["Steam", ""])), "Steam, ");
        assert_eq!(join(&v(&[])), "");
    }
}
