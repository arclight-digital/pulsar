//! The Settings window's words, commands and readings, without GTK: the
//! tables the pages are built from, every command line the window runs,
//! and what each command's output turns into on screen. The GTK layer
//! (src/app.rs) only builds widgets and applies these, so the tests hold
//! the copy and the commands. A session's wording is pulsar-gui's, the
//! same the Agents app shows. Output that isn't the JSON expected reads as
//! if the field were missing.

use pulsar_gui::json::{self, Value, J};
use pulsar_gui::text;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub const APP_ID: &str = "digital.arclight.Pulsar.Settings";
pub const FX_SCHEMA: &str = "org.gnome.shell.extensions.pulsar-theme";

/// The Shell extension's effects (its prefs.js shows the same): key, title,
/// subtitle, the key it needs on.
pub const EFFECTS: [(&str, &str, &str, Option<&str>); 8] = [
    ("glass", "Glass", "The top bar, menus and notifications blur what's behind them", None),
    ("window-glass", "Glass windows", "App windows blur what's behind them. Reopen apps to apply.", Some("glass")),
    ("lighting", "Lighting", "Menu edges light up from the button that opened them", None),
    ("power-on", "Power-on", "Menu edge lighting sweeps in as menus open", Some("lighting")),
    ("glow", "Glow", "Accent-colored switches and sliders glow. Reopen apps to apply.", None),
    ("focus-brackets", "Focus brackets", "Corner brackets mark the keyboard focus outside app windows", None),
    ("glass-off-gaming", "Disable effects when gaming", "Turn off shell glass and lighting while a game runs with GameMode", None),
    ("glass-off-power-saver", "Disable effects in Power Saver", "Turn off shell glass and lighting while Power Saver is active", None),
];

/// The glass tint's key: clear (0) to fully tinted (1)
pub const TINT_KEY: &str = "glass-tint";

/// The sidebar: slug, title, icon
pub const PAGES: [(&str, &str, &str); 3] = [
    ("appearance", "Appearance", "applications-graphics-symbolic"),
    ("updates", "Updates", "software-update-available-symbolic"),
    ("agents", "Agents", "digital.arclight.Pulsar.Agents-symbolic"),
];

/// `show_page`'s lookup: the sidebar row for a slug
pub fn page_index(slug: &str) -> Option<usize> {
    PAGES.iter().position(|(s, _, _)| *s == slug)
}

// ------------------------------------------------------------ commands ----

fn argv(parts: &[&OsStr]) -> Vec<OsString> {
    parts.iter().map(|p| p.to_os_string()).collect()
}

fn os(s: &str) -> &OsStr {
    OsStr::new(s)
}

/// What the Updates page runs when it shows: the manifest, the
/// deployments, whether background downloads are on, then the check
pub fn refresh_updates_argvs(cli: &OsStr) -> [Vec<OsString>; 3] {
    [
        argv(&[cli, os("manifest"), os("--json")]),
        status_argv(cli),
        argv(&[os("systemctl"), os("is-enabled"), os("pulsar-update-auto.timer")]),
    ]
}

pub fn status_argv(cli: &OsStr) -> Vec<OsString> {
    argv(&[cli, os("status"), os("--json")])
}

pub fn check_argv(cli: &OsStr) -> Vec<OsString> {
    argv(&[cli, os("update"), os("--check"), os("--json")])
}

/// What the update notification's Update button does: the stage runs in a
/// unit of its own, which posts how it ended whether or not this window is
/// still open
pub fn download_argv(cli: &OsStr) -> Vec<OsString> {
    argv(&[cli, os("update"), os("--download")])
}

/// GNOME's own restart dialog; the user confirms there
pub fn restart_argv() -> Vec<OsString> {
    argv(&[os("gnome-session-quit"), os("--reboot")])
}

pub fn rollback_argv(cli: &OsStr) -> Vec<OsString> {
    argv(&[os("pkexec"), cli, os("rollback")])
}

pub fn pin_argv(cli: &OsStr, on: bool) -> Vec<OsString> {
    argv(&[os("pkexec"), cli, os("pin"), os(if on { "on" } else { "off" })])
}

pub fn sessions_argv(cli: &OsStr) -> Vec<OsString> {
    argv(&[cli, os("agent"), os("sessions"), os("--json")])
}

/// --json: whether the worktree and the undo snapshots went too
pub fn forget_argv(cli: &OsStr, name: &str) -> Vec<OsString> {
    argv(&[cli, os("agent"), os("sessions"), os("--forget"), os(name), os("--json")])
}

/// `pulsar agent <args>`
pub fn agent_argv(cli: &OsStr, args: &[&str]) -> Vec<OsString> {
    let mut v = argv(&[cli, os("agent")]);
    v.extend(args.iter().map(OsString::from));
    v
}

/// $PULSAR_CLI (a build of rust/pulsar-cli), else /usr/bin/pulsar
pub fn pulsar_cli() -> OsString {
    match std::env::var_os("PULSAR_CLI") {
        Some(v) if !v.is_empty() => v,
        _ => OsString::from("/usr/bin/pulsar"),
    }
}

/// $PULSAR_AGENT_TMUX_SOCKET, else pulsar-agents
pub fn tmux_socket() -> OsString {
    match std::env::var_os("PULSAR_AGENT_TMUX_SOCKET") {
        Some(v) if !v.is_empty() => v,
        _ => OsString::from("pulsar-agents"),
    }
}

/// The program's own folder: where the picker and the Agents app are
pub fn here() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

/// What Open on a session runs: the Agents app on it when it is there; a
/// terminal that starts the agent again, or attaches to a session started
/// by hand, when not
pub fn open_session_argv(cli: &OsStr, agents_app: Option<&OsStr>, s: &SessionInfo) -> Vec<OsString> {
    if let Some(app) = agents_app {
        return vec![app.to_os_string(), OsString::from(&s.name)];
    }
    let mut v = argv(&[os("ptyxis"), os("-s"), os("--new-window"), os("--")]);
    match s.agent() {
        Some(agent) => v.extend(argv(&[cli, os("agent"), os("run"), os(agent), os("--tmux"), os(&s.name)])),
        None => v.extend(argv(&[
            os("tmux"),
            os("-L"),
            &tmux_socket(),
            os("attach-session"),
            os("-t"),
            os(&format!("={}", s.name)),
        ])),
    }
    v
}

// ------------------------------------------------------------ readings ----

/// "dismissed" or "not authorized" in a failed pkexec's output: the
/// password prompt was dismissed, which is an answer, not an error
pub fn refused(out: &str) -> bool {
    let l = out.to_lowercase();
    l.contains("dismissed") || l.contains("not authorized")
}

/// The last n characters of the output, the space around it off
pub fn last_chars(out: &str, n: usize) -> String {
    text::last_chars(out.trim(), n).to_string()
}

/// The output's last line, the space around the output off
fn last_line(out: &str) -> &str {
    out.trim().lines().last().unwrap_or("")
}

/// The output as a JSON object; an empty one for anything else
fn object(out: &str) -> Value {
    json::from_str::<Value>(out).ok().filter(Value::is_object).unwrap_or_else(|| Value::Object(Default::default()))
}

/// A field as text to show; None when it is missing or null
fn shown(v: &Value, key: &str) -> Option<String> {
    v.get_str(key).map(str::to_string)
}

/// What `pulsar manifest --json` sets: the release row's subtitle and the
/// image row's
#[derive(Debug, PartialEq)]
pub struct Manifest {
    pub release: String,
    pub image: String,
}

pub fn manifest(out: &str) -> Manifest {
    let m = object(out);
    let mut parts = Vec::new();
    if let Some(v) = m.get_str_t("version") {
        parts.push(v.to_string());
    }
    if let Some(b) = m.get_str("built").and_then(built_words) {
        parts.push(b);
    }
    Manifest {
        release: m.get_str_t("release").unwrap_or("Unknown release").to_string(),
        image: if parts.is_empty() { "Unknown".into() } else { parts.join(" · ") },
    }
}

/// "built October 3" for an ISO 8601 time (GLib reads it; one with no zone
/// is local time), on its day here; None for anything else
pub fn built_words(built: &str) -> Option<String> {
    let t = glib::DateTime::from_iso8601(built, Some(&glib::TimeZone::local())).ok()?;
    Some(format!("built {}", pulsar_gui::day(&Value::from(t.to_unix()))?))
}

/// What `pulsar status --json` shows on the Going back group
#[derive(Debug, PartialEq)]
pub struct Status {
    pub prev_subtitle: String,
    pub rollback_visible: bool,
    /// what the Roll Back dialog names
    pub prev_version: String,
    pub pinned: bool,
    pub pin_sensitive: bool,
}

pub fn status(out: &str) -> Status {
    let top = object(out);
    let deps: &[Value] = top.get("deployments").and_then(Value::as_array).map_or(&[], |a| a);
    let booted = deps.iter().find(|d| d.get("booted").and_then(Value::as_bool) == Some(true));
    let prev = deps.iter().enumerate().find(|(_, d)| d.is_object() && d.get("booted").and_then(Value::as_bool) != Some(true) && d.get("staged").and_then(Value::as_bool) != Some(true));
    let version = |p: &Value| shown(p, "version");
    // The first deployment is the one the next start boots.
    let (prev_subtitle, rollback_visible) = match prev {
        None => ("There is no previous image on this computer yet".to_string(), false),
        Some((0, p)) => (format!("{} starts at the next restart", version(p).unwrap_or("?".into())), false),
        Some((_, p)) => {
            let mut s = version(p).unwrap_or("?".into());
            if let Some(w) = p.get("timestamp").and_then(pulsar_gui::day) {
                s += &format!(" · built {w}");
            }
            (s, true)
        }
    };
    Status {
        prev_subtitle,
        rollback_visible,
        prev_version: prev.and_then(|(_, p)| version(p)).unwrap_or("the previous image".into()),
        pinned: booted.is_some_and(|b| b.get("pinned").and_then(Value::as_bool) == Some(true)),
        pin_sensitive: booted.is_some(),
    }
}

/// "On" when the timer is enabled
pub fn auto_label(out: &str) -> &'static str {
    if out.trim() == "enabled" {
        "On"
    } else {
        "Off"
    }
}

/// What a button on the update row does
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    Check,
    Download,
    Restart,
}

/// The update row: title, subtitle, and its button (label, CSS class, action)
#[derive(Debug, PartialEq)]
pub struct UpdateRow {
    pub title: String,
    pub subtitle: String,
    pub button: (&'static str, Option<&'static str>, UpdateAction),
}

/// What `update --check --json` said, from its last line: exit 10 means an
/// update is out; the JSON says it either way
pub fn checked(out: &str) -> UpdateRow {
    let line = last_line(out);
    let r = object(line);
    let field = |k: &str| shown(&r, k).unwrap_or("?".into());
    match r.get_str("status") {
        Some("current") => {
            if let Some(held) = r.get("held").and_then(Value::as_object) {
                let vanilla = held.get("vanilla").and_then(Value::as_str).unwrap_or("");
                let reason = held.get("reason").and_then(Value::as_str).unwrap_or("");
                let sub = if !reason.is_empty() {
                    format!("{} · {reason}", field("booted"))
                } else if !vanilla.is_empty() {
                    format!("{} · waiting on NVIDIA driver build for {vanilla}", field("booted"))
                } else {
                    format!("{} · waiting on NVIDIA driver build", field("booted"))
                };
                return UpdateRow {
                    title: "Up to date (held)".into(),
                    subtitle: sub,
                    button: ("Check Again", Some("flat"), UpdateAction::Check),
                };
            }
            UpdateRow {
                title: "Up to date".into(),
                subtitle: format!("{} is the newest image", field("booted")),
                button: ("Check Again", Some("flat"), UpdateAction::Check),
            }
        }
        Some("available") => UpdateRow {
            title: "Update available".into(),
            subtitle: format!("{} is out", field("latest")),
            button: ("Download", Some("suggested-action"), UpdateAction::Download),
        },
        Some("staged") => UpdateRow {
            title: "Restart to update".into(),
            subtitle: format!("{} is downloaded and starts at the next restart", field("latest")),
            button: ("Restart…", None, UpdateAction::Restart),
        },
        _ => UpdateRow {
            title: "Could not check for updates".into(),
            subtitle: text::first_chars(line, 200).to_string(),
            button: ("Try Again", Some("flat"), UpdateAction::Check),
        },
    }
}

pub const CHECKING: &str = "Checking for updates";
pub const DOWNLOADING: (&str, &str) = ("Downloading the update", "You can close this window. A notification says when it's done.");
pub const DOWNLOAD_FAILED: (&str, &str) = ("Could not download the update", "See why: journalctl -u pulsar-update-stage");

/// Subtitle for the default-apps setup row on the Updates page, or None once
/// first-boot apps have finished (or when no status file exists).
pub fn apps_row_subtitle() -> Option<String> {
    let stamp = std::env::var_os("PULSAR_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/lib/pulsar"))
        .join("flatpaks-installed");
    let status = std::env::var_os("PULSAR_FLATPAKS_STATUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/run/pulsar-flatpaks/status.json"));
    apps_row_subtitle_from(&stamp, &status)
}

pub fn apps_row_subtitle_from(stamp: &Path, status: &Path) -> Option<String> {
    if stamp.exists() {
        return None;
    }
    let text = std::fs::read_to_string(status).ok()?;
    let o = object(&text);
    let num = |k: &str| o.get(k).and_then(Value::as_f64).map(|n| n.max(0.0) as u64).unwrap_or(0);
    let done = num("done");
    let total = num("total");
    let missing = num("missing");
    let current = o.get_str("current").unwrap_or("");
    match o.get_str("state") {
        Some("running") => {
            let short = current.split("//").next().unwrap_or(current);
            let name = short.rsplit('.').next().unwrap_or(short);
            if total > 0 && !name.is_empty() {
                Some(format!("Installing {name} ({done} of {total})"))
            } else if total > 0 {
                Some(format!("Installing ({done} of {total})"))
            } else {
                Some("Installing in the background".into())
            }
        }
        Some("waiting-network") => Some("Waiting for a network connection".into()),
        Some("partial") => Some(format!(
            "{missing} app{} still pending · retrying automatically",
            if missing == 1 { "" } else { "s" }
        )),
        _ => None,
    }
}

/// The Roll Back dialog's heading and body
pub fn rollback_dialog(version: &str) -> (String, String) {
    (
        format!("Roll back to {version}?"),
        format!(
            "This computer starts {version} at the next restart. Your files and Flatpak apps stay as they are. System-wide settings changed since this image was installed are undone."
        ),
    )
}

// -------------------------------------------------------------- agents ----

/// What a session's row keeps for its buttons: the session as the listing
/// gave it; before its first update, only its name
#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    pub name: String,
    pub s: Value,
}

impl SessionInfo {
    pub fn named(name: &str) -> SessionInfo {
        SessionInfo { name: name.into(), s: pulsar_gui::json::json!({ "name": name }) }
    }

    /// The agent it runs; None for one started by hand
    pub fn agent(&self) -> Option<&str> {
        self.s.get_str_t("agent")
    }

    pub fn ended(&self) -> bool {
        self.s.get_str("state") == Some("ended")
    }

    /// The End dialog: heading and body
    pub fn end_dialog(&self) -> (String, String) {
        let back = if self.agent() == Some("claude") { " Starting it again resumes the conversation." } else { "" };
        (format!("End {}?", self.name), format!("The agent stops, and the session closes.{back}"))
    }

    /// The Forget dialog: heading and body
    pub fn forget_dialog(&self) -> (String, String) {
        (format!("Forget {}?", self.name), pulsar_gui::forget_body(&self.s))
    }
}

/// What a session's row shows
#[derive(Debug, PartialEq)]
pub struct SessionView {
    pub info: SessionInfo,
    pub subtitle: String,
    pub live: bool,
    pub go_visible: bool,
    pub rows: Vec<(String, String)>,
    /// whether it has undo snapshots
    pub snapshots: bool,
}

pub fn session_view(name: &str, s: &Value, now: i64) -> SessionView {
    let info = SessionInfo { name: name.into(), s: s.clone() };
    let live = !info.ended();
    SessionView {
        subtitle: pulsar_gui::session_subtitle(s, now),
        live,
        go_visible: live || info.agent().is_some(),
        rows: pulsar_gui::session_rows(s),
        snapshots: s.get("snapshots").and_then(Value::as_f64).is_some_and(|n| n > 0.0),
        info,
    }
}

pub const UNDO_LIVE: &str = "Available once the session ends";
pub const UNDO_ENDED: &str = "Puts files back as they were at the start, except git-ignored ones";

/// What `agent sessions --json` gives the Agents page
#[derive(Debug, PartialEq)]
pub enum Sessions {
    /// not a list (or the command failed): nothing changes
    Nothing,
    /// the Agents app is here: its row's subtitle
    AppRow(String),
    /// the sessions, sorted: each name and its row. One without a name
    /// has no row.
    Rows(Vec<(String, SessionView)>),
}

pub fn sessions(ok: bool, out: &str, agents_app: bool, now: i64) -> Sessions {
    if !ok {
        return Sessions::Nothing;
    }
    let Some(Value::Array(mut found)) = json::from_str::<Value>(out).ok() else { return Sessions::Nothing };
    found.sort_by_key(pulsar_gui::session_order);
    if agents_app {
        let live: Vec<&Value> = found.iter().filter(|s| !s.get("archived").is_some_and(Value::is_number)).collect();
        let waiting = live.iter().filter(|s| s.get_str("state") == Some("waiting")).count();
        let working = live.iter().filter(|s| s.get_str("state") == Some("running")).count();
        let mut said = Vec::new();
        if waiting > 0 {
            said.push(format!("{waiting} need{} you", if waiting == 1 { "s" } else { "" }));
        }
        if working > 0 {
            said.push(format!("{working} working"));
        }
        said.push(if live.is_empty() {
            "No sessions yet".to_string()
        } else {
            format!("{} session{}", live.len(), if live.len() != 1 { "s" } else { "" })
        });
        return Sessions::AppRow(said.join(" · "));
    }
    Sessions::Rows(found.iter().filter_map(|s| s.get_str_t("name").map(|n| (n.to_string(), session_view(n, s, now)))).collect())
}

pub const SESSIONS_EMPTY: (&str, &str) = ("No sessions yet", "Start one in a terminal: pulsar agent run <agent> --tmux <name>");

/// What a dry run of undo or redo said: an alert (heading, text), or the
/// confirmation's text
pub enum DryRun {
    Alert(&'static str, String),
    Confirm(String),
}

/// For undo (redo: false) and redo (redo: true)
pub fn dry_run(ok: bool, out: &str, redo: bool) -> DryRun {
    let text = out.trim();
    if !ok || text.starts_with("nothing to do") {
        let heading = match (ok, redo) {
            (true, false) => "Nothing to undo",
            (false, false) => "Could not undo",
            (true, true) => "Nothing to redo",
            (false, true) => "Could not redo",
        };
        return DryRun::Alert(heading, last_chars(text, 600));
    }
    DryRun::Confirm(last_chars(text, 1200))
}

/// What `agent sessions --forget --json` left behind, from its last line
pub fn forget_done(out: &str) -> Option<(String, String)> {
    pulsar_gui::forget_left(json::from_str::<Value>(last_line(out)).ok().as_ref())
}
