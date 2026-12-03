//! The welcome's decisions, apart from its window: where its files are, the
//! stamp, the agents page's rows and lines, and the gtk.css a theme pick is
//! re-read from. No display here, so the tests run them without one.

use crate::whats_new::here;
use gtk::glib;
use pulsar_theme::json::{self, Value};
use pulsar_theme::pystr::PyStr;
use pulsar_theme::text::{py_strip, PY_SPACE};
use regex::Regex;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// $XDG_STATE_HOME/pulsar-welcome/shown.json: the first-login run was shown
pub fn stamp() -> Result<PathBuf, pulsar_theme::Error> {
    Ok(pulsar_theme::xdg("XDG_STATE_HOME", ".local/state")?.join("pulsar-welcome").join("shown.json"))
}

/// the engine's state folder's welcome.pending, which `init` leaves for the welcome
pub fn pending() -> Result<PathBuf, pulsar_theme::Error> {
    Ok(pulsar_theme::state_dir()?.join(pulsar_theme::WELCOME_PENDING))
}

/// The CLI the agents page drives. From a checkout, the checkout's own.
pub fn pulsar_cli() -> OsString {
    if let Some(p) = std::env::var_os("PULSAR_CLI").filter(|p| !p.is_empty()) {
        return p;
    }
    let co = here().parent().unwrap_or(Path::new("/")).join("cli").join("pulsar");
    if co.exists() {
        co.into_os_string()
    } else {
        "/usr/bin/pulsar".into()
    }
}

/// where the welcome's brand marks are: the image's, then a checkout's
pub fn brand_dirs() -> [PathBuf; 2] {
    [
        PathBuf::from("/usr/share/pulsar/brand"),
        here().parent().unwrap_or(Path::new("/")).join("system_files/usr/share/pulsar/brand"),
    ]
}

/// Path.home(): os.path.expanduser("~") as a path. $HOME (an empty one
/// too), else the account's passwd entry; its trailing slashes stripped
/// ("" and "/" are "/"), then pathlib's normalising ("//x" kept, "/a/./b/"
/// is "/a/b"). "~" itself (HOME="~", or no entry to look up) is pathlib's
/// RuntimeError.
pub fn home() -> Result<PathBuf, pulsar_theme::Error> {
    home_from(std::env::var_os("HOME").or_else(passwd_home))
}

/// Path.home() for this HOME (or passwd entry, when HOME is unset)
pub fn home_from(h: Option<OsString>) -> Result<PathBuf, pulsar_theme::Error> {
    use std::os::unix::ffi::OsStringExt;
    // posixpath.expanduser returns "~" unchanged when there is nothing to look up
    let mut v = h.map(OsString::into_vec).unwrap_or_else(|| b"~".to_vec());
    while v.last() == Some(&b'/') {
        v.pop();
    }
    if v.is_empty() {
        v.push(b'/');
    }
    if v == b"~" {
        return Err(pulsar_theme::Error { name: "RuntimeError".into(), msg: "Could not determine home directory.".into(), exit: None });
    }
    Ok(pulsar_theme::sys::ppath(OsString::from_vec(v)))
}

/// pwd.getpwuid(os.getuid()).pw_dir, or None when there is no entry
fn passwd_home() -> Option<OsString> {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0 as libc::c_char; 16384];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: buf outlives pw, whose strings point into it
    let r = unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if r != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    // SAFETY: pw_dir is a NUL-terminated string in buf
    Some(std::ffi::OsStr::from_bytes(unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) }.to_bytes()).to_os_string())
}

/// Whether init bound Super+T in this account (it skips a taken one).
pub fn shortcut_bound() -> bool {
    let Ok(st) = pulsar_theme::state_dir() else { return false };
    let Ok(b) = std::fs::read(st.join("init.json")) else { return false };
    shortcut_bound_in(&b)
}

/// shortcut_bound() on init.json's bytes. read_text() decoded them as
/// UTF-8, strictly: bytes that aren't are its UnicodeDecodeError, a
/// ValueError the original caught, so the shortcut counts as unbound.
pub fn shortcut_bound_in(b: &[u8]) -> bool {
    if std::str::from_utf8(b).is_err() {
        return false;
    }
    let Ok(v) = json::loads(&PyStr::decode_escape(b)) else { return false };
    v.as_obj().and_then(|o| o.get("shortcut")).is_some_and(json::truthy)
}

/// Unwrap the @media (prefers-color-scheme: ...) block that applies and
/// drop the other; everything outside them is kept as it is.
pub fn resolve_scheme(css: &str, dark: bool) -> String {
    let want = if dark { "dark" } else { "light" };
    let pat = Regex::new(&format!(
        r"@media{s}*\({s}*prefers-color-scheme{s}*:{s}*(dark|light){s}*\){s}*\{{",
        s = PY_SPACE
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
        self.guide.as_obj().and_then(|o| o.get(k)).and_then(Value::as_str)
    }
}

/// a.get(k, "") of an agent's entry, as text
fn field(a: &json::Obj, k: &str) -> Option<String> {
    a.get(k).and_then(Value::as_str)
}

/// `pulsar agent list --json` as rows, alphabetical so no vendor is first by
/// default. "Claude Code (Anthropic)" splits into title and vendor.
pub fn agent_rows(text: &str) -> Vec<AgentRow> {
    let Ok(agents) = json::loads(&PyStr::from(text)) else { return Vec::new() };
    let Value::Array(agents) = agents else { return Vec::new() };
    // re.match(r"^(.*?)\s*\((.*)\)$"): $ also before a last newline
    let re = Regex::new(&format!(r"^(.*?){PY_SPACE}*\((.*)\)\n?\z")).unwrap();
    let mut rows = Vec::new();
    for a in &agents {
        let Some(a) = a.as_obj() else { continue };
        let desc = field(a, "description").unwrap_or_default();
        let (title, vendor) = match re.captures(&desc) {
            Some(m) => (m[1].to_string(), m[2].to_string()),
            None => {
                let t = if desc.is_empty() { field(a, "name").unwrap_or_else(|| "?".into()) } else { desc.clone() };
                (t, String::new())
            }
        };
        let guide = match a.get("guide") {
            Some(g) if json::truthy(g) => g.clone(),
            _ => Value::Object(json::Obj::new()),
        };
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
/// Err is what Path.home() raised, which stopped the original there.
pub fn added_status(a: &AgentRow) -> Result<String, pulsar_theme::Error> {
    let esc = |s: &str| glib::markup_escape_text(s).to_string();
    let mut text = format!(
        "{} is ready. Sign in once, then run <tt>{}</tt> from any terminal.",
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
        Some(py_strip(&String::from_utf8_lossy(&b)).to_string())
    } else {
        None
    }
}

/// datetime.now().isoformat(timespec="seconds"): local time
fn now_iso() -> String {
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// Stamp shown.json and clear init's marker, saying on stderr when it can't.
pub fn mark_shown() {
    let (stamp, pending) = match (stamp(), pending()) {
        (Ok(s), Ok(p)) => (s, p),
        (Err(e), _) | (_, Err(e)) => {
            pulsar_theme::sys::eprint(&format!("{e}"));
            return;
        }
    };
    let data = format!("{{\"at\": \"{}\"}}", now_iso());
    let r = pulsar_theme::atomic_write(&stamp, data.as_bytes()).map_err(|e| e.msg).and_then(|()| {
        match std::fs::remove_file(&pending) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(pulsar_theme::exc::os_error(&e, &pending).msg),
            _ => Ok(()),
        }
    });
    if let Err(e) = r {
        pulsar_theme::sys::eprint(&format!("pulsar-welcome: could not stamp {}: {e}", pulsar_theme::sys::es(&stamp)));
    }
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
            if py_strip(&c) == "gnome-initial-s" {
                return true;
            }
        }
    }
    false
}
