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
//! Every setting is read and written through the gsettings command, so a
//! stand-in gsettings on PATH (or GSETTINGS_BACKEND and
//! GSETTINGS_SCHEMA_DIR) sees the same calls. What it prints is read by
//! GLib's own GVariant parser.

use glib::prelude::*;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};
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

/// True when running in a GDM greeter session (matching pulsar-theme's
/// login_account_for).
pub fn is_greeter() -> bool {
    if greeter_uid(unsafe { libc::getuid() }) {
        return true;
    }
    if std::env::var_os("XDG_SESSION_CLASS").as_deref() == Some(std::ffi::OsStr::new("greeter")) {
        return true;
    }
    if let Some(u) = std::env::var_os("USER").and_then(|v| v.into_string().ok()) {
        if u == "gdm" || u.starts_with("gdm-") {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Where the state is
// ---------------------------------------------------------------------------

/// XDG_STATE_HOME (an empty one counts as unset), else $HOME/.local/state
pub fn state_base() -> PathBuf {
    if let Some(v) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| OsString::from("/nonexistent"))).join(".local/state")
}

pub fn state_file() -> PathBuf {
    state_base().join("pulsar").join("shortcuts")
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

/// Why a step stopped: gsettings failed (no dconf yet, no session bus: said,
/// and tried again at the next login), or something that ends the run.
#[derive(Debug)]
pub enum Fail {
    Gsettings(String),
    /// gsettings ran and what it printed can't be read: said and tried
    /// again like a failure, but never skipped as "a schema that isn't here"
    Unreadable(String),
    Fatal(String),
}

/// `gsettings args...` with `backend` as GSETTINGS_BACKEND when given: how
/// it ended and what it printed
fn gsettings_run(args: &[&str], backend: Option<&str>) -> Result<std::process::Output, Fail> {
    let mut c = Command::new("gsettings");
    c.args(args).stdin(Stdio::null());
    if let Some(b) = backend {
        c.env("GSETTINGS_BACKEND", b);
    }
    c.output().map_err(|e| Fail::Fatal(format!("gsettings could not start: {e}")))
}

/// `gsettings args...`: its output, the space around it off
pub fn gsettings(args: &[&str]) -> Result<String, Fail> {
    let r = gsettings_run(args, None)?;
    if !r.status.success() {
        return Err(Fail::Gsettings(format!("gsettings {}: {}", args.join(" "), String::from_utf8_lossy(&r.stderr).trim())));
    }
    // what is read here decides what gets bound: output that can't be read stops the step
    match String::from_utf8(r.stdout) {
        Ok(out) => Ok(out.trim().to_string()),
        Err(_) => Err(Fail::Unreadable(format!("gsettings {}: its output is not UTF-8", args.join(" ")))),
    }
}

/// The strings in a value as gsettings prints it ("@as []", "['a', 'b']",
/// or one string), read by GLib; none for a value of another kind. Text
/// GLib can't read is an error: a holder that can't be read is not "no
/// holder".
pub fn gv_list(text: &str) -> Result<Vec<String>, Fail> {
    let v = glib::Variant::parse(None, text).map_err(|e| Fail::Unreadable(format!("can't read {text:?}: {}", e.message())))?;
    Ok(v.get::<Vec<String>>().or_else(|| v.get::<String>().map(|s| vec![s])).unwrap_or_default())
}

/// A string as GVariant text
pub fn gv_str(s: &str) -> String {
    s.to_variant().print(false).to_string()
}

/// A list of strings as GVariant text
fn gv_strs(items: &[String]) -> String {
    items.to_variant().print(true).to_string()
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
            Err(Fail::Gsettings(_)) => continue,
            Err(e) => return Err(e),
        };
        for ln in out.lines() {
            // schema, key, value
            let mut parts = ln.splitn(3, ' ');
            let (Some(_), Some(key), Some(value)) = (parts.next(), parts.next(), parts.next()) else { continue };
            for a in gv_list(value)? {
                if !a.is_empty() && accel_key(&a) == want {
                    who.push(format!("{schema} {key}"));
                }
            }
        }
    }
    for path in gv_list(&gsettings(&["get", MK, "custom-keybindings"])?)? {
        let b = match gsettings(&["get", &reloc(&path), "binding"]) {
            Ok(out) => gv_list(&out)?,
            Err(Fail::Gsettings(_)) => continue,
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
    let mut cur = gv_list(&gsettings(&["get", MK, "custom-keybindings"])?)?;
    let at = reloc(&path);
    // the shortcut's own keys first, the list last: a list entry with no
    // binding yet is harmless, a binding outside the list is never seen
    gsettings(&["set", &at, "name", &gv_str(name)])?;
    gsettings(&["set", &at, "command", &gv_str(command)])?;
    gsettings(&["set", &at, "binding", &gv_str(accel)])?;
    if !cur.contains(&path) {
        cur.push(path);
        gsettings(&["set", MK, "custom-keybindings", &gv_strs(&cur)])?;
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

pub fn read_state() -> Result<State, String> {
    let f = state_file();
    let mut done = State::default();
    let bytes = match std::fs::read(&f) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(done),
        Err(e) => return Err(format!("{}: {e}", f.display())),
    };
    // the record decides what is offered: one that can't be read stops the run
    let text = String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", f.display()))?;
    for ln in text.lines() {
        let (sid, rest) = ln.split_once('\t').unwrap_or((ln, ""));
        if !sid.is_empty() {
            done.set(sid, rest.to_string());
        }
    }
    Ok(done)
}

/// The record, whole, through shortcuts.tmp beside it.
pub fn write_state(done: &State) -> Result<(), String> {
    let f = state_file();
    let dir = f.parent().unwrap_or(std::path::Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = dir.join("shortcuts.tmp");
    let body: String = done.0.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect();
    std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &f).map_err(|e| format!("{}: {e}", f.display()))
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
    let r = gsettings_run(&["get", LAYOUT_SWITCH.0, LAYOUT_SWITCH.1], Some("memory"))?;
    Ok(cur == String::from_utf8_lossy(&r.stdout).trim())
}

pub fn claim(accel: &str) -> Result<(), Fail> {
    let want = accel_key(accel);
    let keep: Vec<String> = gv_list(&gsettings(&["get", LAYOUT_SWITCH.0, LAYOUT_SWITCH.1])?)?
        .into_iter()
        .filter(|a| accel_key(a) != want)
        .collect();
    gsettings(&["set", LAYOUT_SWITCH.0, LAYOUT_SWITCH.1, &gv_strs(&keep)])?;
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

/// A line on stdout; one that can't be written (a closed journal pipe) is dropped
fn say(line: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{line}");
}

pub fn offer() -> Result<i32, String> {
    if is_greeter() {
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
            Err(Fail::Gsettings(e) | Fail::Unreadable(e)) => {
                eprintln!("pulsar-shortcuts: {}: {e}", s.id);
                continue;
            }
            Err(Fail::Fatal(e)) => return Err(e),
        }
        say(&format!("pulsar-shortcuts: {}: {}", s.id, done.get(s.id).unwrap_or_default()));
    }
    write_state(&done)?;
    if !bound.is_empty() && !new_account() {
        let body: Vec<String> = bound.iter().map(|(keys, name)| format!("{keys}: {name}")).collect();
        let (heading, tail) = if bound.len() == 1 {
            ("New keyboard shortcut", "Change it in Settings > Keyboard > View and Customize Shortcuts.")
        } else {
            ("New keyboard shortcuts", "Change them in Settings > Keyboard > View and Customize Shortcuts.")
        };
        let text = format!("{}\n{tail}", body.join("\n"));
        Command::new("notify-send")
            .args(["--app-name=Pulsar", "--icon=input-keyboard-symbolic", heading, &text])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("notify-send could not start: {e}"))?;
    }
    Ok(0)
}

fn run() -> Result<i32, String> {
    let argv: Vec<OsString> = std::env::args_os().collect();
    if argv.len() == 2 && argv[1] == "--list" {
        let done = read_state()?;
        for s in shortcuts().iter() {
            say(&format!("{:<28} {}", s.name, done.get(s.id).unwrap_or("not offered yet")));
        }
        return Ok(0);
    }
    if argv.len() > 1 {
        eprintln!("{USAGE}");
        return Ok(2);
    }
    offer()
}

pub fn main() -> i32 {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("pulsar-shortcuts: {e}");
            1
        }
    }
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
        let gv_list = |t: &str| super::gv_list(t).unwrap();
        assert!(gv_list("@as []").is_empty());
        assert_eq!(gv_list("['<Super>space', 'XF86Keyboard']"), vec!["<Super>space", "XF86Keyboard"]);
        // GLib's reading: escapes undone, one string, other kinds none
        assert_eq!(gv_list(r"['a\'b', 'c\\d']"), vec!["a'b", r"c\d"]);
        assert_eq!(gv_list("'<Super>t'"), vec!["<Super>t"]);
        assert!(gv_list("uint32 5").is_empty() && gv_list("true").is_empty() && gv_list("@a(ss) []").is_empty());
        // text GLib can't read is an error, never "no strings"
        for odd in ["[", "", "\u{fffd}", "['a'"] {
            assert!(matches!(super::gv_list(odd), Err(Fail::Unreadable(_))), "{odd:?}");
        }
        // and its writing: what it writes it reads back
        assert_eq!(gv_str("Open Pulsar Commands"), "'Open Pulsar Commands'");
        assert_eq!(gv_list(&gv_str(r"a'b\c")), vec![r"a'b\c"]);
        assert_eq!(gv_strs(&[]), "@as []");
        assert_eq!(gv_strs(&["a".to_string(), "b".to_string()]), "['a', 'b']");
    }

    #[test]
    fn chords_compare_by_modifier_set_and_key_in_any_case() {
        assert_eq!(accel_key("<SUPER>Space"), accel_key("<Super>space"));
        assert_eq!(accel_key("<Shift><Super>a"), accel_key("<super><shift>A"));
        assert_ne!(accel_key("<Shift><Super>space"), accel_key("<Super>space"));
        assert_ne!(accel_key("<Primary><Super>t"), accel_key("<Control><Super>t"));
    }
}
