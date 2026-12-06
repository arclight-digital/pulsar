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
//! failure is one line on stderr, `alive-timeout: <why>`, and exit 0; only a
//! meaningless verb exits 2.

use std::ffi::OsString;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SCHEMA: &str = "org.gnome.mutter";
const KEY: &str = "check-alive-timeout";
const DCONF_KEY: &str = "/org/gnome/mutter/check-alive-timeout";
const NO_GSETTINGS: &str = "no gsettings; nothing to do";

/// Why it gave up, for stderr. The game starts anyway.
type Res<T> = Result<T, String>;

/// A line on stdout, for gamemode's log. Nobody reading it is no failure.
fn say(line: impl std::fmt::Display) {
    let _ = writeln!(std::io::stdout(), "alive-timeout: {line}");
}

fn warn(line: impl std::fmt::Display) {
    let _ = writeln!(std::io::stderr(), "alive-timeout: {line}");
}

/// A set variable that is not empty.
fn var(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

/// PULSAR_ALIVE_STATE_DIR, else pulsar/ in XDG_STATE_HOME, else in
/// ~/.local/state.
fn state_dir() -> Res<PathBuf> {
    if let Some(dir) = var("PULSAR_ALIVE_STATE_DIR") {
        return Ok(dir.into());
    }
    let base = match (var("XDG_STATE_HOME"), var("HOME")) {
        (Some(state), _) => PathBuf::from(state),
        (None, Some(home)) => Path::new(&home).join(".local/state"),
        (None, None) => return Err("HOME is not set, so there is nowhere to keep the saved value; nothing to do".into()),
    };
    Ok(base.join("pulsar"))
}

/// gsettings or dconf, with what it says on stderr thrown away: a session
/// without dconf or a display says plenty, and each failure gets a line of
/// this program's own.
fn tool(name: &str, args: &[&str]) -> Command {
    let mut c = Command::new(name);
    c.args(args).stdin(Stdio::inherit()).stderr(Stdio::null());
    c
}

/// What a command printed, without its trailing newline. `Ok(None)` when
/// it ran and failed (or could not be run); `Err` when there is no such
/// command.
fn answer(c: &mut Command) -> Result<Option<String>, ()> {
    match c.output() {
        Ok(o) if o.status.success() => Ok(Some(String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string())),
        Err(e) if e.kind() == ErrorKind::NotFound => Err(()),
        _ => Ok(None),
    }
}

/// Run `gsettings <args>`: whether it succeeded.
fn gsettings(args: &[&str]) -> Res<bool> {
    match tool("gsettings", args).status() {
        Ok(status) => Ok(status.success()),
        Err(e) if e.kind() == ErrorKind::NotFound => Err(NO_GSETTINGS.into()),
        Err(_) => Ok(false),
    }
}

/// What to put back at release: the key's value, or `default` when the
/// user never set one.
fn value_to_save(dir: &Path) -> Res<String> {
    let current = match answer(&mut tool("gsettings", &["get", SCHEMA, KEY])) {
        Ok(Some(current)) => current,
        Ok(None) => return Err(format!("could not read {SCHEMA} {KEY}")),
        Err(()) => return Err(NO_GSETTINGS.into()),
    };
    // dconf answers only with the user's own value, nothing when unset.
    // Without dconf, save what gsettings says.
    let Ok(user_value) = answer(&mut tool("dconf", &["read", DCONF_KEY])) else {
        return Ok(current);
    };
    let mut user_value = user_value.unwrap_or_default();
    // One-time repair: the first version of this froze GNOME's old 5000
    // into dconf, over the image's 20000. Exactly 5000, seen before the
    // stamp exists, is read as that leftover; a user who sets 5000 later
    // keeps it.
    let migrated = dir.join("alive-timeout.migrated");
    if !migrated.exists() && user_value == "uint32 5000" && gsettings(&["reset", SCHEMA, KEY])? {
        user_value.clear();
    }
    if std::fs::create_dir_all(dir).is_ok() {
        // without the stamp the repair is tried again, which costs nothing
        let _ = std::fs::File::create(&migrated);
    }
    Ok(if user_value.is_empty() { "default".into() } else { current })
}

fn hold(dir: &Path) -> Res<()> {
    let state = dir.join("alive-timeout.saved");
    if state.is_file() {
        // A previous hold leaked. Keep its saved value: that is the one
        // that predates any hold and the only one worth restoring.
        say("a previous hold did not release; keeping its saved value");
    } else {
        let save = value_to_save(dir)?;
        std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        std::fs::write(&state, format!("{save}\n")).map_err(|e| format!("could not write {}: {e}", state.display()))?;
    }
    if !gsettings(&["set", SCHEMA, KEY, "0"])? {
        return Err(format!("could not set {KEY}; the dialog may still appear"));
    }
    say("frozen-window check suspended for this game");
    Ok(())
}

/// The state file has done its work. One that can't be removed makes the
/// next hold keep its value, which is still the right one.
fn forget(state: &Path) {
    match std::fs::remove_file(state) {
        Err(e) if e.kind() != ErrorKind::NotFound => warn(format_args!("could not remove {}: {e}", state.display())),
        _ => {}
    }
}

fn release(dir: &Path) -> Res<()> {
    let state = dir.join("alive-timeout.saved");
    if !state.is_file() {
        return Err(format!("nothing held; leaving {KEY} alone"));
    }
    // a file that can't be read is treated as one that holds no timeout
    let saved = std::fs::read(&state).unwrap_or_default();
    let saved = String::from_utf8_lossy(&saved);
    let saved = saved.trim_end_matches('\n');
    let kept = |what: &str| format!("could not {what} {KEY}; state kept at {} for the next release", state.display());
    if saved == "default" {
        if !gsettings(&["reset", SCHEMA, KEY])? {
            return Err(kept("reset"));
        }
        forget(&state);
        say("frozen-window check back to the default");
        return Ok(());
    }
    // Refuse to restore a value that is not a gsettings uint32: a corrupt
    // state file must not be written back into dconf.
    let Ok(ms) = saved.strip_prefix("uint32 ").unwrap_or(saved).parse::<u32>() else {
        forget(&state);
        return Err(format!("saved value '{saved}' is not a timeout; discarded"));
    };
    if !gsettings(&["set", SCHEMA, KEY, &ms.to_string()])? {
        return Err(kept("restore"));
    }
    forget(&state);
    say(format_args!("frozen-window check restored to {ms}ms"));
    Ok(())
}

fn main() {
    let verb: fn(&Path) -> Res<()> = match std::env::args_os().nth(1).as_deref().and_then(|v| v.to_str()) {
        Some("hold") => hold,
        Some("release") => release,
        _ => {
            warn("usage: alive-timeout hold|release");
            std::process::exit(2);
        }
    };
    if let Err(why) = state_dir().and_then(|dir| verb(&dir)) {
        warn(why);
    }
}
