//! The welcome's decisions, apart from its window: where its files are, the
//! stamp, the agents page's rows and lines, and the gtk.css a theme pick is
//! re-read from. No display here, so the tests run them without one.

use crate::whats_new::here;
use gtk::glib;
use pulsar_theme::json::{self, Value};
use regex::Regex;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Welcome tour pages in order, addressed by `--page <slug>`.
pub const PAGES: [&str; 6] = ["welcome", "themes", "updates", "games", "agents", "done"];

/// Index of a named welcome page (case-insensitive).
pub fn page_index(name: &str) -> Option<usize> {
    let lower = name.trim().to_ascii_lowercase();
    PAGES.iter().position(|p| *p == lower)
}

/// Parse `--page <name>` or `--page=<name>` from argv (skipping argv[0]).
pub fn parse_start_page(args: &[OsString]) -> Option<usize> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        let s = arg.to_string_lossy();
        if s == "--page" {
            if let Some(next) = iter.next() {
                return page_index(&next.to_string_lossy());
            }
        } else if let Some(rest) = s.strip_prefix("--page=") {
            return page_index(rest);
        }
    }
    None
}

/// Lede on the themes page, using the live count of visible themes.
pub fn themes_lede(count: usize) -> String {
    if count > 0 {
        format!(
            "{count} themes recolor the apps, terminal, editor, top bar, and wallpaper, and this window with them. Apps already open, except the terminal, change when you reopen them."
        )
    } else {
        "One click recolors the apps, terminal, editor, top bar, and wallpaper, and this window with them. Apps already open, except the terminal, change when you reopen them."
            .into()
    }
}

/// Whether a theme card matches the welcome page's search filter.
pub fn matches_theme(query: &str, name: &str, slug: &str, author: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    [name, slug, author].iter().any(|s| s.to_ascii_lowercase().contains(&q))
}

/// $XDG_STATE_HOME/pulsar-welcome/shown.json: the first-login run was shown
pub fn stamp() -> Result<PathBuf, pulsar_theme::Error> {
    Ok(pulsar_theme::xdg("XDG_STATE_HOME", ".local/state")?.join("pulsar-welcome").join("shown.json"))
}

/// the engine's state folder's welcome.pending, which `init` leaves for the welcome
pub fn pending() -> Result<PathBuf, pulsar_theme::Error> {
    Ok(pulsar_theme::state_dir()?.join(pulsar_theme::WELCOME_PENDING))
}

/// The CLI the agents page drives: PULSAR_CLI (a build of rust/pulsar-cli),
/// else the image's. (A checkout's cli/pulsar was the bash CLI, which went
/// in 2026-12.)
pub fn pulsar_cli() -> OsString {
    std::env::var_os("PULSAR_CLI").filter(|p| !p.is_empty()).unwrap_or_else(|| "/usr/bin/pulsar".into())
}

/// where the welcome's brand marks are: the image's, then a checkout's
pub fn brand_dirs() -> [PathBuf; 2] {
    [
        PathBuf::from("/usr/share/pulsar/brand"),
        here().parent().unwrap_or(Path::new("/")).join("system_files/usr/share/pulsar/brand"),
    ]
}

/// The home folder, as pulsar-theme finds it: HOME, or the account's in
/// passwd when HOME is not set. One that is not a full path is an error.
pub fn home() -> Result<PathBuf, pulsar_theme::Error> {
    pulsar_theme::sys::home_dir()
}

/// Whether init bound Super+T in this account (it skips a taken one).
pub fn shortcut_bound() -> bool {
    let Ok(st) = pulsar_theme::state_dir() else { return false };
    let Ok(b) = std::fs::read(st.join("init.json")) else { return false };
    shortcut_bound_in(&b)
}

/// shortcut_bound() on init.json's bytes. read_text() decoded them as
/// Whether the record names a shortcut. Bytes that aren't UTF-8 or aren't
/// JSON count as unbound.
pub fn shortcut_bound_in(b: &[u8]) -> bool {
    if std::str::from_utf8(b).is_err() {
        return false;
    }
    let Ok(v) = json::from_str::<Value>(std::str::from_utf8(b).unwrap_or_default()) else { return false };
    v.get("shortcut").and_then(Value::as_str).is_some_and(|s| !s.is_empty())
}

/// Unwrap the @media (prefers-color-scheme: ...) block that applies and
/// drop the other; everything outside them is kept as it is.
pub fn resolve_scheme(css: &str, dark: bool) -> String {
    let want = if dark { "dark" } else { "light" };
    let pat = Regex::new(&format!(
        r"@media{s}*\({s}*prefers-color-scheme{s}*:{s}*(dark|light){s}*\){s}*\{{",
        s = r"\s"
    ))
    .unwrap();
    let b = css.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while let Some(m) = pat.captures_at(css, i) {
        let (start, end) = (m.get(0).unwrap().start(), m.get(0).unwrap().end());
        out.push_str(&css[i..start]);
        let mut depth = 1;
        let mut j = end;
        while j < b.len() && depth != 0 {
            match b[j] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            j += 1;
        }
        if &m[1] == want {
            // css[m.end():j - 1]: the block without its closing brace, or,
            // when it never closes, without the text's last character
            let stop = if depth == 0 {
                j - 1
            } else {
                css[..j].char_indices().next_back().map(|(k, _)| k).unwrap_or(0)
            };
            if stop > end {
                out.push_str(&css[end..stop]);
            }
        }
        i = j;
    }
    out.push_str(&css[i..]);
    out
}

/// One agent on the agents page.
#[derive(Clone, Debug)]
pub struct AgentRow {
    pub name: String,
    pub command: String,
    pub state: String,
    pub title: String,
    pub vendor: String,
    /// what `agent list --json` read from the agent's files about the guide
    pub guide: Value,
}

impl AgentRow {
    fn guide_str(&self, k: &str) -> Option<String> {
        self.guide.as_object().and_then(|o| o.get(k)).and_then(Value::as_str).map(String::from)
    }
}

/// What an agent's entry holds under k, as text; empty when it has none
fn field(a: &json::Obj, k: &str) -> Option<String> {
    a.get(k).and_then(Value::as_str).map(String::from)
}

/// `pulsar agent list --json` as rows, alphabetical so no vendor is first by
/// default. "Claude Code (Anthropic)" splits into title and vendor.
pub fn agent_rows(text: &str) -> Vec<AgentRow> {
    let Ok(agents) = json::from_str::<Value>(text) else { return Vec::new() };
    let Value::Array(agents) = agents else { return Vec::new() };
    // re.match(r"^(.*?)\s*\((.*)\)$"): $ also before a last newline
    let re = Regex::new(&format!(r"^(.*?)\s*\((.*)\)\n?\z")).unwrap();
    let mut rows = Vec::new();
    for a in &agents {
        let Some(a) = a.as_object() else { continue };
        let desc = field(a, "description").unwrap_or_default();
        let (title, vendor) = match re.captures(&desc) {
            Some(m) => (m[1].to_string(), m[2].to_string()),
            None => {
                let t = if desc.is_empty() { field(a, "name").unwrap_or_else(|| "?".into()) } else { desc.clone() };
                (t, String::new())
            }
        };
        let guide = a.get("guide").filter(|g| g.is_object()).cloned().unwrap_or_else(|| Value::Object(json::Obj::new()));
        rows.push(AgentRow {
            name: field(a, "name").unwrap_or_default(),
            command: field(a, "command").unwrap_or_default(),
            state: field(a, "state").unwrap_or_default(),
            title,
            vendor,
            guide,
        });
    }
    rows.sort_by(|x, y| x.name.cmp(&y.name));
    rows
}

/// What the agents page says once `pulsar agent add` has installed a: ready,
/// and, when Pulsar couldn't give it the guide, the line that does. a is an
/// agent_rows row; its guide is what `agent list --json` read from the
/// agent's files, so the line is there until someone adds it.
/// Err is that there is no home folder.
pub fn added_status(a: &AgentRow) -> Result<String, pulsar_theme::Error> {
    let esc = |s: &str| glib::markup_escape_text(s).to_string();
    let mut text = format!(
        "{} is ready. Sign in once, then run <tt>{}</tt> from any terminal or the Agents app.",
        esc(&a.title),
        esc(&a.command)
    );
    let home = home()?.to_string_lossy().into_owned();
    let mut file = a.guide_str("file").unwrap_or_default();
    if file == home || file.starts_with(&format!("{home}/")) {
        file = format!("~{}", &file[home.len()..]);
    }
    let state = a.guide_str("state");
    let line = a.guide_str("line").unwrap_or_default();
    match state.as_deref() {
        Some("add-line") if !file.is_empty() && !line.is_empty() => {
            text += &format!(
                "\nIt doesn't have Pulsar's guide for agents. Add this line to <tt>{}</tt> to give it the guide:\n<tt>{}</tt>",
                esc(&file),
                esc(&line)
            );
        }
        Some("unlinked") => {
            text += &format!(
                "\nIt doesn't have Pulsar's guide for agents. Run <tt>pulsar agent add {}</tt> again to link it.",
                esc(&a.name)
            );
        }
        Some("missing") => {
            text += &format!(
                "\nThis image has no guide for agents yet. After the next update, run <tt>pulsar agent add {}</tt> again to link it.",
                esc(&a.name)
            );
        }
        _ => {}
    }
    Ok(text)
}

/// `pulsar agent default`: the agent `agent ask` and crash notices use, or
/// None when it fails or takes more than ten seconds.
pub fn agent_default() -> Option<String> {
    let mut child = std::process::Command::new(pulsar_cli())
        .args(["agent", "default"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let mut err = child.stderr.take()?;
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    let err_reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let b = reader.join().ok()?;
    let _ = err_reader.join();
    if status.success() {
        Some(String::from_utf8_lossy(&b).trim().to_string())
    } else {
        None
    }
}

/// Stamp shown.json and clear init's marker, saying on stderr when it can't.
pub fn mark_shown() {
    let (stamp, pending) = match (stamp(), pending()) {
        (Ok(s), Ok(p)) => (s, p),
        (Err(e), _) | (_, Err(e)) => {
            pulsar_theme::sys::eprint(&format!("pulsar-welcome: {e}"));
            return;
        }
    };
    let data = format!("{{\"at\": \"{}\"}}", pulsar_theme::sys::now_iso());
    let r = pulsar_theme::atomic_write(&stamp, data.as_bytes()).map_err(|e| e.msg).and_then(|()| {
        match std::fs::remove_file(&pending) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(pulsar_theme::Error::io(&e, &pending).msg),
            _ => Ok(()),
        }
    });
    if let Err(e) = r {
        pulsar_theme::sys::eprint(&format!("pulsar-welcome: could not stamp {}: {e}", stamp.display()));
    }
}

/// True when GNOME Initial Setup has already completed for this account.
pub fn initial_setup_done() -> bool {
    pulsar_theme::xdg("XDG_CONFIG_HOME", ".config")
        .map(|d| d.join("gnome-initial-setup-done").exists())
        .unwrap_or(false)
}

/// First-boot default Flatpaks state, read from the stamp and live status file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppsStatus {
    Ready,
    WaitingNetwork { done: u64, total: u64 },
    Installing { done: u64, total: u64, current: String },
    Partial { done: u64, total: u64, missing: u64 },
    Unknown,
}

pub fn apps_status() -> AppsStatus {
    let stamp = std::env::var_os("PULSAR_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/lib/pulsar"))
        .join("flatpaks-installed");
    let status = std::env::var_os("PULSAR_FLATPAKS_STATUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/run/pulsar-flatpaks/status.json"));
    apps_status_from(&stamp, &status)
}

pub fn apps_status_from(stamp: &Path, status_file: &Path) -> AppsStatus {
    if stamp.exists() {
        return AppsStatus::Ready;
    }
    let Ok(text) = std::fs::read_to_string(status_file) else {
        return AppsStatus::Unknown;
    };
    let Ok(Value::Object(o)) = json::from_str::<Value>(&text) else {
        return AppsStatus::Unknown;
    };
    let num = |k: &str| o.get(k).and_then(Value::as_f64).map(|n| n.max(0.0) as u64).unwrap_or(0);
    let state = o.get("state").and_then(Value::as_str).unwrap_or("");
    let done = num("done");
    let total = num("total");
    let missing = num("missing");
    let current = o.get("current").and_then(Value::as_str).unwrap_or("").to_string();
    match state {
        "done" => AppsStatus::Ready,
        "waiting-network" => AppsStatus::WaitingNetwork { done, total },
        "running" => AppsStatus::Installing { done, total, current },
        "partial" => AppsStatus::Partial { done, total, missing },
        _ => AppsStatus::Unknown,
    }
}

pub fn friendly_app(id: &str) -> String {
    let base = id.split("//").next().unwrap_or(id);
    match base {
        "com.valvesoftware.Steam" => "Steam".into(),
        "io.github.Faugus.faugus-launcher" => "Faugus Launcher".into(),
        "com.heroicgameslauncher.hgl" => "Heroic Games Launcher".into(),
        "com.vysp3r.ProtonPlus" => "ProtonPlus".into(),
        "com.github.tchx84.Flatseal" => "Flatseal".into(),
        "com.usebottles.bottles" => "Bottles".into(),
        "com.github.Matoking.protontricks" => "Protontricks".into(),
        "org.virt_manager.virt-manager" => "Virtual Machine Manager".into(),
        "org.freedesktop.Platform.VulkanLayer.MangoHud" => "MangoHud".into(),
        "com.discordapp.Discord" => "Discord".into(),
        "com.obsproject.Studio" => "OBS Studio".into(),
        "com.github.wwmm.easyeffects" => "EasyEffects".into(),
        other => other.rsplit('.').next().unwrap_or(other).to_string(),
    }
}

/// Text shown on the Games page for `AppsStatus`; None when ready or unknown.
pub fn apps_banner_text(st: &AppsStatus) -> Option<(String, String)> {
    match st {
        AppsStatus::Ready | AppsStatus::Unknown => None,
        AppsStatus::WaitingNetwork { done, total } if *total > 0 => Some((
            "Default apps are waiting for a network".into(),
            format!("{done} of {total} apps are installed. Connect to Wi-Fi or Ethernet to download the rest automatically."),
        )),
        AppsStatus::WaitingNetwork { .. } => Some((
            "Default apps are waiting for a network".into(),
            "Connect to Wi-Fi or Ethernet to download the remaining default apps automatically.".into(),
        )),
        AppsStatus::Installing { done, total, current } => {
            let head = if *total > 0 {
                format!("Installing default apps ({done} of {total})")
            } else {
                "Installing default apps".into()
            };
            let body = if current.is_empty() {
                "Apps appear in the app grid as each one finishes.".into()
            } else {
                format!("Downloading {} now. Apps appear in the app grid as each one finishes.", friendly_app(current))
            };
            Some((head, body))
        }
        AppsStatus::Partial { missing, .. } => Some((
            "Default apps are still finishing".into(),
            format!("{missing} app{} left to download. Pulsar retries automatically, or run <tt>sudo pulsar setup apps</tt>.", if *missing == 1 { "" } else { "s" }),
        )),
    }
}

/// Subtitle for an agent row, avoiding a leading middle dot when vendor is empty.
pub fn agent_subtitle(vendor: &str, is_default: bool) -> String {
    match (vendor.is_empty(), is_default) {
        (true, true) => "default".into(),
        (true, false) => String::new(),
        (false, true) => format!("{vendor} \u{b7} default"),
        (false, false) => vendor.into(),
    }
}

/// Initial status shown while `pulsar agent add` runs.
pub fn installing_status(title: &str, has_installed_agent: bool) -> String {
    if has_installed_agent {
        format!("Installing {title}…")
    } else {
        format!("Installing {title}. The first install also creates the agents toolbox.")
    }
}

/// Turn a progress line from `pulsar agent add` into a clean status sentence.
pub fn agent_install_line(line: &str, title: &str) -> Option<String> {
    let t = line.trim();
    if t.is_empty() {
        return None;
    }
    if t.starts_with("using toolbox ") {
        return Some("Using the existing agents toolbox…".into());
    }
    if t.starts_with("creating toolbox ") {
        return Some("Creating the agents toolbox (downloading the Fedora container image)…".into());
    }
    if t.starts_with("installing npm inside ") {
        return Some("Installing Node.js and npm inside the agents toolbox…".into());
    }
    if t.starts_with("installing uv inside ") {
        return Some("Installing uv inside the agents toolbox…".into());
    }
    if t.starts_with("installing ") {
        return Some(format!("Downloading and installing {title}…"));
    }
    if t.starts_with("wrote ") {
        return Some(format!("Adding the {title} command to your PATH…"));
    }
    if t.starts_with("linked skills into ") {
        return Some(format!("Linking Pulsar skills for {title}…"));
    }
    if t.starts_with("registered the pulsar MCP server") {
        return Some(format!("Configuring Pulsar MCP tools for {title}…"));
    }
    None
}

/// Friendly offline hint when an agent install fails due to no network.
pub fn offline_install_hint(out: &str) -> Option<&'static str> {
    let l = out.to_ascii_lowercase();
    let offline = [
        "could not resolve host",
        "temporary failure in name resolution",
        "network is unreachable",
        "no route to host",
        "enotfound",
        "eai_again",
        "failed to download metadata",
        "cannot prepare internal mirrorlist",
    ]
    .iter()
    .any(|p| l.contains(p));
    offline.then_some("No internet connection was available. Connect to a network and try installing again.")
}

/// Shortcuts to show on the final page, reading what pulsar-shortcuts bound
/// when available so Super+Space vs Super+/ matches the account's actual binding.
pub fn shortcuts_summary() -> Vec<(String, &'static str)> {
    let bound_t = shortcut_bound();
    let state = pulsar_theme::xdg("XDG_STATE_HOME", ".local/state")
        .ok()
        .and_then(|d| std::fs::read_to_string(d.join("pulsar/shortcuts")).ok());
    shortcuts_summary_from(bound_t, state.as_deref())
}

pub fn shortcuts_summary_from(bound_t: bool, shortcuts_state: Option<&str>) -> Vec<(String, &'static str)> {
    let mut menu_key = "Super+Space".to_string();
    let mut show_menu = true;
    let mut show_screen = true;
    if let Some(s) = shortcuts_state {
        for line in s.lines() {
            let Some((id, res)) = line.split_once('\t') else { continue };
            match id {
                "pulsar-menu" => {
                    if res.contains("<Super>slash") {
                        menu_key = "Super+/".into();
                    } else if res.starts_with("not bound") {
                        show_menu = false;
                    }
                }
                "pulsar-screen-text" => {
                    if res.starts_with("not bound") {
                        show_screen = false;
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    if show_menu {
        out.push((menu_key, "open Pulsar Commands (apps, math, themes, actions)"));
    }
    if bound_t {
        out.push(("Super+T".into(), "switch themes"));
    }
    if show_screen {
        out.push(("Super+Print".into(), "copy text or QR codes from the screen"));
    }
    out.push(("Super+F".into(), "toggle fullscreen for the active window"));
    out
}

/// GNOME's own first-login setup (language, keyboard, online accounts) runs
/// in an account an administrator created, until it is done. Two first-login
/// windows at once is one too many: the welcome waits.
pub fn initial_setup_running() -> bool {
    use std::os::unix::fs::MetadataExt;
    let uid = unsafe { libc::getuid() };
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    for p in dir.flatten() {
        let name = p.file_name();
        if name.is_empty() || !name.to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let path = p.path();
        let Ok(md) = std::fs::metadata(&path) else { continue };
        if md.uid() != uid {
            continue;
        }
        // comm is cut at 15
        if let Ok(c) = std::fs::read_to_string(path.join("comm")) {
            if c.trim() == "gnome-initial-s" {
                return true;
            }
        }
    }
    false
}
