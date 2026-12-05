//! The Settings window's words, commands and readings, without GTK: the
//! tables the pages are built from, every command line the window runs,
//! and what each command's output turns into on screen. The GTK layer
//! (src/app.rs) only builds widgets and applies these, so the tests hold
//! the copy and the commands to the original's.

use crate::gui;
use crate::isodate;
use crate::py::{self, Raised, R};
use pulsar_theme::json::Value;
use std::ffi::{OsStr, OsString};

pub const APP_ID: &str = "digital.arclight.Pulsar.Settings";
pub const FX_SCHEMA: &str = "org.gnome.shell.extensions.pulsar-theme";

/// The Shell extension's effects (its prefs.js shows the same): key, title,
/// subtitle, the key it needs on.
pub const EFFECTS: [(&str, &str, &str, Option<&str>); 8] = [
    ("glass", "Glass", "The top bar, menus and notifications blur what's behind them", None),
    ("window-glass", "Glass windows", "App windows blur what's behind them; reopen apps to see it", Some("glass")),
    ("lighting", "Lighting", "Menu edges light up from the button that opened them", None),
    ("power-on", "Power-on", "A menu's lit edge traces out as the menu opens", Some("lighting")),
    ("glow", "Glow", "Accent-colored switches and sliders glow; reopen apps to see it", None),
    ("focus-brackets", "Focus brackets", "Corner brackets mark the keyboard focus outside app windows", None),
    ("glass-off-gaming", "Disable glass when gaming", "Glass and lighting turn off while a game runs with GameMode", None),
    ("glass-off-power-saver", "Disable glass in Power Saver", "Glass and lighting turn off while the power mode is Power Saver", None),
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

/// What Open on a session runs: the Agents app on it when it is there; a
/// terminal that starts the agent again, or attaches to a session started
/// by hand, when not
pub fn open_session_argv(cli: &OsStr, agents_app: Option<&OsStr>, s: &SessionInfo) -> R<Vec<OsString>> {
    if let Some(app) = agents_app {
        return Ok(vec![app.to_os_string(), OsString::from(&s.name)]);
    }
    if s.agent_truthy {
        let agent = s
            .agent
            .clone()
            // Gio.Subprocess's argv takes paths
            .ok_or_else(|| Raised::new("TypeError", &format!("expected str, bytes or os.PathLike object, not {}", s.agent_type)))?;
        return Ok(argv(&[
            os("ptyxis"),
            os("-s"),
            os("--new-window"),
            os("--"),
            cli,
            os("agent"),
            os("run"),
            os(&agent),
            os("--tmux"),
            os(&s.name),
        ]));
    }
    Ok(argv(&[
        os("ptyxis"),
        os("-s"),
        os("--new-window"),
        os("--"),
        os("tmux"),
        os("-L"),
        &gui::tmux_socket(),
        os("attach-session"),
        os("-t"),
        os(&format!("={}", s.name)),
    ]))
}

// ------------------------------------------------------------ readings ----

/// "dismissed" or "not authorized" in a failed pkexec's output: the
/// password prompt was dismissed, which is an answer, not an error
pub fn refused(out: &str) -> bool {
    let l = out.to_lowercase();
    l.contains("dismissed") || l.contains("not authorized")
}

/// out.strip()[-n:]
pub fn tail(out: &str, n: usize) -> String {
    py::tail(py::strip(out), n)
}

/// What `pulsar manifest --json` sets: the release row's subtitle, then
/// the image row's. A handler that raised partway leaves what it set
/// before, so each is None from where it stopped, and `error` says why.
#[derive(Debug, Default, PartialEq)]
pub struct Manifest {
    pub release: Option<String>,
    pub image: Option<String>,
    pub error: Option<Raised>,
}

/// `parse(out) or {}`: the value, or an empty dict for one that is falsy or not JSON
fn parsed_or_empty(out: &str) -> R<Value> {
    match py::loads(out)? {
        Some(v) if py::truthy(Some(&v)) => Ok(v),
        _ => Ok(Value::Object(Default::default())),
    }
}

/// `_manifest`
pub fn manifest(out: &str) -> Manifest {
    let mut r = Manifest::default();
    let step = |r: &mut Manifest| -> R<()> {
        let m = parsed_or_empty(out)?;
        let rel = py::get(&m, "release")?;
        r.release = Some(match rel {
            Some(v) if py::truthy(Some(v)) => py::as_text(v)?,
            _ => "Unknown release".into(),
        });
        let built = match py::get(&m, "built")? {
            None => String::new(),
            Some(Value::String(s)) => built_words(&s.clone())?,
            Some(other) => {
                return Err(Raised::new("AttributeError", &format!("'{}' object has no attribute 'replace'", py::type_name(other))))
            }
        };
        let mut parts = Vec::new();
        let version = py::get(&m, "version")?;
        if py::truthy(version) {
            parts.push(match version {
                Some(Value::String(s)) => s.clone(),
                Some(other) => {
                    return Err(Raised::new(
                        "TypeError",
                        &format!("sequence item 0: expected str instance, {} found", py::type_name(other)),
                    ))
                }
                None => String::new(),
            });
        }
        if !built.is_empty() {
            parts.push(built);
        }
        let image = parts.join(" · ");
        r.image = Some(if image.is_empty() { "Unknown".into() } else { image });
        Ok(())
    };
    if let Err(e) = step(&mut r) {
        r.error = Some(e);
    }
    r
}

/// "built October 3" for an ISO time (a trailing Z read as +00:00) in the
/// local zone; "" for one fromisoformat refuses
pub fn built_words(built: &str) -> R<String> {
    let s = built.replace('Z', "+00:00");
    match isodate::fromisoformat(&s) {
        Err(_) => Ok(String::new()),
        Ok(p) => {
            let (_, m, d) = isodate::local_day(&p)?;
            Ok(format!("built {} {}", gui::month_name(m), d))
        }
    }
}

/// What `pulsar status --json` shows on the Going back group
#[derive(Debug, PartialEq)]
pub struct Status {
    pub prev_subtitle: String,
    pub rollback_visible: bool,
    /// what the Roll Back dialog names: (self.prev or {}).get("version", "the previous image")
    pub prev_version: String,
    pub pinned: bool,
    pub pin_sensitive: bool,
}

/// `_status`
pub fn status(out: &str) -> R<Status> {
    let top = parsed_or_empty(out)?;
    let deps_v = py::get(&top, "deployments")?;
    let empty = Vec::new();
    let deps: &Vec<Value> = match deps_v {
        Some(Value::Array(a)) => a,
        Some(v) if !py::truthy(Some(v)) => &empty,
        None => &empty,
        Some(Value::Object(_)) | Some(Value::String(_)) => {
            return Err(Raised::new("AttributeError", "'str' object has no attribute 'get'"));
        }
        Some(other) => return Err(Raised::new("TypeError", &format!("'{}' object is not iterable", py::type_name(other)))),
    };
    // next(d for d in deps if d.get("booted"))
    let mut booted = None;
    for d in deps {
        if py::truthy(py::get(d, "booted")?) {
            booted = Some(d);
            break;
        }
    }
    let mut prev = None;
    for (i, d) in deps.iter().enumerate() {
        if !py::truthy(py::get(d, "booted")?) && !py::truthy(py::get(d, "staged")?) {
            prev = Some((i, d));
            break;
        }
    }
    // The first deployment is the one the next start boots.
    let (prev_subtitle, rollback_visible) = match prev {
        None => ("There is no previous image on this computer yet".to_string(), false),
        Some((0, p)) => (format!("{} starts at the next restart", version_of(p)), false),
        Some((_, p)) => {
            let when = gui::day(py::get(p, "timestamp")?);
            let mut s = version_of(p);
            if let Some(w) = when {
                s += &format!(" · built {w}");
            }
            (s, true)
        }
    };
    let prev_version = match prev {
        Some((_, p)) if py::truthy(Some(p)) => match py::get(p, "version")? {
            Some(v) => py::str_of(Some(v)),
            None => "the previous image".into(),
        },
        _ => "the previous image".into(),
    };
    let pinned = match booted {
        Some(b) => py::truthy(py::get(b, "pinned")?),
        None => false,
    };
    Ok(Status { prev_subtitle, rollback_visible, prev_version, pinned, pin_sensitive: booted.is_some() })
}

/// prev.get('version', '?') in an f-string
fn version_of(p: &Value) -> String {
    match py::get(p, "version") {
        Ok(Some(v)) => py::str_of(Some(v)),
        _ => "?".into(),
    }
}

/// `_auto`: "On" when the timer is enabled
pub fn auto_label(out: &str) -> &'static str {
    if py::strip(out) == "enabled" {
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

/// `_checked`: exit 10 means an update is out; the JSON says it either way
pub fn checked(out: &str) -> R<UpdateRow> {
    let s = py::strip(out);
    let line = if s.is_empty() { String::new() } else { py::last_line(s) };
    let r = parsed_or_empty(&line)?;
    let st = py::get(&r, "status")?;
    let field = |k: &str| -> R<String> {
        Ok(match py::get(&r, k)? {
            Some(v) => py::str_of(Some(v)),
            None => "?".into(),
        })
    };
    Ok(if py::eq_str(st, "current") {
        UpdateRow {
            title: "Up to date".into(),
            subtitle: format!("{} is the newest image", field("booted")?),
            button: ("Check Again", Some("flat"), UpdateAction::Check),
        }
    } else if py::eq_str(st, "available") {
        UpdateRow {
            title: "Update available".into(),
            subtitle: format!("{} is out", field("latest")?),
            button: ("Download", Some("suggested-action"), UpdateAction::Download),
        }
    } else if py::eq_str(st, "staged") {
        UpdateRow {
            title: "Restart to update".into(),
            subtitle: format!("{} is downloaded and starts at the next restart", field("latest")?),
            button: ("Restart…", None, UpdateAction::Restart),
        }
    } else {
        UpdateRow {
            title: "Could not check for updates".into(),
            subtitle: if s.is_empty() { String::new() } else { py::head(&line, 200) },
            button: ("Try Again", Some("flat"), UpdateAction::Check),
        }
    })
}

pub const CHECKING: &str = "Checking for updates";
pub const DOWNLOADING: (&str, &str) = ("Downloading the update", "You can close this window. A notification says when it's done.");
pub const DOWNLOAD_FAILED: (&str, &str) = ("Could not download the update", "See why: journalctl -u pulsar-update-stage");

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

/// What a session's row keeps for its buttons (the original's self.s):
/// before its first update, only its name
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionInfo {
    pub name: String,
    /// s.get("agent") when it is a str
    pub agent: Option<String>,
    pub agent_truthy: bool,
    pub agent_type: &'static str,
    pub ended: bool,
    pub worktree: bool,
}

impl SessionInfo {
    pub fn named(name: &str) -> SessionInfo {
        SessionInfo { name: name.into(), agent_type: "NoneType", ..Default::default() }
    }

    pub fn is_claude(&self) -> bool {
        self.agent.as_deref() == Some("claude")
    }

    /// The End dialog: heading and body
    pub fn end_dialog(&self) -> (String, String) {
        let back = if self.is_claude() { " Starting it again resumes the conversation." } else { "" };
        (format!("End {}?", self.name), format!("The agent stops, and the session closes.{back}"))
    }

    /// The Forget dialog: heading and body
    pub fn forget_dialog(&self) -> (String, String) {
        (format!("Forget {}?", self.name), gui::forget_body(self.is_claude(), self.worktree))
    }
}

/// A session row's update, in the order the original set it; the steps
/// after an error stay as they were
#[derive(Debug, Default, PartialEq)]
pub struct SessionView {
    pub info: Option<SessionInfo>,
    pub subtitle: Option<String>,
    pub live: bool,
    pub go_visible: bool,
    pub rows: Option<Vec<(String, String)>>,
    pub snapshots: Option<bool>,
    pub error: Option<Raised>,
}

/// `SessionRow.update(s, now)`
pub fn session_view(s: &Value, now: py::Int, h: &str) -> SessionView {
    let mut v = SessionView::default();
    let run = |v: &mut SessionView| -> R<()> {
        let name = py::str_of(Some(py::index(s, "name")?));
        let agent = py::get(s, "agent")?;
        v.info = Some(SessionInfo {
            name,
            agent: match agent {
                Some(Value::String(a)) => Some(a.clone()),
                _ => None,
            },
            agent_truthy: py::truthy(agent),
            agent_type: agent.map_or("NoneType", py::type_name),
            ended: py::eq_str(py::get(s, "state")?, "ended"),
            worktree: py::truthy(py::get(s, "worktree_of")?),
        });
        v.subtitle = Some(gui::session_subtitle(s, now)?);
        v.live = !py::eq_str(py::get(s, "state")?, "ended");
        v.go_visible = v.live || py::truthy(agent);
        v.rows = Some(gui::session_rows(s, h)?);
        let snaps = py::get(s, "snapshots")?;
        v.snapshots = Some(match snaps {
            Some(x) if py::truthy(Some(x)) => py::gt_zero(x)?,
            _ => false,
        });
        Ok(())
    };
    if let Err(e) = run(&mut v) {
        v.error = Some(e);
    }
    v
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
    /// the sessions, sorted: each name, and each row's update by its key
    Rows { names: Vec<NameKey>, views: Vec<(Option<String>, SessionView)> },
}

/// A session's name as the row table keys it
#[derive(Clone, Debug, PartialEq)]
pub enum NameKey {
    Str(String),
    /// null: the original's None, a dict key like any other, and a row
    /// titled None (PyGObject takes title=None)
    Null,
    /// a name of any other kind: making its row raises this
    Other(Raised),
}

impl NameKey {
    /// The row table's key (None for null), or what making the row raised
    pub fn key(&self) -> Result<Option<String>, &Raised> {
        match self {
            NameKey::Str(s) => Ok(Some(s.clone())),
            NameKey::Null => Ok(None),
            NameKey::Other(e) => Err(e),
        }
    }
}

/// `_sessions`, up to the rows: Err is what the original raised before
/// touching any row (the sort, a session with no name)
pub fn sessions(ok: bool, out: &str, agents_app: bool, now: py::Int, h: &str) -> R<Sessions> {
    if !ok {
        return Ok(Sessions::Nothing);
    }
    let mut found = match py::loads(out)? {
        Some(Value::Array(a)) => a,
        _ => return Ok(Sessions::Nothing),
    };
    gui::sort_sessions(&mut found)?;
    if agents_app {
        let live: Vec<&Value> = found.iter().filter(|s| !py::truthy(py::get(s, "archived").ok().flatten())).collect();
        let waiting = live.iter().filter(|s| py::eq_str(py::get(s, "state").ok().flatten(), "waiting")).count();
        let working = live.iter().filter(|s| py::eq_str(py::get(s, "state").ok().flatten(), "running")).count();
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
        return Ok(Sessions::AppRow(said.join(" · ")));
    }
    let mut names = Vec::new();
    for s in &found {
        let n = py::index(s, "name")?;
        names.push(match n {
            Value::String(x) => NameKey::Str(x.clone()),
            Value::Null => NameKey::Null,
            other => NameKey::Other(match py::hashable(Some(other)) {
                Err(e) => e,
                Ok(()) => py::not_a_string(other),
            }),
        });
    }
    let views = found
        .iter()
        .map(|s| {
            let key = match py::index(s, "name") {
                Ok(Value::String(x)) => Some(x.clone()),
                _ => None,
            };
            (key, session_view(s, now, h))
        })
        .collect();
    Ok(Sessions::Rows { names, views })
}

pub const SESSIONS_EMPTY: (&str, &str) = ("No sessions yet", "Start one in a terminal: pulsar agent run <agent> --tmux <name>");

/// What a dry run of undo or redo said, as the original read it: an alert
/// (heading, text), or the confirmation's text
pub enum DryRun {
    Alert(&'static str, String),
    Confirm(String),
}

/// `shown` in undo_session (redo: false) and redo_session (redo: true)
pub fn dry_run(ok: bool, out: &str, redo: bool) -> DryRun {
    let text = py::strip(out);
    if !ok || text.starts_with("nothing to do") {
        let heading = match (ok, redo) {
            (true, false) => "Nothing to undo",
            (false, false) => "Could not undo",
            (true, true) => "Nothing to redo",
            (false, true) => "Could not redo",
        };
        return DryRun::Alert(heading, py::tail(text, 600));
    }
    DryRun::Confirm(py::tail(text, 1200))
}

/// What `agent sessions --forget --json` left behind, from its last line
pub fn forget_done(out: &str, h: &str) -> R<Option<(String, String)>> {
    let s = py::strip(out);
    let line = if s.is_empty() { String::new() } else { py::last_line(s) };
    let r = py::loads(&line)?;
    gui::forget_left(r.as_ref(), h)
}
