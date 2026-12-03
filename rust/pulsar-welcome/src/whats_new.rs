//! What's new in this release of Pulsar: the notes, and saying so once.
//!
//! ```text
//! pulsar_whats_new --notify    at login (pulsar-whats-new.service): the
//!                              first login on a release this account has
//!                              not seen, one notification with a "See
//!                              what's new" button
//! pulsar_whats_new --print     the current release's notes, as parsed
//! ```
//!
//! The notes are docs/releases.md, shipped as /usr/share/pulsar/releases.md;
//! the release is /usr/share/pulsar/release. The page itself is the welcome
//! app's (pulsar-welcome --whats-new), which reads the notes through notes().
//!
//! A new account is not told: its first login gets the welcome tour, which is
//! about everything, not what changed. The release it started on is recorded,
//! so the next one is news. The record is
//! $XDG_STATE_HOME/pulsar-welcome/release, the newest release announced; a
//! release is announced once, clicked or not, and only when it is newer than
//! that (by number: 26.9.1 < 26.10.1). A rollback, by hand or greenboot, says
//! nothing and leaves the record alone, so rolling forward again says nothing
//! either.
//!
//! No GTK here: the notification side runs without a display toolkit, and the
//! tests read the notes without one.
//! (Port of scripts/pulsar_whats_new.py; same files, output and commands.)

use pulsar_theme::text::{py_strip, splitlines, PY_SPACE};
use regex::Regex;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The folder this program is in (the original's HERE, the script's own).
pub fn here() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn env(k: &str) -> Option<OsString> {
    std::env::var_os(k)
}

/// $k when it is set and not empty
fn env_set(k: &str) -> Option<OsString> {
    env(k).filter(|v| !v.is_empty())
}

pub fn release_file() -> PathBuf {
    env("PULSAR_RELEASE_FILE").map(PathBuf::from).unwrap_or_else(|| "/usr/share/pulsar/release".into())
}

/// where the notes are: $PULSAR_RELEASE_NOTES, else the image's, else (from
/// a checkout) the checkout's own
pub fn notes_paths() -> Vec<PathBuf> {
    match env_set("PULSAR_RELEASE_NOTES") {
        Some(p) => vec![p.into()],
        None => vec!["/usr/share/pulsar/releases.md".into(), here().parent().unwrap_or(Path::new("/")).join("docs/releases.md")],
    }
}

pub fn welcome_path() -> OsString {
    env("PULSAR_WELCOME").unwrap_or_else(|| "/usr/libexec/pulsar/pulsar-welcome".into())
}

pub fn state_dir() -> PathBuf {
    match env_set("XDG_STATE_HOME") {
        Some(b) => b.into(),
        None => Path::new(&env("HOME").unwrap_or_else(|| "/nonexistent".into())).join(".local/state"),
    }
}

/// a file's text, its bytes that aren't UTF-8 replaced
fn read_text(p: &Path) -> std::io::Result<String> {
    std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned())
}

pub fn current_release() -> String {
    read_text(&release_file()).map(|t| py_strip(&t).to_string()).unwrap_or_default()
}

/// One part of a release number, compared as a number: its digits without
/// leading zeros, shorter first.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Num(usize, String);

/// 26.10.1 -> (26, 10, 1), to compare as numbers (as strings 26.9.1 would
/// come after 26.10.1); None for anything not dotted numbers. A digit is
/// any Unicode decimal digit, as Python's \d and int() take.
pub fn release_key(release: &str) -> Option<Vec<Num>> {
    let mut out = Vec::new();
    for part in release.split('.') {
        let mut digits = String::new();
        for c in part.chars() {
            let d = pulsar_theme::unicode::decimal(c as u32)?;
            digits.push(char::from_digit(d, 10)?);
        }
        if digits.is_empty() {
            return None;
        }
        let t = digits.trim_start_matches('0');
        let t = if t.is_empty() { "0" } else { t };
        out.push(Num(t.len(), t.to_string()));
    }
    Some(out)
}

/// html.escape(s, quote=False)
fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A line of the notes as Pango markup: `code`, **bold**, [link](url).
pub fn inline(text: &str) -> String {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"`([^`]+)`|\*\*([^*]+)\*\*|\[([^\]]+)\]\([^)]*\)").unwrap());
    let mut out = String::new();
    let mut pos = 0;
    for m in re.captures_iter(text) {
        let all = m.get(0).unwrap();
        out.push_str(&escape(&text[pos..all.start()]));
        if let Some(c) = m.get(1) {
            out.push_str(&format!("<tt>{}</tt>", escape(c.as_str())));
        } else if let Some(b) = m.get(2) {
            out.push_str(&format!("<b>{}</b>", escape(b.as_str())));
        } else {
            out.push_str(&escape(m.get(3).unwrap().as_str()));
        }
        pos = all.end();
    }
    out.push_str(&escape(&text[pos..]));
    out
}

/// A release's notes: its lede and its sections, each a heading over its
/// points, as markup.
#[derive(Clone, Debug, PartialEq)]
pub struct Notes {
    pub release: String,
    pub lede: String,
    pub sections: Vec<(String, Vec<String>)>,
}

/// The release's section of the notes text: what follows its "## <release>"
/// line, up to the next line that starts "## " (the original's
/// `^## {release}\s*$(.*?)(?=^## |\Z)`, multiline and dotall).
fn release_section<'a>(text: &'a str, release: &str) -> Option<&'a str> {
    let head = Regex::new(&format!(r"(?m)^## {}{PY_SPACE}*$", regex::escape(release))).unwrap();
    let start = head.find(text)?.end();
    let b = text.as_bytes();
    let end = (start..text.len())
        .find(|&p| (p == 0 || b[p - 1] == b'\n') && b[p..].starts_with(b"## "))
        .unwrap_or(text.len());
    Some(&text[start..end])
}

/// The release's notes, or None when the notes have no section for it.
/// Items are the bullets, their wrapped lines joined.
pub fn notes(release: Option<&str>) -> Option<Notes> {
    let release = match release {
        Some(r) if !r.is_empty() => r.to_string(),
        _ => current_release(),
    };
    if release.is_empty() {
        return None;
    }
    let text = notes_paths().iter().find_map(|p| read_text(p).ok())?;
    let body = release_section(&text, &release)?;
    let mut lede: Vec<String> = Vec::new();
    let mut sections: Vec<(String, Vec<Vec<String>>)> = Vec::new();
    // the section being filled, and the bullet in it
    let mut in_section = false;
    let mut item = false;
    let cps: Vec<u32> = body.chars().map(|c| c as u32).collect();
    for l in splitlines(&cps) {
        let line: String = l.iter().filter_map(|&c| char::from_u32(c)).collect();
        let stripped = py_strip(&line);
        if let Some(h) = line.strip_prefix("### ") {
            sections.push((py_strip(h).to_string(), Vec::new()));
            in_section = true;
            item = false;
        } else if line.starts_with("- ") && in_section {
            sections.last_mut().unwrap().1.push(vec![py_strip(&line[2..]).to_string()]);
            item = true;
        } else if line.starts_with("  ") && item && !stripped.is_empty() {
            sections.last_mut().unwrap().1.last_mut().unwrap().push(stripped.to_string());
        } else if !stripped.is_empty() && !in_section {
            lede.push(stripped.to_string());
        } else if stripped.is_empty() {
            item = false;
        }
    }
    Some(Notes {
        release,
        lede: inline(&lede.join(" ")),
        sections: sections.into_iter().map(|(h, its)| (h, its.iter().map(|i| inline(&i.join(" "))).collect())).collect(),
    })
}

/// The welcome is coming or just came: this login is the account's first.
pub fn new_account() -> bool {
    let st = state_dir();
    if st.join("pulsar-theme/welcome.pending").exists() {
        return true;
    }
    match std::fs::metadata(st.join("pulsar-welcome/shown.json")).and_then(|m| m.modified()) {
        Ok(t) => match std::time::SystemTime::now().duration_since(t) {
            Ok(d) => d.as_secs_f64() < 600.0,
            // stamped in the future: a negative age, which is less than 600
            Err(_) => true,
        },
        Err(_) => false,
    }
}

/// html.unescape of what inline() made: its &amp;, &lt; and &gt;, in one pass
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let (rep, n) = if rest.starts_with("&amp;") {
            ("&", 5)
        } else if rest.starts_with("&lt;") {
            ("<", 4)
        } else if rest.starts_with("&gt;") {
            (">", 4)
        } else {
            ("&", 1)
        };
        out.push_str(rep);
        rest = &rest[n..];
    }
    out.push_str(rest);
    out
}

/// The traceback's last line for an OSError on `path`, and status 1: how the
/// original ended when a write it does not catch failed.
fn os_fail(e: &std::io::Error, path: &Path) -> i32 {
    eprintln!("{}", pulsar_theme::exc::os_error(e, path).line());
    1
}

pub fn notify() -> i32 {
    let release = current_release();
    if release.is_empty() {
        return 0;
    }
    let rec = state_dir().join("pulsar-welcome/release");
    let seen = read_text(&rec).map(|t| py_strip(&t).to_string()).unwrap_or_default();
    // Only forward: a rollback to an older release, and the roll forward
    // again after it, are not news.
    let (cur, top) = (release_key(&release), release_key(&seen));
    if seen == release {
        return 0;
    }
    if let (Some(c), Some(t)) = (&cur, &top) {
        if c <= t {
            return 0;
        }
    }
    let dir = rec.parent().unwrap();
    if let Err(e) = std::fs::create_dir_all(dir) {
        return os_fail(&e, dir);
    }
    if let Err(e) = std::fs::write(&rec, format!("{release}\n")) {
        return os_fail(&e, &rec);
    }
    let n = notes(Some(&release));
    if new_account() || n.is_none() {
        return 0;
    }
    let n = n.unwrap();
    let tags = Regex::new(r"<[^>]+>").unwrap();
    let body = tags.replace_all(&n.lede, "");
    let r = std::process::Command::new("notify-send")
        .args([
            "--app-name=Pulsar",
            "--icon=digital.arclight.Pulsar.Welcome",
            "--action=open=See what's new",
            "--",
            &format!("Updated to Pulsar {release}"),
            &unescape(&body),
        ])
        .stdin(std::process::Stdio::inherit())
        .output();
    let Ok(r) = r else { return 0 };
    if py_strip(&String::from_utf8_lossy(&r.stdout)) == "open" {
        let e = execv(&welcome_path());
        pulsar_theme::sys::eprint(&e.line());
        return 1;
    }
    0
}

/// os.execv(w, [w, "--whats-new"]): w as given, a bare name in the working
/// folder, never looked for on PATH; the signals as this process has them.
/// Returns only on failure, with what os.execv raised (posix_error()'s
/// words: no file name in it).
pub fn execv(w: &std::ffi::OsStr) -> pulsar_theme::Error {
    use std::ffi::CString;
    let err = |name: &str, msg: String| pulsar_theme::Error { name: name.into(), msg, exit: None };
    if w.is_empty() {
        return err("ValueError", "execv() arg 2 first element cannot be empty".into());
    }
    let Ok(path) = CString::new(w.as_bytes()) else { return err("ValueError", "embedded null byte".into()) };
    let flag = CString::new("--whats-new").unwrap();
    let argv = [path.as_ptr(), flag.as_ptr(), std::ptr::null()];
    // SAFETY: path and argv are NUL-terminated and live across the call
    unsafe { libc::execv(path.as_ptr(), argv.as_ptr()) };
    let e = std::io::Error::last_os_error();
    let errno = e.raw_os_error().unwrap_or(0);
    let name = match errno {
        libc::ENOENT => "FileNotFoundError",
        libc::EACCES | libc::EPERM => "PermissionError",
        libc::EISDIR => "IsADirectoryError",
        libc::ENOTDIR => "NotADirectoryError",
        _ => "OSError",
    };
    err(name, format!("[Errno {errno}] {}", pulsar_theme::exc::strerror(errno)))
}

pub fn main(args: &[OsString]) -> i32 {
    let is = |a: &[&str]| args.len() == a.len() && args.iter().zip(a).all(|(x, y)| x.as_bytes() == y.as_bytes());
    if is(&["--notify"]) {
        return notify();
    }
    if is(&["--print"]) {
        let Some(n) = notes(None) else {
            let r = current_release();
            eprintln!("no notes for release {}", if r.is_empty() { "(none)" } else { &r });
            return 1;
        };
        println!("{}: {}", n.release, n.lede);
        for (h, items) in &n.sections {
            println!("\n{h}");
            for i in items {
                println!("  - {i}");
            }
        }
        return 0;
    }
    eprintln!("usage: pulsar_whats_new.py --notify | --print");
    2
}
