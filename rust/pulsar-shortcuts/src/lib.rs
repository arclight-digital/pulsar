//! pulsar-shortcuts: offer Pulsar's keyboard shortcuts to an account, once
//! each.
//!
//! Run at login by pulsar-shortcuts.service. Each shortcut is offered once
//! per account: bound as a GNOME custom shortcut (Settings > Keyboard >
//! Custom Shortcuts, where it can be changed or removed) if nothing in the
//! account already answers to its keys, and remembered either way in
//! ~/.local/state/pulsar/shortcuts. A shortcut the person removed, or
//! rebound, stays as they left it; one whose keys were taken is not tried
//! again.
//!
//! When an existing account gets new shortcuts, one notification names
//! them; a new one gets the welcome window instead.
//!
//! Super+Space, where Spotlight-style launchers live, is GNOME's "switch
//! keyboard layout" by default. The command menu takes it only from an
//! account with one layout (where switching does nothing) that has not
//! rebound it, and leaves the layout switch its other keys (Shift+Super+Space
//! still cycles layouts, the other way round). With several layouts, or a
//! binding of the person's own, the menu gets Super+/ instead.
//!
//! The theme picker's Super+T is not here: pulsar-theme binds it with the
//! first theme, and its revert removes it.
//!
//! ```text
//! pulsar-shortcuts            offer what this account has not been offered
//! pulsar-shortcuts --list     each shortcut, its keys, and what happened
//! ```
//!
//! Every setting is read and written through the gsettings command, as the
//! original did, so a stand-in gsettings on PATH (or GSETTINGS_BACKEND and
//! GSETTINGS_SCHEMA_DIR) sees the same calls. Where the original's Python
//! decided something (an uncaught exception's exit 1 and last traceback
//! line, its buffered stdout, strict UTF-8, its whitespace and line
//! breaks), this does as it did.
//! (Port of scripts/pulsar-shortcuts; same arguments, gsettings calls,
//! notification, state file, output and exit codes.)

pub mod out;
pub mod pystr;
pub mod run;
pub mod unicode;

use run::Raised;
use std::collections::BTreeSet;
use std::ffi::{CStr, OsStr, OsString};
use std::io::Write;
use std::os::fd::IntoRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const LIBEXEC: &str = "/usr/libexec/pulsar";
pub const USAGE: &str = "usage: pulsar-shortcuts [--list]";

/// A shortcut: its id, its name (as Settings shows it), its command, and
/// the keys to try in order, each with how the notification says them.
pub struct Shortcut {
    pub id: &'static str,
    pub name: &'static str,
    pub command: String,
    pub keys: &'static [(&'static str, &'static str)],
}

pub fn shortcuts() -> [Shortcut; 2] {
    [
        Shortcut {
            id: "pulsar-menu",
            name: "Open Pulsar Commands",
            command: format!("{LIBEXEC}/pulsar-menu"),
            keys: &[("<Super>space", "Super+Space"), ("<Super>slash", "Super+/")],
        },
        Shortcut {
            id: "pulsar-screen-text",
            name: "Copy text from the screen",
            command: format!("{LIBEXEC}/pulsar-screen text"),
            keys: &[("<Super>Print", "Super+Print")],
        },
    ]
}

/// The one binding a Pulsar shortcut may take over, and when (see claimable)
pub const LAYOUT_SWITCH: (&str, &str) = ("org.gnome.desktop.wm.keybindings", "switch-input-source");
pub const MK: &str = "org.gnome.settings-daemon.plugins.media-keys";
pub const MK_PATH: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings";
/// Every schema whose keys a chord could already belong to (as
/// pulsar-theme's picker checks: the Shell, mutter and settings-daemon).
pub const KEYBINDING_SCHEMAS: [&str; 5] = [
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.shell.keybindings",
    "org.gnome.mutter.keybindings",
    "org.gnome.mutter.wayland.keybindings",
    MK,
];

/// The login screen's own accounts (GDM's dynamic greeter users): never a
/// person's. range(60578, 60706): 60578 to 60705.
pub fn greeter_uid(uid: u32) -> bool {
    (60578..60706).contains(&uid)
}

// ---------------------------------------------------------------------------
// Where the state is
// ---------------------------------------------------------------------------

/// XDG_STATE_HOME (an empty one counts as unset), else $HOME/.local/state,
/// with HOME /nonexistent when unset (os.path.join: an empty HOME leaves
/// the path relative).
pub fn state_base() -> PathBuf {
    if let Some(v) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    let home = std::env::var_os("HOME").unwrap_or_else(|| OsString::from("/nonexistent"));
    let mut p = home.into_encoded_bytes();
    if !p.is_empty() && !p.ends_with(b"/") {
        p.push(b'/');
    }
    p.extend_from_slice(b".local/state");
    PathBuf::from(OsStr::from_bytes(&p))
}

pub fn state_file() -> PathBuf {
    state_base().join("pulsar").join("shortcuts")
}

/// str() of a pathlib.Path, as an exception names it: repeated slashes and
/// "." parts gone, no slash at the end, "//" kept at the start (POSIX
/// leaves it to the system), "." for nothing.
pub fn path_str(p: &Path) -> String {
    let s = p.as_os_str().as_bytes();
    let lead: &[u8] = if s.starts_with(b"//") && !s.starts_with(b"///") {
        b"//"
    } else if s.starts_with(b"/") {
        b"/"
    } else {
        b""
    };
    let parts: Vec<&[u8]> = s.split(|&b| b == b'/').filter(|c| !c.is_empty() && *c != b".").collect();
    let mut out = lead.to_vec();
    out.extend_from_slice(&parts.join(&b'/'));
    if out.is_empty() {
        out.push(b'.');
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn os_error_at(e: &std::io::Error, p: &Path) -> Raised {
    run::os_error(e.raw_os_error().unwrap_or(libc::EIO), OsStr::new(&path_str(p)))
}

/// A first login: the welcome window is coming, or just came, and it is the
/// one greeting (see pulsar-welcome.service).
pub fn new_account() -> bool {
    let base = state_base();
    if base.join("pulsar-theme").join("welcome.pending").exists() {
        return true;
    }
    let Ok(m) = std::fs::metadata(base.join("pulsar-welcome").join("shown.json")) else {
        return false;
    };
    let secs = |t: std::time::SystemTime| match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs_f64(),
        Err(e) => -e.duration().as_secs_f64(),
    };
    // a time in the future counts as just now
    let mtime = m.modified().map(secs).unwrap_or(0.0);
    secs(std::time::SystemTime::now()) - mtime < 600.0
}

// ---------------------------------------------------------------------------
// gsettings
// ---------------------------------------------------------------------------

/// Why a step stopped: RuntimeError, which the original caught (a gsettings
/// that failed), or an exception it didn't.
#[derive(Debug)]
pub enum Fail {
    Runtime(String),
    Raised(Raised),
}

impl From<Raised> for Fail {
    fn from(r: Raised) -> Fail {
        Fail::Raised(r)
    }
}

/// Both outputs as text=True decodes them (stdout first), or the
/// UnicodeDecodeError.
fn decoded(r: &run::Output) -> Result<(String, String), Raised> {
    let dec = |b: &[u8]| pystr::text(b).map_err(|m| Raised::new("UnicodeDecodeError", m));
    let stdout = dec(&r.stdout)?;
    let stderr = dec(&r.stderr)?;
    Ok((stdout, stderr))
}

/// `gsettings args...`: its output, stripped; RuntimeError when it fails.
pub fn gsettings(args: &[&str]) -> Result<String, Fail> {
    let mut argv: Vec<&OsStr> = vec![OsStr::new("gsettings")];
    argv.extend(args.iter().map(OsStr::new));
    let r = run::capture(&argv, None)?;
    let (stdout, stderr) = decoded(&r)?;
    if r.code != 0 {
        return Err(Fail::Runtime(format!("gsettings {}: {}", args.join(" "), pystr::strip(&stderr))));
    }
    Ok(pystr::strip(&stdout).to_string())
}

fn gv_list_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"'((?:[^'\\]|\\.)*)'").unwrap())
}

/// A GVariant string list as gsettings prints it: "@as []" or "['a', 'b']".
/// Each item as written, escapes and all.
pub fn gv_list(text: &str) -> Vec<String> {
    gv_list_re().captures_iter(text).map(|c| c[1].to_string()).collect()
}

/// A GVariant string: quoted, its backslashes and quotes escaped.
pub fn gv_str(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

pub fn reloc(path: &str) -> String {
    format!("{MK}.custom-keybinding:{path}")
}

/// A chord as GNOME matches it: its modifiers as a set, and its key, all
/// lower case. Pulsar's shortcuts use Super alone; a Ctrl one would need
/// <Primary> and <Control> folded together here.
pub fn accel_key(a: &str) -> (BTreeSet<String>, String) {
    static MODS: OnceLock<regex::Regex> = OnceLock::new();
    let re = MODS.get_or_init(|| regex::Regex::new(r"<([^>]+)>").unwrap());
    let mods = re.captures_iter(a).map(|c| c[1].to_lowercase()).collect();
    let key = re.replace_all(a, "").to_lowercase();
    (mods, key)
}

/// Everything in this account that already answers to `accel`, "; "
/// joined, or None.
pub fn taken_by(accel: &str) -> Result<Option<String>, Fail> {
    let want = accel_key(accel);
    let mut who: Vec<String> = Vec::new();
    for schema in KEYBINDING_SCHEMAS {
        let out = match gsettings(&["list-recursively", schema]) {
            Ok(out) => out,
            // a schema this GNOME does not have
            Err(Fail::Runtime(_)) => continue,
            Err(e) => return Err(e),
        };
        for ln in pystr::splitlines(&out) {
            let parts = pystr::split_max(ln, 2);
            if parts.len() < 3 {
                continue;
            }
            for a in gv_list(parts[2]) {
                if !a.is_empty() && accel_key(&a) == want {
                    who.push(format!("{schema} {}", parts[1]));
                }
            }
        }
    }
    for path in gv_list(&gsettings(&["get", MK, "custom-keybindings"])?) {
        let b = match gsettings(&["get", &reloc(&path), "binding"]) {
            Ok(out) => gv_list(&out),
            Err(Fail::Runtime(_)) => continue,
            Err(e) => return Err(e),
        };
        if b.first().is_some_and(|b0| !b0.is_empty() && accel_key(b0) == want) {
            who.push(format!("custom shortcut {path}"));
        }
    }
    // each once, in the order found
    let mut seen = Vec::new();
    for w in who {
        if !seen.contains(&w) {
            seen.push(w);
        }
    }
    Ok(if seen.is_empty() { None } else { Some(seen.join("; ")) })
}

pub fn bind(sid: &str, name: &str, command: &str, accel: &str) -> Result<(), Fail> {
    let path = format!("{MK_PATH}/{sid}/");
    let mut cur = gv_list(&gsettings(&["get", MK, "custom-keybindings"])?);
    let at = reloc(&path);
    // the shortcut's own keys first, the list last: a list entry with no
    // binding yet is harmless, a binding outside the list is never seen
    gsettings(&["set", &at, "name", &gv_str(name)])?;
    gsettings(&["set", &at, "command", &gv_str(command)])?;
    gsettings(&["set", &at, "binding", &gv_str(accel)])?;
    if !cur.contains(&path) {
        cur.push(path);
        let list = format!("[{}]", cur.iter().map(|p| gv_str(p)).collect::<Vec<_>>().join(", "));
        gsettings(&["set", MK, "custom-keybindings", &list])?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The record: a line per shortcut, its id, a tab, what happened
// ---------------------------------------------------------------------------

/// What each id's line says, in the file's order (a later line for the same
/// id replaces the earlier one's text, in its place).
#[derive(Default)]
pub struct State(pub Vec<(String, String)>);

impl State {
    pub fn get(&self, sid: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == sid).map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, sid: &str, v: String) {
        match self.0.iter_mut().find(|(k, _)| k == sid) {
            Some(slot) => slot.1 = v,
            None => self.0.push((sid.to_string(), v)),
        }
    }
}

pub fn read_state() -> Result<State, Raised> {
    let f = state_file();
    let mut done = State::default();
    if f.exists() {
        let bytes = std::fs::read(&f).map_err(|e| os_error_at(&e, &f))?;
        let text = pystr::text(&bytes).map_err(|m| Raised::new("UnicodeDecodeError", m))?;
        for ln in pystr::splitlines(&text) {
            let (sid, rest) = ln.split_once('\t').unwrap_or((ln, ""));
            if !sid.is_empty() {
                done.set(sid, rest.to_string());
            }
        }
    }
    Ok(done)
}

/// Path.mkdir(parents=True, exist_ok=True), naming the folder it failed on
/// as pathlib does.
fn mkdir_parents(p: &Path) -> Result<(), Raised> {
    match std::fs::create_dir(p) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {
            let parent = p.parent().filter(|q| !q.as_os_str().is_empty()).unwrap_or(Path::new("."));
            if parent == p || p.parent().is_none() {
                return Err(os_error_at(&e, p));
            }
            mkdir_parents(parent)?;
            match std::fs::create_dir(p) {
                Ok(()) => Ok(()),
                Err(e) if e.raw_os_error() != Some(libc::ENOENT) && p.is_dir() => Ok(()),
                Err(e) => Err(os_error_at(&e, p)),
            }
        }
        Err(e) if p.is_dir() => {
            let _ = e;
            Ok(())
        }
        Err(e) => Err(os_error_at(&e, p)),
    }
}

/// The record, whole, through shortcuts.tmp beside it.
pub fn write_state(done: &State) -> Result<(), Raised> {
    let f = state_file();
    let dir = f.parent().unwrap_or(Path::new("."));
    mkdir_parents(dir)?;
    let tmp = dir.join("shortcuts.tmp");
    let body: String = done.0.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect();
    // write_text: the open names the file; the write and the close don't
    // (Python's buffered write fails at its flush, in the close: "OSError:
    // [Errno 28] No space left on device", and nothing more)
    let unnamed = |e: std::io::Error| {
        let n = e.raw_os_error().unwrap_or(libc::EIO);
        Raised::new(run::os_error_class(n), run::errno_text(n))
    };
    let mut file = std::fs::File::create(&tmp).map_err(|e| os_error_at(&e, &tmp))?;
    file.write_all(body.as_bytes()).map_err(unnamed)?;
    if unsafe { libc::close(file.into_raw_fd()) } != 0 {
        return Err(unnamed(std::io::Error::last_os_error()));
    }
    std::fs::rename(&tmp, &f).map_err(|e| {
        let n = e.raw_os_error().unwrap_or(libc::EIO);
        let names = format!("{} -> {}", pystr::repr(&path_str(&tmp)), pystr::repr(&path_str(&f)));
        Raised::new(run::os_error_class(n), format!("{}: {names}", run::errno_text(n)))
    })
}

// ---------------------------------------------------------------------------
// Offering
// ---------------------------------------------------------------------------

/// Whether `accel`, held by `who`, may be taken: only Super+Space from the
/// layout switch, in an account with at most one layout that left the
/// switch as GNOME ships it.
pub fn claimable(accel: &str, who: &str) -> Result<bool, Fail> {
    if who != format!("{} {}", LAYOUT_SWITCH.0, LAYOUT_SWITCH.1) || accel != "<Super>space" {
        return Ok(false);
    }
    let sources = gsettings(&["get", "org.gnome.desktop.input-sources", "sources"])?;
    if sources.matches('(').count() > 1 {
        return Ok(false);
    }
    let cur = gsettings(&["get", LAYOUT_SWITCH.0, LAYOUT_SWITCH.1])?;
    // GNOME's own default: the same key from an empty memory store, its
    // exit status not looked at
    let argv = [OsStr::new("gsettings"), OsStr::new("get"), OsStr::new(LAYOUT_SWITCH.0), OsStr::new(LAYOUT_SWITCH.1)];
    let r = run::capture(&argv, Some(("GSETTINGS_BACKEND", "memory")))?;
    let (stdout, _) = decoded(&r)?;
    Ok(cur == pystr::strip(&stdout))
}

pub fn claim(accel: &str) -> Result<(), Fail> {
    let want = accel_key(accel);
    let keep: Vec<String> = gv_list(&gsettings(&["get", LAYOUT_SWITCH.0, LAYOUT_SWITCH.1])?)
        .into_iter()
        .filter(|a| accel_key(a) != want)
        .collect();
    let list = format!("[{}]", keep.iter().map(|a| gv_str(a)).collect::<Vec<_>>().join(", "));
    gsettings(&["set", LAYOUT_SWITCH.0, LAYOUT_SWITCH.1, &list])?;
    Ok(())
}

/// One shortcut offered: its keys tried in order. Ok(Some((said, what)))
/// when bound, for the notification.
fn offer_one(s: &Shortcut, done: &mut State) -> Result<Option<(&'static str, String)>, Fail> {
    let mut taken = Vec::new();
    for &(accel, said) in s.keys {
        let who = taken_by(accel)?;
        let mut note = "";
        let mut result = format!("bound to {accel}");
        match &who {
            Some(w) if claimable(accel, w)? => {
                claim(accel)?;
                note = " (it was the shortcut for switching keyboard layouts, and this account has one layout)";
                result = format!("bound to {accel}, taken from {w}");
            }
            Some(w) => {
                taken.push(format!("{accel} is taken ({w})"));
                continue;
            }
            None => {}
        }
        bind(s.id, s.name, &s.command, accel)?;
        // recorded only once bound: a failure is tried again next login
        done.set(s.id, result);
        return Ok(Some((said, format!("{}{note}", s.name))));
    }
    done.set(s.id, format!("not bound: {}", taken.join("; ")));
    Ok(None)
}

pub fn offer() -> Result<i32, Raised> {
    if greeter_uid(unsafe { libc::getuid() }) {
        return Ok(0);
    }
    let mut done = read_state()?;
    let mut bound: Vec<(&str, String)> = Vec::new();
    for s in shortcuts().iter() {
        if done.get(s.id).is_some() {
            continue;
        }
        match offer_one(s, &mut done) {
            Ok(b) => bound.extend(b),
            // no dconf yet, no session bus: try again at the next login
            Err(Fail::Runtime(e)) => {
                out::eprint(&format!("pulsar-shortcuts: {}: {e}", s.id))?;
                continue;
            }
            Err(Fail::Raised(r)) => return Err(r),
        }
        out::print(&format!("pulsar-shortcuts: {}: {}", s.id, done.get(s.id).unwrap_or_default()));
    }
    run::check_interrupt()?;
    write_state(&done)?;
    if !bound.is_empty() && !new_account() {
        let body: Vec<String> = bound.iter().map(|(keys, name)| format!("{keys}: {name}")).collect();
        let text = format!("{}\nChange them in Settings > Keyboard > View and Customize Shortcuts.", body.join("\n"));
        let argv = [
            OsStr::new("notify-send"),
            OsStr::new("--app-name=Pulsar"),
            OsStr::new("--icon=input-keyboard-symbolic"),
            OsStr::new("New keyboard shortcuts"),
            OsStr::new(&text),
        ];
        run::call_quiet(&argv)?;
    }
    Ok(0)
}

fn real_main() -> Result<i32, Raised> {
    let argv: Vec<OsString> = std::env::args_os().collect();
    if argv.len() == 2 && argv[1] == "--list" {
        let done = read_state()?;
        for s in shortcuts().iter() {
            out::print(&format!("{:<28} {}", s.name, done.get(s.id).unwrap_or("not offered yet")));
        }
        return Ok(0);
    }
    if argv.len() > 1 {
        // a print that fails raises; the traceback can't be written either
        let _ = out::eprint(USAGE);
        return Ok(2);
    }
    offer()
}

/// PEP 538, as Python 3.15 does it at start: with LC_ALL unset or empty,
/// and LC_CTYPE's locale (by LC_CTYPE, then LANG) C, POSIX or one that
/// isn't there, LC_CTYPE=C.UTF-8 goes in the environment (the first of
/// C.UTF-8, C.utf8 and UTF-8 that setlocale takes and that has a codeset),
/// so every command run gets it. The locale is then put back to C: nothing
/// here reads it. (PYTHONCOERCECLOCALE, like the other PYTHON* variables,
/// no longer applies.) Called before any thread starts.
/// (From rust/pulsar-screen/src/lib.rs.)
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

pub fn main() -> i32 {
    // Python ignores SIGXFSZ at start (Rust's runtime only SIGPIPE): a state
    // write past a file size limit is EFBIG, an OSError, not a core dump.
    // Each command run gets it back at its default (run.rs).
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
    }
    run::remember_signal_mask();
    coerce_c_locale();
    run::catch_interrupt();
    let code = match real_main() {
        Ok(code) => code,
        Err(e) if e.interrupt => run::die_of_interrupt(),
        Err(e) => {
            // Python flushes stdout, then prints the traceback (here its
            // last line)
            out::flush_held();
            let _ = out::eprint(&e.line);
            1
        }
    };
    // a Ctrl-C with no command to stop still ended it
    if run::interrupted() {
        run::die_of_interrupt();
    }
    out::finish(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_greeter_range_is_60578_to_60705() {
        assert!(!greeter_uid(60577));
        assert!(greeter_uid(60578));
        assert!(greeter_uid(60705));
        assert!(!greeter_uid(60706));
        assert!(!greeter_uid(1000));
    }

    #[test]
    fn gvariant_lists_are_read_as_written() {
        assert!(gv_list("@as []").is_empty());
        assert_eq!(gv_list("['<Super>space', 'XF86Keyboard']"), vec!["<Super>space", "XF86Keyboard"]);
        // escapes are kept, never undone
        assert_eq!(gv_list(r"['a\'b', 'c\\d']"), vec![r"a\'b", r"c\\d"]);
        assert_eq!(gv_str(r"a'b\c"), r"'a\'b\\c'");
    }

    #[test]
    fn chords_compare_by_modifier_set_and_key_in_any_case() {
        assert_eq!(accel_key("<SUPER>Space"), accel_key("<Super>space"));
        assert_eq!(accel_key("<Shift><Super>a"), accel_key("<super><shift>A"));
        assert_ne!(accel_key("<Shift><Super>space"), accel_key("<Super>space"));
        assert_ne!(accel_key("<Primary><Super>t"), accel_key("<Control><Super>t"));
    }

    #[test]
    fn paths_are_named_as_pathlib_names_them() {
        assert_eq!(path_str(Path::new("//a//b/./c/")), "//a/b/c");
        assert_eq!(path_str(Path::new("///a")), "/a");
        assert_eq!(path_str(Path::new(".local/state/pulsar")), ".local/state/pulsar");
        assert_eq!(path_str(Path::new("")), ".");
    }
}
