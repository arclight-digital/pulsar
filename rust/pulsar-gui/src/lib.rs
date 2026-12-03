//! What Pulsar's own GTK apps share: where the CLI is, running it in the
//! background, and how an agent session reads to a person.
//!
//! Used by pulsar-agents (and, at its switch-over, Pulsar Settings, whose
//! port carries its own copy of the part it needs). Gio only, so a test can
//! use it without a display. Sessions are the CLI's JSON as Python held
//! it (json::Value: dicts in insertion order), so every rule here reads a
//! field the way the original's s.get(...) did.
//!
//! (Port of scripts/pulsar_gui.py; the agy and opencode meters read their
//! SQLite databases with rusqlite, on the system's libsqlite3, as Python's
//! sqlite3 module did.)

pub mod json;
pub mod py;
pub mod safe_fs;

use json::{int_of, str_of, truthy, Dict, Value};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Where the program is: beside it, a checkout's cli/ and brand files
pub static HERE: LazyLock<PathBuf> = LazyLock::new(|| {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok())
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
});

/// The CLI. From a checkout, the checkout's own.
pub static PULSAR: LazyLock<String> = LazyLock::new(|| {
    if let Ok(p) = std::env::var("PULSAR_CLI") {
        if !p.is_empty() {
            return p;
        }
    }
    let local = HERE.parent().unwrap_or(Path::new("/")).join("cli").join("pulsar");
    if local.exists() {
        local.to_string_lossy().into_owned()
    } else {
        "/usr/bin/pulsar".into()
    }
});

pub fn pulsar() -> String {
    PULSAR.clone()
}

/// what `pulsar agent list` calls them
pub const AGENT_NAMES: [(&str, &str); 6] = [
    ("claude", "Claude Code"),
    ("codex", "Codex CLI"),
    ("agy", "Antigravity CLI"),
    ("opencode", "opencode"),
    ("gemini", "Gemini CLI"),
    ("aider", "aider"),
];

pub fn agent_name(a: &str) -> Option<&'static str> {
    AGENT_NAMES.iter().find(|(k, _)| *k == a).map(|(_, v)| *v)
}

/// AGENT_NAMES.get(agent, agent or fallback), as text
pub fn agent_or(agent: Option<&Value>, fallback: &str) -> String {
    if let Some(n) = agent.and_then(Value::as_str).and_then(agent_name) {
        return n.into();
    }
    if truthy(agent) {
        str_of(agent)
    } else {
        fallback.into()
    }
}

pub static TMUX_SOCKET: LazyLock<String> = LazyLock::new(|| match std::env::var("PULSAR_AGENT_TMUX_SOCKET") {
    Ok(s) if !s.is_empty() => s,
    _ => "pulsar-agents".into(),
});

/// argv in the background; done(ok, output) on the main loop. A command
/// that can't start is done at once, with GLib's message.
pub fn run<F: FnOnce(bool, String) + 'static>(argv: &[String], done: F) {
    let os: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    let proc = match gio::Subprocess::newv(&os, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE) {
        Ok(p) => p,
        Err(e) => {
            done(false, e.message().to_string());
            return;
        }
    };
    let p = proc.clone();
    // bytes, decoded here: a diff of a Latin-1 file isn't UTF-8 while the
    // command itself succeeded
    proc.communicate_async(None, None::<&gio::Cancellable>, move |res| {
        let out = match res {
            Ok((out, _)) => out.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default(),
            Err(e) => e.message().to_string(),
        };
        done(p.is_successful(), out);
    });
}

/// json.loads, None where it raised
pub fn parse(text: &str) -> Option<Value> {
    json::loads(text)
}

/// A timestamp as a date a person reads: "October 3".
pub fn day(ts: &Value) -> Option<String> {
    let t = int_of(ts)?;
    let tm = py::localtime(t)?;
    Some(format!("{} {}", py::strftime("%B", &tm), tm.tm_mday))
}

/// How long, the way a person says it: "4 min", "2 h 5 min", "3 days".
pub fn ago(seconds: i64) -> String {
    let m = seconds.max(0) / 60;
    if m < 60 {
        return format!("{m} min");
    }
    if m < 24 * 60 {
        return if m % 60 != 0 { format!("{} h {} min", m / 60, m % 60) } else { format!("{} h", m / 60) };
    }
    let d = m / (24 * 60);
    if d == 1 {
        "1 day".into()
    } else {
        format!("{d} days")
    }
}

/// 950, 12k, 273k, 3.3M
pub fn tokens(n: Option<&Value>) -> String {
    let n = match n {
        Some(v) if v.truthy() => int_of(v).unwrap_or(0),
        _ => 0,
    };
    if n < 1000 {
        return n.to_string();
    }
    if n < 1_000_000 {
        return format!("{}k", (n as f64 / 1000.0 + 0.5) as i64);
    }
    format!("{:.1}M", n as f64 / 1_000_000.0)
}

/// A path under the home folder as ~/...
pub fn home(path: Option<&str>) -> String {
    let h = py::home_dir();
    match path {
        Some(p) if p == h || p.starts_with(&format!("{h}/")) => format!("~{}", &p[h.len()..]),
        Some(p) => p.to_string(),
        None => String::new(),
    }
}

/// now - v, for a session's started/last_active (int or float)
fn since(now: i64, v: &Value) -> i64 {
    match v {
        Value::Float(f) => (now as f64 - f) as i64,
        other => now - int_of(other).unwrap_or(0),
    }
}

/// What a session is doing, in a few words.
pub fn session_doing(s: &Value, now: i64) -> String {
    match s.get_str("state") {
        Some("waiting") => {
            if s.get_str("waiting_for") == Some("Notification") { "Needs you" } else { "Waiting for you" }.into()
        }
        Some("running") => match s.get_t("started") {
            Some(st) => format!("Running for {}", ago(since(now, st))),
            None => "Running".into(),
        },
        _ => "Ended".into(),
    }
}

/// One line under a session's name: who, and what it is doing.
pub fn session_subtitle(s: &Value, now: i64) -> String {
    format!("{} · {}", agent_or(s.get("agent"), "Started by hand"), session_doing(s, now))
}

/// (title, subtitle) for what a session's row shows when opened.
pub fn session_rows(s: &Value) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    let mut folder = home(s.get_str("dir"));
    if !folder.is_empty() {
        if s.get_t("worktree_of").is_some() {
            folder += &format!(" (worktree of {}, branch {})", home(s.get_str("worktree_of")), str_of(s.get("name")));
        }
        rows.push(("Folder".into(), folder));
    }
    if let Some(u) = s.get_t("usage") {
        let model = u.get_t("model").map(|m| format!(" · {}", str_of(Some(m)))).unwrap_or_default();
        rows.push(("Context".into(), format!("{} tokens now{}", tokens(u.get("context")), model)));
        let mut req = format!("{} requests", str_of(Some(u.get("requests").unwrap_or(&Value::Int(0)))));
        if let Some(sr) = u.get_t("subagent_requests") {
            req += &format!(", and {} by subagents", str_of(Some(sr)));
        }
        rows.push((
            "Tokens".into(),
            format!(
                "{} read ({} from the cache) · {} written · {}",
                tokens(u.get("read")),
                tokens(u.get("read_cached")),
                tokens(u.get("written")),
                req
            ),
        ));
    }
    rows
}

/// The Forget dialog's text. Only a Claude Code session resumes its
/// conversation on Start (`agent run` passes --resume), so only it loses that.
pub fn forget_body(s: &Value) -> String {
    let mut body = if s.get_str("agent") == Some("claude") {
        "Start can no longer bring its conversation back, and its undo snapshots are deleted.".to_string()
    } else {
        "Its undo snapshots are deleted.".to_string()
    };
    if s.get_t("worktree_of").is_some() {
        body += " Its worktree is removed if it has no uncommitted changes. The branch is kept.";
    }
    body
}

/// (heading, body) for what `agent sessions --forget --json` left behind,
/// or None when it all went.
pub fn forget_left(r: Option<&Value>) -> Option<(String, String)> {
    let r = r.filter(|r| r.as_dict().is_some())?;
    let name = r.get("name").map(|v| str_of(Some(v))).unwrap_or_default();
    let folder = home(r.get_str("dir"));
    let mut said = Vec::new();
    if r.get_str("worktree") == Some("kept") {
        said.push(format!(
            "Its worktree {folder} is still there: git won't remove a worktree with uncommitted changes. In a terminal, git worktree remove {} says why.",
            str_of(r.get("dir"))
        ));
    }
    if r.get_str("snapshots") == Some("left") {
        said.push(format!(
            "{folder} is gone, so its undo snapshots couldn't be deleted. If it was in a git repository, git for-each-ref refs/pulsar/undo/{name}/ there lists them."
        ));
    }
    if said.is_empty() {
        return None;
    }
    let heading = if r.get_str("worktree") == Some("kept") { "Worktree kept" } else { "Undo snapshots kept" };
    Some((heading.into(), format!("{name} is forgotten. {}", said.join(" "))))
}

/// The sort key Settings lists sessions by: waiting, running, the rest; then by name
pub fn session_order(s: &Value) -> (u8, String) {
    let k = match s.get_str("state") {
        Some("waiting") => 0,
        Some("running") => 1,
        _ => 2,
    };
    (k, s.get_str("name").unwrap_or("").to_string())
}

/// what `pulsar agent run --tmux` takes as a session name
pub static NAME_OK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[A-Za-z0-9_][A-Za-z0-9_-]*$").unwrap());

/// A session name from a folder's name, not one in `taken`: "my app" in
/// ~/code becomes my-app, then my-app-2.
pub fn session_name_for(folder: Option<&str>, taken: &HashSet<String>) -> String {
    static NOT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[^A-Za-z0-9_-]+").unwrap());
    let norm = py::normpath(folder.unwrap_or(""));
    let b = NOT.replace_all(py::basename(&norm), "-").to_string();
    let b = b.trim_matches('-');
    let base = if b.trim_start_matches('-').is_empty() { "session".to_string() } else { b.trim_start_matches('-').to_string() };
    let mut name = base.clone();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// Runs a command for at most `secs`, its output as text; None when it
/// couldn't run or ran out of time (subprocess.run with a timeout).
fn run_for(argv: &[&str], secs: u64) -> Option<(bool, String)> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(argv[0]).args(&argv[1..]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    let mut err = child.stderr.take()?;
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let b = reader.join().ok()?;
                return Some((st.success(), String::from_utf8(b).ok()?));
            }
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Names a new session there mustn't take: the repository's branches and
/// its .worktrees/ folders. `agent run --worktree` reuses a branch or a
/// worktree of the session's name, so a forgotten session's (or your own
/// branch called the same) would start the agent on old work.
pub fn repo_names(folder: &str) -> HashSet<String> {
    // host-git: reads a path and the branch names, runs nothing
    let common = match run_for(&["git", "-C", folder, "rev-parse", "--path-format=absolute", "--git-common-dir"], 5) {
        Some((true, out)) => out,
        _ => return HashSet::new(),
    };
    let heads = match run_for(&["git", "-C", folder, "for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"], 5) {
        Some(h) => h,
        None => return HashSet::new(),
    };
    let mut names: HashSet<String> =
        if heads.0 { py::split(&heads.1).into_iter().map(String::from).collect() } else { HashSet::new() };
    let wt = format!("{}/.worktrees", py::dirname(py::strip(&common)));
    let wt = if py::dirname(py::strip(&common)).is_empty() { ".worktrees".to_string() } else { wt };
    if let Ok(rd) = std::fs::read_dir(&wt) {
        for e in rd.flatten() {
            names.insert(e.file_name().to_string_lossy().into_owned());
        }
    }
    names
}

/// What starts a new session: `pulsar agent run` with --tmux and --new.
/// sandbox: Some(true), Some(false), or None for this project's setting. A
/// title is what the app shows; a prompt is the agent's first message.
pub fn run_argv(agent: &str, name: &str, folder: &str, worktree: bool, sandbox: Option<bool>, title: Option<&str>, prompt: Option<&str>) -> Vec<String> {
    let mut argv = vec![pulsar(), "agent".into(), "run".into(), agent.into()];
    if let Some(sb) = sandbox {
        argv.push(if sb { "--sandbox" } else { "--no-sandbox" }.into());
    }
    argv.extend(["--tmux".into(), name.into(), "--new".into(), "--dir".into(), folder.into()]);
    if worktree {
        argv.push("--worktree".into());
    }
    if let Some(t) = title.filter(|t| !t.is_empty()) {
        argv.extend(["--title".into(), t.into()]);
    }
    if let Some(p) = prompt.filter(|p| !p.is_empty()) {
        argv.extend(["--prompt".into(), p.into()]);
    }
    argv
}

// ------------------------------------------------- the Agents app's view --
/// A session name from the first words of a prompt: "Fix the flaky login
/// test!" becomes fix-the-flaky-login; never one in `taken`; "" if the text
/// has no letters or digits.
pub fn slug_name(text: &str, taken: &HashSet<String>, words: usize) -> String {
    static WORD: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[A-Za-z0-9]+").unwrap());
    let parts: Vec<&str> = WORD.find_iter(text).take(words).map(|m| m.as_str()).collect();
    let joined = parts.join("-").to_lowercase();
    let base = py::head(&joined, 32).trim_matches('-').to_string();
    if base.is_empty() {
        return String::new();
    }
    let mut name = base.clone();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// What the sidebar calls a session started with this prompt: its first
/// line, cut at a word to fit.
pub fn title_from_prompt(text: &str, limit: usize) -> String {
    let first = if py::strip(text).is_empty() {
        String::new()
    } else {
        py::strip(py::splitlines(py::strip(text)).first().copied().unwrap_or("")).to_string()
    };
    let line = py::squeeze(&first);
    if py::len(&line) <= limit {
        return line;
    }
    let lim = py::head(&line, limit);
    let cut = if lim.contains(' ') { lim.rsplit_once(' ').unwrap().0 } else { lim };
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

pub fn session_title(s: &Value) -> String {
    for k in ["title", "real_name"] {
        if let Some(v) = s.get_t(k) {
            return str_of(Some(v));
        }
    }
    s.get("name").map(|v| str_of(Some(v))).unwrap_or_default()
}

/// The local calendar day of a Unix time: (year, day of the year)
fn local_day(ts: i64) -> Option<(i32, i32)> {
    py::localtime(ts).map(|t| (t.tm_year, t.tm_yday))
}

/// Days from one local date to another (both from localtime)
fn days_between(a: i64, b: i64) -> Option<i64> {
    let ta = py::localtime(a)?;
    let tb = py::localtime(b)?;
    // proleptic day numbers of the two calendar dates
    fn ord(t: &libc::tm) -> i64 {
        let y = t.tm_year as i64 + 1900 - 1;
        y * 365 + y / 4 - y / 100 + y / 400 + t.tm_yday as i64
    }
    Some(ord(&tb) - ord(&ta))
}

/// How long ago, the way the sidebar says it: "just now", "5 min ago",
/// "3 h ago", "yesterday", "Nov 3".
pub fn when(ts: Option<&Value>, now: i64) -> Option<String> {
    let ts = int_of(ts?)?;
    let d = (now - ts).max(0);
    if d < 60 {
        return Some("just now".into());
    }
    if d < 3600 {
        return Some(format!("{} min ago", d / 60));
    }
    if local_day(ts)? == local_day(now)? {
        return Some(format!("{} h ago", d / 3600));
    }
    if days_between(ts, now)? == 1 {
        return Some("yesterday".into());
    }
    let t = py::localtime(ts)?;
    Some(format!("{} {}", py::strftime("%b", &t), t.tm_mday))
}

/// When `agent sessions --tidy` deletes an archived session: "deleted in
/// 6 days", "deleted tomorrow", "deleted today"; nothing when it never is.
pub fn deleted_in(archived: &Value, now: i64, days: i64) -> String {
    if days == 0 {
        return String::new();
    }
    let left = days - ((now - int_of(archived).unwrap_or(0)).max(0)).div_euclid(86400);
    if left <= 0 {
        return "deleted today".into();
    }
    if left == 1 {
        "deleted tomorrow".into()
    } else {
        format!("deleted in {left} days")
    }
}

/// The line under a session's title, and the messages staged for it
/// (agent send), which reach the agent only when you put them in. short:
/// the sidebar's, where the row has little room.
pub fn session_status(s: &Value, now: i64, short: bool) -> String {
    let mut line = session_state(s, now);
    if let Some(Value::Int(k)) = s.get_t("staged") {
        if *k > 0 && s.get_str("state") != Some("offline") {
            line += &format!(" · {k} message{}", if *k != 1 { "s" } else { "" });
            if !short {
                line += " for you to pass on";
            }
        }
    }
    line
}

fn session_state(s: &Value, now: i64) -> String {
    let machine = str_of(s.get("machine"));
    match s.get_str("state") {
        Some("offline") => match s.get_str("offline") {
            Some("refused") => format!("{machine} didn't get your SSH key"),
            Some("full") => format!("The connection to {machine} is full"),
            Some("closed") => format!("Not connected to {machine}"),
            Some("checking") => format!("Checking {machine}…"),
            _ => {
                let w = when(s.get("seen_at"), now);
                format!("{machine} isn't answering{}", w.map(|w| format!(" · seen {w}")).unwrap_or_default())
            }
        },
        Some("waiting") => {
            let word = if s.get_str("waiting_for") == Some("Notification") { "Needs you" } else { "Your turn" };
            match when(s.get("last_active"), now) {
                Some(w) if w != "just now" => format!("{word} · {w}"),
                _ => word.into(),
            }
        }
        Some("running") => match s.get_t("started") {
            Some(st) => format!("Working · {}", ago(since(now, st))),
            None => "Working".into(),
        },
        _ => match when(s.get("last_active"), now) {
            Some(w) => format!("Stopped · {w}"),
            None => "Stopped".into(),
        },
    }
}

/// The project a session belongs to: its repository, else its folder; on
/// another machine, "<machine>:<path>", so it's grouped apart from the
/// same path here.
pub fn session_project(s: &Value) -> String {
    let p = ["project", "worktree_of", "dir"].iter().find_map(|k| s.get_t(k)).map(|v| str_of(Some(v))).unwrap_or_default();
    match s.get_t("machine") {
        Some(m) if !p.is_empty() => format!("{}:{p}", str_of(Some(m))),
        _ => p,
    }
}

/// (machine, path) for a session_project value
pub fn split_project(project: &str) -> (Option<&str>, &str) {
    if !project.is_empty() && !project.starts_with('/') {
        if let Some((m, path)) = project.split_once(':') {
            return (Some(m), path);
        }
    }
    (None, project)
}

/// items in the saved order (a list of keys); the ones it doesn't name go
/// first, in the order they came (new ones: newest first).
pub fn ordered<T, F: Fn(&T) -> String>(items: Vec<T>, saved: Option<&Value>, key: F) -> Vec<T> {
    let mut pos: HashMap<String, usize> = HashMap::new();
    if let Some(Value::List(l)) = saved {
        for (i, k) in l.iter().enumerate() {
            if let Value::Str(k) = k {
                pos.insert(k.clone(), i);
            }
        }
    }
    let (mut named, mut rest): (Vec<T>, Vec<T>) = (Vec::new(), Vec::new());
    for x in items {
        if pos.contains_key(&key(&x)) {
            named.push(x)
        } else {
            rest.push(x)
        }
    }
    named.sort_by_key(|x| pos[&key(x)]);
    rest.extend(named);
    rest
}

/// keys with key moved: step places (-1 up, 1 down, kept in bounds), or to
/// just before or after another key; unchanged when it can't move.
pub fn moved(keys: &[String], key: &str, step: Option<i64>, before: Option<&str>, after: Option<&str>) -> Vec<String> {
    let Some(at) = keys.iter().position(|k| k == key) else {
        return keys.to_vec();
    };
    let rest: Vec<String> = keys.iter().filter(|k| *k != key).cloned().collect();
    let i = if let Some(step) = step {
        (at as i64 + step).clamp(0, rest.len() as i64) as usize
    } else if let Some(b) = before.filter(|b| rest.iter().any(|k| k == b)) {
        rest.iter().position(|k| k == b).unwrap()
    } else if let Some(a) = after.filter(|a| rest.iter().any(|k| k == a)) {
        rest.iter().position(|k| k == a).unwrap() + 1
    } else {
        return keys.to_vec();
    };
    let mut out = rest[..i].to_vec();
    out.push(key.to_string());
    out.extend_from_slice(&rest[i..]);
    out
}

/// A row of the sidebar, for order_from_rows
#[derive(Clone, Debug, PartialEq)]
pub enum RowDesc {
    Project(String),
    Session(String, String),
    Gap,
}

/// The order a drop makes, read off the list as it stands: the gap holds
/// what is dragged (still in the list, hidden). For a session, its group's
/// sessions; for a group, the groups.
pub fn order_from_rows(rows: &[RowDesc], kind: &str, key: &str) -> Vec<String> {
    if kind == "session" {
        let p = rows.iter().find_map(|r| match r {
            RowDesc::Session(n, p) if n == key => Some(p.clone()),
            _ => None,
        });
        return rows
            .iter()
            .filter_map(|r| match r {
                RowDesc::Gap => Some(key.to_string()),
                RowDesc::Session(n, q) if Some(q) == p.as_ref() && n != key => Some(n.clone()),
                _ => None,
            })
            .collect();
    }
    rows.iter()
        .filter_map(|r| match r {
            RowDesc::Gap => Some(key.to_string()),
            RowDesc::Project(p) if p != key => Some(p.clone()),
            _ => None,
        })
        .collect()
}

fn began(s: &Value) -> f64 {
    // a live session's tmux start; a stopped one's record, last written when it ran
    ["started", "last_active"].iter().find_map(|k| s.get_t(k)).and_then(Value::as_f64).unwrap_or(0.0)
}

/// [(project, [sessions])] for the sidebar: archived ones left out; in
/// each, the newest started first; the project with the newest session
/// first. Only a start (or a Continue) moves a row: a session's state and
/// activity change every turn, and a list sorted by them jumps under the
/// pointer. An order the user set ({"projects": [...], "sessions":
/// {project: [...]}}) comes before that; what it doesn't name goes at the top.
pub fn project_groups<'a>(sessions: impl IntoIterator<Item = &'a Value>, order: Option<&Value>) -> Vec<(String, Vec<&'a Value>)> {
    let mut groups: Vec<(String, Vec<&Value>)> = Vec::new();
    for s in sessions {
        if s.get_t("archived").is_some() {
            continue;
        }
        let p = session_project(s);
        match groups.iter_mut().find(|(q, _)| *q == p) {
            Some((_, v)) => v.push(s),
            None => groups.push((p, vec![s])),
        }
    }
    for (_, ss) in groups.iter_mut() {
        ss.sort_by(|a, b| {
            (-began(a)).partial_cmp(&-began(b)).unwrap_or(std::cmp::Ordering::Equal).then_with(|| {
                a.get_str("name").unwrap_or("").cmp(b.get_str("name").unwrap_or(""))
            })
        });
    }
    let newest = |g: &(String, Vec<&Value>)| g.1.iter().map(|s| began(s)).fold(f64::MIN, f64::max);
    groups.sort_by(|a, b| (-newest(a)).partial_cmp(&-newest(b)).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
    if let Some(Value::Dict(order)) = order {
        let by = order.get("sessions").filter(|v| v.as_dict().is_some());
        let groups = ordered(groups, order.get("projects"), |g| g.0.clone());
        return groups
            .into_iter()
            .map(|(p, ss)| {
                let saved = by.and_then(|b| b.get(&p));
                let ss = ordered(ss, saved, |s| s.get_str("name").unwrap_or("").to_string());
                (p, ss)
            })
            .collect();
    }
    groups
}

/// A project's heading: its folder's name, with the parent's when two
/// projects share a name, and the machine's for one on another machine.
pub fn project_label(project: &str, projects: &[String]) -> String {
    let (machine, path) = split_project(project);
    if let Some(m) = machine {
        let here: Vec<String> =
            projects.iter().filter(|p| split_project(p).0 == Some(m)).map(|p| split_project(p).1.to_string()).collect();
        return format!("{} · {m}", project_label(path, &here));
    }
    let base_of = |p: &str| py::basename(p.trim_end_matches('/')).to_string();
    let b = base_of(project);
    let base = if !b.is_empty() {
        b
    } else if !project.is_empty() {
        project.to_string()
    } else {
        "No folder".into()
    };
    // only this machine's projects can clash: another machine's say whose they are
    let same = projects.iter().filter(|p| split_project(p).0.is_none() && base_of(p) == base_of(project)).count();
    if same > 1 {
        let parent = py::basename(py::dirname(project.trim_end_matches('/')));
        if !parent.is_empty() {
            return format!("{base} ({parent})");
        }
    }
    base
}

/// Sessions that stopped or started waiting since the last look, other
/// than the one on screen: their dot lights until opened.
pub fn newly_unseen(before: &Dict, after: &Dict, looking_at: Option<&str>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (name, s) in after.iter() {
        let Some(old) = before.get(name) else { continue };
        // nothing known before (new, or its machine wasn't answering): not news
        if Some(name) == looking_at || old.get_str("state") == Some("offline") {
            continue;
        }
        let st = s.get("state");
        if st != old.get("state") && matches!(s.get_str("state"), Some("waiting" | "ended")) {
            out.insert(name.to_string());
        }
    }
    out
}

/// The banner while a stopped session comes back; it names the
/// conversation only when it may not be the one the session had.
pub fn resume_note(s: &Value) -> &'static str {
    let agent = s.get_str("agent");
    if matches!(agent, Some("codex" | "agy"))
        && s.get_t("worktree_of").is_none()
        && !(agent == Some("agy") && s.get_t("conversation").is_some())
    {
        return "Resuming this folder's latest conversation";
    }
    if truthy(s.get("agent")) {
        "Resuming"
    } else {
        "Starting"
    }
}

/// The heading where a stopped session's terminal was.
pub fn stopped_title(s: &Value, now: i64) -> String {
    match when(s.get("last_active"), now) {
        Some(w) if w != "just now" => format!("Stopped {w}"),
        _ => "Stopped".into(),
    }
}

/// Under it: what Continue picks up, and what waits for you there.
pub fn stopped_text(s: &Value) -> String {
    let mut lines = Vec::new();
    if resume_note(s) == "Resuming this folder's latest conversation" {
        lines.push("Continue starts the agent on this folder's latest conversation, which may be another session's.".to_string());
    } else if truthy(s.get("agent")) {
        lines.push("Continue starts the agent again where it left off.".into());
    }
    if let Some(Value::Int(k)) = s.get_t("staged") {
        if *k > 0 {
            lines.push(format!(
                "{k} message{} from other sessions wait{} for you in the Inbox.",
                if *k != 1 { "s" } else { "" },
                if *k == 1 { "s" } else { "" }
            ));
        }
    }
    lines.push("What it changed is in Changes, and History can take the files back (Ctrl+Shift+D).".into());
    lines.join("\n")
}

/// (path, line) for line `index` (0-based) of a unified diff: the file it
/// is in and its line number on the new side (the old side for a removed
/// line), or None for a header line.
pub fn diff_line_ref(diff: &str, index: i64) -> Option<(String, i64)> {
    static GIT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^diff --git a/(.*) b/(.*)$").unwrap());
    static HUNK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^@@ -(\d+)(?:,\d+)? \+(\d+)").unwrap());
    let lines: Vec<&str> = diff.split('\n').collect();
    if index < 0 || index as usize >= lines.len() {
        return None;
    }
    let index = index as usize;
    let (mut path, mut new, mut old): (Option<String>, Option<i64>, Option<i64>) = (None, None, None);
    for (i, ln) in lines[..=index].iter().enumerate() {
        let at = i == index;
        if ln.starts_with("diff --git ") {
            path = None;
            new = None;
            old = None;
            if let Some(c) = GIT.captures(ln) {
                path = Some(c[2].to_string());
            }
            if at {
                return None;
            }
        } else if let Some(rest) = ln.strip_prefix("+++ ") {
            if rest != "/dev/null" {
                path = Some(ln.strip_prefix("+++ b/").unwrap_or(rest).to_string());
            }
            if at {
                return None;
            }
        } else if let Some(rest) = ln.strip_prefix("--- ") {
            if path.as_deref().unwrap_or("").is_empty() && rest != "/dev/null" {
                path = Some(ln.strip_prefix("--- a/").unwrap_or(rest).to_string());
            }
            if at {
                return None;
            }
        } else if ln.starts_with("@@") {
            if let Some(c) = HUNK.captures(ln) {
                old = c[1].parse().ok();
                new = c[2].parse().ok();
            }
            if at {
                return match (&path, new) {
                    (Some(p), Some(n)) if !p.is_empty() => Some((p.clone(), n)),
                    _ => None,
                };
            }
        } else if new.is_none() {
            if at {
                return None;
            }
        } else if ln.starts_with('+') {
            if at {
                return Some((path.clone().unwrap_or_default(), new.unwrap()));
            }
            new = new.map(|n| n + 1);
        } else if ln.starts_with('-') {
            if at {
                return Some((path.clone().unwrap_or_default(), old.unwrap_or(0)));
            }
            old = old.map(|n| n + 1);
        } else if ln.starts_with('\\') {
            if at {
                return None;
            }
        } else {
            if at {
                return Some((path.clone().unwrap_or_default(), new.unwrap()));
            }
            new = new.map(|n| n + 1);
            old = old.map(|n| n + 1);
        }
    }
    None
}

/// A comment on a diff line as the agent reads it: path:line: text, and a
/// space to go on typing after.
pub fn comment_line(path: &str, line: i64, text: &str) -> String {
    format!("{path}:{line}: {} ", py::squeeze(text))
}

// ------------------------------------------------------------- meters ----
// How full a session's context is, and the plan's limits where the agent
// writes them down. Read from each agent's own files, never from its
// status line:
//   Claude Code: the transcript's last request (pulsar agent sessions
//     --json, usage.context), against its model's window.
//   Codex: the session's rollout log, whose token_count events carry the
//     context, the model's window and both rate-limit windows.
//   Antigravity CLI and opencode: their SQLite databases (not read here:
//     the toolchain has no SQLite crate).
pub static SANDBOX_HOMES: LazyLock<PathBuf> = LazyLock::new(|| match std::env::var("PULSAR_SANDBOX_HOMES") {
    Ok(p) if !p.is_empty() => PathBuf::from(p),
    _ => {
        let data = match std::env::var("XDG_DATA_HOME") {
            Ok(d) if !d.is_empty() => d,
            _ => py::expanduser("~/.local/share"),
        };
        Path::new(&data).join("pulsar").join("sandbox")
    }
});

/// A meter's last reading of a file, kept while the file stays as it was
type Stamp = (i128, u64);
thread_local! {
    static METER_CACHE: RefCell<HashMap<String, (Stamp, Option<Value>)>> = RefCell::new(HashMap::new());
    static CODEX_LISTS: RefCell<HashMap<PathBuf, (std::time::Instant, Vec<PathBuf>)>> = RefCell::new(HashMap::new());
}

/// Where a session's agent keeps its files: the sandbox's home first for a
/// sandboxed session, then the real one.
pub fn agent_homes(s: &Value) -> Vec<PathBuf> {
    let real = PathBuf::from(py::home_dir());
    let b = SANDBOX_HOMES.join(s.get_str("agent").unwrap_or(""));
    // Path's join of "" leaves a trailing slash; Python's / "" doesn't
    let b = if s.get_str("agent").unwrap_or("").is_empty() { SANDBOX_HOMES.clone() } else { b };
    if s.get_str("sandbox") == Some("on") {
        vec![b, real]
    } else {
        vec![real, b]
    }
}

/// Claude's window for a model id: 1M for the 5 family (Anthropic's
/// default for them), 1M for a [1m] model, else 200K.
pub fn context_window(model: Option<&str>) -> Option<i64> {
    static FIVE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(opus|sonnet|haiku)-5|fable-5").unwrap());
    let m = model.unwrap_or("").to_lowercase();
    if m.contains("[1m]") || FIVE.is_match(&m) {
        return Some(1_000_000);
    }
    if m.starts_with("claude") {
        Some(200_000)
    } else {
        None
    }
}

fn varint(b: &[u8], mut i: usize) -> Option<(u64, usize)> {
    let (mut v, mut s) = (0u64, 0u32);
    loop {
        let c = *b.get(i)?;
        i += 1;
        if s < 64 {
            v |= ((c & 0x7f) as u64) << s;
        }
        s += 7;
        if c < 0x80 {
            return Some((v, i));
        }
    }
}

/// A protobuf field's value: an int (varint) or bytes (the rest)
#[derive(Clone, Debug, PartialEq)]
pub enum Pb {
    Int(u64),
    Bytes(Vec<u8>),
}

/// A protobuf message's fields, in order; None where Python raised
/// (a wire type it doesn't read, or the message cut short).
pub fn pb_fields(b: &[u8]) -> Option<Vec<(u64, Pb)>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let (key, j) = varint(b, i)?;
        i = j;
        let (f, w) = (key >> 3, key & 7);
        let v = match w {
            0 => {
                let (v, j) = varint(b, i)?;
                i = j;
                Pb::Int(v)
            }
            2 => {
                let (n, j) = varint(b, i)?;
                let end = (j + n as usize).min(b.len());
                i = j + n as usize;
                Pb::Bytes(b[j..end].to_vec())
            }
            1 => {
                let v = b[i.min(b.len())..(i + 8).min(b.len())].to_vec();
                i += 8;
                Pb::Bytes(v)
            }
            5 => {
                let v = b[i.min(b.len())..(i + 4).min(b.len())].to_vec();
                i += 4;
                Pb::Bytes(v)
            }
            _ => return None,
        };
        out.push((f, v));
    }
    Some(out)
}

/// The bytes at a path of field numbers, each the first of its number
pub fn pb_get(b: &[u8], path: &[u64]) -> Option<Pb> {
    let mut cur = Pb::Bytes(b.to_vec());
    for p in path {
        let Pb::Bytes(bytes) = &cur else { return None };
        let hit = pb_fields(bytes)?.into_iter().find(|(f, _)| f == p)?;
        cur = hit.1;
    }
    Some(cur)
}

fn cached(key: &str, path: &Path, read: impl FnOnce(&Path) -> Option<Value>) -> Option<Value> {
    use std::os::unix::fs::MetadataExt;
    let st = std::fs::metadata(path).ok()?;
    let stamp: Stamp = (st.mtime() as i128 * 1_000_000_000 + st.mtime_nsec() as i128, st.size());
    if let Some(v) = METER_CACHE.with(|c| c.borrow().get(key).filter(|h| h.0 == stamp).map(|h| h.1.clone())) {
        return v;
    }
    // an agent's file format is not ours to trust: anything off reads as nothing
    let val = read(path);
    METER_CACHE.with(|c| c.borrow_mut().insert(key.to_string(), (stamp, val.clone())));
    val
}

/// Whether p is a plain file (not a link, a FIFO or a device). An agent's
/// files in a sandbox's home are the agent's to make: a FIFO there, opened
/// on the app's main loop, hung the window for good.
pub fn regular(p: &Path) -> bool {
    safe_fs::regular(p)
}

/// p with a suffix on its name, as f"{p}-wal"
fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut o = p.as_os_str().to_owned();
    o.push(suffix);
    PathBuf::from(o)
}

/// An agent's SQLite database, opened read-only, never anything but a
/// plain file (the database or its -wal and -shm: a FIFO there would hang
/// the open), waiting at most 0.5 s on a lock; a query that runs on (a view
/// that recurses without end) is stopped after a second. Err: why not.
pub fn sqlite_ro(path: &Path) -> Result<rusqlite::Connection, String> {
    use std::os::unix::ffi::OsStrExt;
    for side in [path.to_path_buf(), with_suffix(path, "-wal"), with_suffix(path, "-shm")] {
        let side = Path::new(&side);
        if std::fs::symlink_metadata(side).is_ok() && !regular(side) {
            return Err(format!("{} is not a plain file", side.display()));
        }
    }
    // the path as the original's URI had it, unquoted: file:<path>?mode=ro
    let uri = std::ffi::OsStr::from_bytes(&[b"file:", path.as_os_str().as_bytes(), b"?mode=ro"].concat()).to_owned();
    use rusqlite::OpenFlags as F;
    let mut c = rusqlite::Connection::open_with_flags(
        Path::new(&uri),
        F::SQLITE_OPEN_READ_WRITE | F::SQLITE_OPEN_CREATE | F::SQLITE_OPEN_URI | F::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())?;
    c.busy_timeout(std::time::Duration::from_millis(500)).map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    c.progress_handler(10000, Some(move || std::time::Instant::now() > deadline)).map_err(|e| e.to_string())?;
    Ok(c)
}

/// Antigravity CLI's context lives in its conversation database:
/// gen_metadata's newest row, its ContextWindowMetadata (protobuf, fields
/// 1, 9, 10): field 1 the tokens in context, 4 the window.
pub fn agy_meter(s: &Value) -> Option<Value> {
    let conv = s.get("conversation").filter(|c| c.truthy())?;
    for h in agent_homes(s) {
        let db = h.join(".gemini").join("antigravity-cli").join("conversations").join(format!("{}.db", str_of(Some(conv))));
        let wal = with_suffix(&db, "-wal");
        let stamp_path = if wal.exists() { wal } else { db.clone() };
        let read = |_p: &Path| -> Option<Value> {
            let c = sqlite_ro(&db).ok()?;
            let row: Option<rusqlite::types::Value> = {
                let mut st = c.prepare("select data from gen_metadata order by idx desc limit 1").ok()?;
                let mut rows = st.query([]).ok()?;
                match rows.next().ok()? {
                    Some(r) => Some(r.get::<_, rusqlite::types::Value>(0).ok()?),
                    None => None,
                }
            };
            // pb_get reads bytes; anything else in the column raised there
            let blob = match row? {
                rusqlite::types::Value::Blob(b) => b,
                _ => return None,
            };
            let Pb::Bytes(cw) = pb_get(&blob, &[1, 9, 10])? else { return None };
            let mut vals: HashMap<u64, u64> = HashMap::new();
            for (f, v) in pb_fields(&cw)? {
                if let Pb::Int(n) = v {
                    vals.insert(f, n);
                }
            }
            let window = *vals.get(&4).filter(|w| **w != 0)?;
            let num = |n: u64| i64::try_from(n).map(Value::Int).unwrap_or(Value::Float(n as f64));
            Some(dict! {
                "context" => num(vals.get(&1).copied().unwrap_or(0)),
                "window" => num(window),
                "limits" => Value::List(vec![]),
            })
        };
        if db.exists() {
            return cached(&format!("agy\0{}", db.display()), &stamp_path, read);
        }
    }
    None
}

/// The label of a rate-limit window of `minutes`
pub fn window_label(minutes: Option<&Value>) -> String {
    let m = minutes.and_then(Value::as_f64);
    let is_float = matches!(minutes, Some(Value::Float(_)));
    if m == Some(10080.0) {
        return "Weekly".into();
    }
    if let Some(m) = m.filter(|m| *m != 0.0 && m % 1440.0 == 0.0) {
        let d = (m / 1440.0).floor();
        return if is_float { format!("{}-day", json::float_repr(d)) } else { format!("{}-day", d as i64) };
    }
    format!("{}-hour", py::round(m.unwrap_or(0.0) / 60.0))
}

/// A Codex rollout's token_count event as a meter; Ok(None) when the line
/// is none, Err where the original raised (and the whole read gave up).
pub fn codex_token_count(line: &str) -> Result<Option<Value>, ()> {
    let Some(ev) = json::loads(line) else { return Ok(None) };
    if ev.as_dict().is_none() {
        return Err(());
    }
    let p = match ev.get_t("payload") {
        Some(p) => p.clone(),
        None => Value::Dict(Dict::new()),
    };
    if p.as_dict().is_none() {
        return Err(());
    }
    if p.get_str("type") != Some("token_count") {
        return Ok(None);
    }
    let info = p.get_t("info").cloned().unwrap_or(Value::Dict(Dict::new()));
    if info.as_dict().is_none() {
        return Err(());
    }
    let ltu = info.get_t("last_token_usage").cloned().unwrap_or(Value::Dict(Dict::new()));
    if ltu.as_dict().is_none() {
        return Err(());
    }
    let last = ltu.get("total_tokens").cloned().unwrap_or(Value::Null);
    let rl = p.get_t("rate_limits").cloned().unwrap_or(Value::Dict(Dict::new()));
    if rl.as_dict().is_none() {
        return Err(());
    }
    let mut limits = Vec::new();
    for w in ["primary", "secondary"] {
        if let Some(r @ Value::Dict(_)) = rl.get(w) {
            if r.get("used_percent").is_some_and(|v| !v.is_null()) {
                let pct = match r.get("used_percent").unwrap() {
                    Value::Str(s) => py::strip(s).parse::<f64>().map_err(|_| ())?,
                    v => v.as_f64().ok_or(())?,
                };
                limits.push(dict! {
                    "label" => window_label(r.get("window_minutes")),
                    "percent" => pct,
                    "resets_at" => r.get("resets_at"),
                });
            }
        }
    }
    if last.is_null() && limits.is_empty() {
        return Ok(None);
    }
    Ok(Some(dict! {
        "context" => last,
        "window" => info.get("model_context_window"),
        "limits" => Value::List(limits),
    }))
}

/// A Codex rollout's turn_context as {"approval", "sandbox"}, or None.
pub fn codex_mode(line: &str) -> Result<Option<Value>, ()> {
    let Some(ev) = json::loads(line) else { return Ok(None) };
    if ev.as_dict().is_none() {
        return Err(());
    }
    if ev.get_str("type") != Some("turn_context") {
        return Ok(None);
    }
    let p = ev.get_t("payload").cloned().unwrap_or(Value::Dict(Dict::new()));
    if p.as_dict().is_none() {
        return Err(());
    }
    let sb = match p.get("sandbox_policy") {
        Some(d @ Value::Dict(_)) => d.get("type").cloned().unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    let a = p.get("approval_policy").cloned().unwrap_or(Value::Null);
    if a.as_str().is_none() && sb.as_str().is_none() {
        return Ok(None);
    }
    Ok(Some(dict! {
        "approval" => if a.as_str().is_some() { a } else { Value::Null },
        "sandbox" => if sb.as_str().is_some() { sb } else { Value::Null },
    }))
}

/// an agent's permission mode in a few words, and whether it acts without
/// asking: (label, never asks)
pub const CLAUDE_MODES: [(&str, &str, bool); 6] = [
    ("default", "Asks first", false),
    ("acceptEdits", "Edits without asking", false),
    ("plan", "Plan only", false),
    ("auto", "Auto", false),
    ("bypassPermissions", "Never asks", true),
    ("dontAsk", "Never asks", true),
];
pub const CODEX_APPROVALS: [(&str, &str); 4] =
    [("untrusted", "Asks first"), ("on-request", "Asks if needed"), ("on-failure", "Asks on failure"), ("never", "Never asks")];
pub const CODEX_SANDBOXES: [(&str, &str); 3] =
    [("read-only", "read-only"), ("workspace-write", "project only"), ("danger-full-access", "full access")];

/// (label, warn, tooltip) for a session's permission mode, or None.
pub fn mode_label(agent: Option<&str>, mode: Option<&Value>) -> Option<(String, bool, String)> {
    if agent == Some("claude") {
        if let Some(Value::Str(m)) = mode {
            if !m.is_empty() {
                let (label, warn) =
                    CLAUDE_MODES.iter().find(|(k, _, _)| k == m).map(|(_, l, w)| (l.to_string(), *w)).unwrap_or((m.clone(), false));
                return Some((label, warn, format!("Claude Code's permission mode: {m}")));
            }
        }
    }
    if agent == Some("codex") {
        if let Some(Value::Dict(d)) = mode {
            let a = d.get("approval").and_then(Value::as_str);
            let sb = d.get("sandbox").and_then(Value::as_str);
            let look = |t: &[(&str, &'static str)], k: Option<&str>| -> Option<String> {
                let k = k?;
                Some(t.iter().find(|(x, _)| *x == k).map(|(_, v)| v.to_string()).unwrap_or(k.to_string()))
            };
            let words: Vec<String> =
                [look(&CODEX_APPROVALS, a), look(&CODEX_SANDBOXES, sb)].into_iter().flatten().filter(|w| !w.is_empty()).collect();
            if words.is_empty() {
                return None;
            }
            return Some((
                words.join(" · "),
                a == Some("never") || sb == Some("danger-full-access"),
                format!("Codex CLI: approvals {}, sandbox {}", a.unwrap_or("unknown"), sb.unwrap_or("unknown")),
            ));
        }
    }
    None
}

fn mtime(p: &Path) -> f64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).map(|m| m.mtime() as f64 + m.mtime_nsec() as f64 / 1e9).unwrap_or(0.0)
}

/// Codex's rollouts, newest first, per sessions folder: listed again at most
/// every CODEX_RESCAN_S, not on every poll (the folder keeps every day's)
pub const CODEX_RESCAN_S: u64 = 30;

// a glob level: the names in a folder (not hidden), in the folder's order
fn names_in(d: &Path) -> Vec<PathBuf> {
    match std::fs::read_dir(d) {
        Ok(rd) => rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).collect(),
        Err(_) => Vec::new(),
    }
}

fn codex_rollouts(root: &Path) -> Vec<PathBuf> {
    let now = std::time::Instant::now();
    if let Some(hit) = CODEX_LISTS.with(|c| {
        c.borrow().get(root).filter(|h| now.duration_since(h.0).as_secs() < CODEX_RESCAN_S).map(|h| h.1.clone())
    }) {
        return hit;
    }
    // root.glob("*/*/*/rollout-*.jsonl")
    let mut files = Vec::new();
    for a in names_in(root).into_iter().filter(|p| p.is_dir()) {
        for b in names_in(&a).into_iter().filter(|p| p.is_dir()) {
            for c in names_in(&b).into_iter().filter(|p| p.is_dir()) {
                for f in names_in(&c) {
                    let n = f.file_name().unwrap().to_string_lossy().into_owned();
                    if n.starts_with("rollout-") && n.ends_with(".jsonl") && n.len() >= "rollout-.jsonl".len() {
                        files.push(f);
                    }
                }
            }
        }
    }
    let mut keyed: Vec<(f64, PathBuf)> = files.into_iter().map(|f| (mtime(&f), f)).collect();
    // sorted(..., reverse=True) keeps equal ones in their order
    keyed.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let files: Vec<PathBuf> = keyed.into_iter().take(40).map(|x| x.1).collect();
    CODEX_LISTS.with(|c| c.borrow_mut().insert(root.to_path_buf(), (now, files.clone())));
    files
}

pub fn codex_meter(s: &Value) -> Option<Value> {
    let d = s.get_t("dir")?.clone();
    let mut files = Vec::new();
    for h in agent_homes(s) {
        let root = match std::env::var("CODEX_HOME") {
            Ok(c) if !c.is_empty() => PathBuf::from(c),
            _ => h.join(".codex"),
        };
        files.extend(codex_rollouts(&root.join("sessions")));
    }
    let mut keyed: Vec<(f64, PathBuf)> = files.into_iter().map(|f| (mtime(&f), f)).collect();
    keyed.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    for (_, f) in keyed.into_iter().take(40) {
        let meta = match safe_fs::open_regular(&f) {
            Ok(fh) => {
                let mut line = Vec::new();
                if std::io::BufReader::new(fh).read_until(b'\n', &mut line).is_err() {
                    continue;
                }
                let text = if line.is_empty() { "{}".to_string() } else { String::from_utf8_lossy(&line).into_owned() };
                match json::loads(&text) {
                    Some(m) => m,
                    None => continue,
                }
            }
            Err(_) => continue,
        };
        let cwd = meta.get_t("payload").and_then(|p| p.get("cwd")).cloned();
        if cwd.as_ref() != Some(&d) {
            continue;
        }
        let read = |p: &Path| -> Option<Value> {
            let mut fh = safe_fs::open_regular(p).ok()?;
            let end = fh.seek(SeekFrom::End(0)).ok()?;
            fh.seek(SeekFrom::Start(end.saturating_sub(262144))).ok()?;
            let mut b = Vec::new();
            fh.read_to_end(&mut b).ok()?;
            let text = String::from_utf8_lossy(&b).into_owned();
            // the last count, and the last turn's settings (written at its start)
            let (mut m, mut mode) = (None, None);
            for line in py::splitlines(&text).into_iter().rev() {
                if m.is_none() && line.contains("\"token_count\"") {
                    m = codex_token_count(line).ok()?;
                }
                if mode.is_none() && line.contains("\"turn_context\"") {
                    mode = codex_mode(line).ok()?;
                }
                if m.is_some() && mode.is_some() {
                    break;
                }
            }
            let mut m = m?;
            m.set("mode", mode.unwrap_or(Value::Null));
            Some(m)
        };
        return cached(&format!("codex\0{}", f.display()), &f, read);
    }
    None
}

/// a + b as Python's + on numbers (int, float, bool); None where it raised
fn py_add(a: &Value, b: &Value) -> Option<Value> {
    let int = |v: &Value| match v {
        Value::Int(i) => Some(*i),
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    };
    match (int(a), int(b)) {
        (Some(x), Some(y)) => Some(x.checked_add(y).map(Value::Int).unwrap_or(Value::Float(x as f64 + y as f64))),
        _ => match (a, b) {
            (Value::Float(_) | Value::Int(_) | Value::Bool(_), Value::Float(_) | Value::Int(_) | Value::Bool(_)) => {
                Some(Value::Float(a.as_f64()? + b.as_f64()?))
            }
            _ => None,
        },
    }
}

/// `x or 0`
fn or_zero(v: Option<&Value>) -> Value {
    match v {
        Some(x) if x.truthy() => x.clone(),
        _ => Value::Int(0),
    }
}

/// One of opencode's message rows (its data column, JSON) as a meter:
/// Ok(None) when it has no tokens, Err where the original raised (and the
/// whole read gave up).
pub fn opencode_message(data: &rusqlite::types::Value) -> Result<Option<Value>, ()> {
    use rusqlite::types::Value as Q;
    let text = match data {
        Q::Text(t) => t.clone(),
        // json.loads takes bytes too (UTF-8 here; it guessed UTF-16 and 32)
        Q::Blob(b) => String::from_utf8(b.clone()).map_err(|_| ())?,
        _ => return Err(()),
    };
    let m = json::loads(&text).ok_or(())?;
    let Some(t) = m.as_dict().and_then(|_| m.get("tokens")) else { return Ok(None) };
    if t.as_dict().is_none() || !(truthy(t.get("input")) || truthy(t.get("output"))) {
        return Ok(None);
    }
    let cache = match t.get("cache") {
        Some(c) if c.truthy() => c.clone(),
        _ => Value::Dict(Dict::new()),
    };
    if cache.as_dict().is_none() {
        return Err(());
    }
    let sum = py_add(&or_zero(t.get("input")), &or_zero(cache.get("read"))).ok_or(())?;
    let sum = py_add(&sum, &or_zero(cache.get("write"))).ok_or(())?;
    Ok(Some(dict! {
        "context" => sum,
        "window" => Value::Null,
        "limits" => Value::List(vec![]),
    }))
}

/// opencode's context lives in its SQLite database: the session's last
/// assistant message with tokens, input plus the cache read and written.
pub fn opencode_meter(s: &Value) -> Option<Value> {
    let sid = s.get("conversation").filter(|c| c.truthy())?.clone();
    for h in agent_homes(s) {
        let db = match std::env::var_os("OPENCODE_DB") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => h.join(".local").join("share").join("opencode").join("opencode.db"),
        };
        let read = |_p: &Path| -> Option<Value> {
            let c = sqlite_ro(&db).ok()?;
            let rows: Vec<rusqlite::types::Value> = {
                let mut st = c.prepare("pragma table_info(session_message)").ok()?;
                let cols: Vec<String> = st
                    .query_map([], |r| r.get::<_, rusqlite::types::Value>(1))
                    .ok()?
                    .filter_map(|r| match r {
                        Ok(rusqlite::types::Value::Text(t)) => Some(t),
                        _ => None,
                    })
                    .collect();
                // one of the two names opencode has used; never a name from
                // the file into the query text
                let scol = ["session_id", "sessionID"].into_iter().find(|x| cols.iter().any(|c| c == x))?;
                if !cols.iter().any(|c| c == "data") {
                    return None;
                }
                let sql = format!("select data from session_message where {scol} = ? order by rowid desc limit 20");
                let mut st = c.prepare(&sql).ok()?;
                let param: rusqlite::types::Value = match &sid {
                    Value::Str(x) => rusqlite::types::Value::Text(x.clone()),
                    Value::Int(i) => rusqlite::types::Value::Integer(*i),
                    Value::Bool(b) => rusqlite::types::Value::Integer(*b as i64),
                    Value::Float(f) => rusqlite::types::Value::Real(*f),
                    _ => return None, // a list or dict can't be bound: it raised
                };
                let r: Result<Vec<_>, _> = st.query_map([param], |r| r.get::<_, rusqlite::types::Value>(0)).ok()?.collect();
                r.ok()?
            };
            for data in &rows {
                if let Some(m) = opencode_message(data).ok()? {
                    return Some(m);
                }
            }
            None
        };
        if db.exists() {
            let wal = with_suffix(&db, "-wal");
            let stamp = if wal.exists() { wal } else { db.clone() };
            return cached(&format!("opencode\0{}\0{}", db.display(), json::repr(&sid)), &stamp, read);
        }
    }
    None
}

/// {context, window, percent, model, limits: [{label, percent, resets_at}]}
/// for a session, or None when its agent left nothing.
pub fn session_meter(s: &Value) -> Option<Value> {
    let m = match s.get_str("agent") {
        Some("claude") => {
            let u = s.get_t("usage").cloned().unwrap_or(Value::Dict(Dict::new()));
            if u.get_t("context").is_some() {
                Some(dict! {
                    "context" => u.get("context"),
                    "window" => context_window(u.get_str("model")).map(Value::Int).unwrap_or(Value::Null),
                    "limits" => Value::List(vec![]),
                    "model" => u.get("model"),
                    "mode" => u.get("mode"),
                })
            } else {
                None
            }
        }
        Some("codex") => codex_meter(s),
        Some("agy") => agy_meter(s),
        Some("opencode") => opencode_meter(s),
        _ => None,
    };
    let mut m = m?;
    m.get_t("context")?;
    let pct = match (m.get("context").and_then(Value::as_f64), m.get_t("window").and_then(Value::as_f64)) {
        (Some(c), Some(w)) => Value::Float((100.0 * c / w).min(100.0)),
        _ => Value::Null,
    };
    m.set("percent", pct);
    Some(m)
}

/// "resets in 2 h", "resets in 3 days".
pub fn resets_in(ts: Option<&Value>, now: i64) -> Option<String> {
    let d = int_of(ts?)? - now;
    Some(if d <= 0 { "resets now".into() } else { format!("resets in {}", ago(d)) })
}

// ---------------------------------------------------------- session icons --
// A session's icon is built from a short, fixed list of shapes, never drawn
// freely, so no name can make it into a letter, a sign, or anything
// suggestive: every pair below was looked at, and only these exist.
// Outlines: no triangle (a warning sign) or octagon (a stop sign).
// Insides: nothing long and round-ended, and no pair of dots.
pub const ICON_OUTLINES: [&str; 4] = ["circle", "squircle", "hexagon", "diamond"];
pub const ICON_INSIDES: [&str; 6] = ["dot", "ring", "half", "quarter", "orbit", "grid"];

/// a dot or a ring alone in a circle reads as a target or worse; only the
/// other insides go in a circle
pub fn icon_pairs() -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for o in ICON_OUTLINES {
        for i in ICON_INSIDES {
            if !(o == "circle" && (i == "dot" || i == "ring")) {
                out.push((o, i));
            }
        }
    }
    out
}

/// insides with a direction turn in quarters; orbit's moon sits at one of 8
pub fn icon_turns(inside: &str) -> u32 {
    match inside {
        "half" | "quarter" => 4,
        "orbit" => 8,
        _ => 1,
    }
}

/// (outline, inside, turn, hue, inner hue) of a session's icon
pub type Icon = (&'static str, &'static str, u32, u32, u32);

/// A session's icon, the same every time for the same name, from the
/// name's SHA-256. turn is the inside's direction, in steps (quarters,
/// eighths for orbit); hues are degrees, the inside's 60-150 from the
/// outline's so the two read apart.
pub fn session_icon(name: &str) -> Icon {
    use sha2::Digest;
    let h = sha2::Sha256::digest(name.as_bytes());
    let pairs = icon_pairs();
    let (outline, inside) = pairs[u16::from_be_bytes([h[0], h[1]]) as usize % pairs.len()];
    let turn = h[2] as u32 % icon_turns(inside);
    let hue = u16::from_be_bytes([h[3], h[4]]) as u32 % 360;
    let hue2 = (hue + 60 + h[5] as u32 % 91) % 360;
    (outline, inside, turn, hue, hue2)
}

/// HSL (h in degrees, s and l 0-1) to RGB 0-1, as colorsys.hls_to_rgb
pub fn hsl_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let h = h / 360.0;
    if s == 0.0 {
        return (l, l, l);
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - (l * s) };
    let m1 = 2.0 * l - m2;
    fn v(m1: f64, m2: f64, hue: f64) -> f64 {
        let hue = hue.rem_euclid(1.0);
        if hue < 1.0 / 6.0 {
            return m1 + (m2 - m1) * hue * 6.0;
        }
        if hue < 0.5 {
            return m2;
        }
        if hue < 2.0 / 3.0 {
            return m1 + (m2 - m1) * (2.0 / 3.0 - hue) * 6.0;
        }
        m1
    }
    (v(m1, m2, h + 1.0 / 3.0), v(m1, m2, h), v(m1, m2, h - 1.0 / 3.0))
}

// ------------------------------------------------------------------ disk ----
/// 43459411968 -> 43 GB, 1536 -> 1.5 KB: decimal, as Files and df -H say.
pub fn human_bytes(b: Option<&Value>) -> String {
    let mut b = match b {
        Some(v) if v.truthy() => v.as_f64().unwrap_or(0.0),
        _ => 0.0,
    };
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if b < 1000.0 || unit == "TB" {
            return if unit == "B" || b >= 10.0 { format!("{b:.0} {unit}") } else { format!("{b:.1} {unit}") };
        }
        b /= 1000.0;
    }
    format!("{b:.0} TB")
}

pub const DISK_LOW: f64 = 20_000_000_000.0;

/// the agents themselves listen on ports of their own (Claude Code's and
/// agy's local servers): never a session's
pub const AGENT_COMMS: [&str; 6] = ["claude", "agy", "codex", "opencode", "aider", "gemini"];

/// {socket inode: port} of the TCP sockets listening in this network
/// namespace (a sandbox's are in its own, and out of reach here anyway).
pub fn listening_ports(proc: &str) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    for f in ["net/tcp", "net/tcp6"] {
        let Ok(text) = std::fs::read_to_string(format!("{proc}/{f}")) else { continue };
        for ln in text.lines().skip(1) {
            let p = py::split(ln);
            if p.len() > 9 && p[3] == "0A" {
                if let Some((_, port)) = p[1].rsplit_once(':') {
                    if let Ok(n) = i64::from_str_radix(port, 16) {
                        out.insert(p[9].to_string(), n);
                    }
                }
            }
        }
    }
    out
}

/// [(port, pid, name)], by port: TCP ports listened on by this user's
/// processes working in folder or below it (not below any of skip), the
/// agents themselves left out. By folder, not by process tree: a dev server
/// an agent starts in the background outlives the shell that started it,
/// and the agents' box runs its processes outside the session's tree.
pub fn folder_ports(folder: &str, skip: &[String], proc: &str) -> Vec<(i64, i64, String)> {
    use std::os::unix::fs::MetadataExt;
    if folder.is_empty() {
        return vec![];
    }
    let inodes = listening_ports(proc);
    if inodes.is_empty() {
        return vec![];
    }
    let t = folder.trim_end_matches('/');
    let folder = if t.is_empty() { "/" } else { t };
    let skip: Vec<&str> = skip.iter().filter(|d| !d.is_empty()).map(|d| d.trim_end_matches('/')).collect();
    let uid = unsafe { libc::getuid() };
    let mut found: Vec<(i64, i64, String)> = Vec::new();
    let Ok(rd) = std::fs::read_dir(proc) else { return vec![] };
    for e in rd.flatten() {
        let pid = e.file_name().to_string_lossy().into_owned();
        if pid.is_empty() || !pid.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let base = format!("{proc}/{pid}");
        let Ok(st) = std::fs::metadata(&base) else { continue };
        if st.uid() != uid {
            continue;
        }
        let Ok(cwd) = std::fs::read_link(format!("{base}/cwd")) else { continue };
        let cwd = cwd.to_string_lossy().into_owned();
        if !(cwd == folder || cwd.starts_with(&format!("{folder}/"))) {
            continue;
        }
        if skip.iter().any(|d| cwd == *d || cwd.starts_with(&format!("{d}/"))) {
            continue;
        }
        let Ok(comm) = std::fs::read_to_string(format!("{base}/comm")) else { continue };
        let name = py::strip(&comm).to_string();
        let Ok(fds) = std::fs::read_dir(format!("{base}/fd")) else { continue };
        if AGENT_COMMS.contains(&name.as_str()) {
            continue;
        }
        for fd in fds.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else { continue };
            let link = link.to_string_lossy();
            if let Some(ino) = link.strip_prefix("socket:[").and_then(|x| x.strip_suffix(']')) {
                if let Some(&port) = inodes.get(ino) {
                    if !found.iter().any(|f| f.0 == port) {
                        found.push((port, pid.parse().unwrap_or(0), name.clone()));
                    }
                }
            }
        }
    }
    found.sort_by_key(|f| f.0);
    found
}

/// How worried to be about the disk agents write to: "critical" when
/// suspend won't have room (less free than the GPU's memory), or under
/// 5 GB; "low" under 20 GB or twice the GPU's memory; else "ok".
pub fn disk_level(free: Option<f64>, need: Option<f64>) -> &'static str {
    let Some(free) = free else { return "ok" };
    let need = need.filter(|n| *n != 0.0);
    if need.is_some_and(|n| free < n) || free < 5_000_000_000.0 {
        return "critical";
    }
    if free < DISK_LOW.max(2.0 * need.unwrap_or(0.0)) {
        return "low";
    }
    "ok"
}

// ---------------------------------------------------------------- machines --
/// what the app keeps of another machine's session while it can't be asked
pub const SEEN_FIELDS: [&str; 11] =
    ["name", "title", "agent", "dir", "project", "worktree_of", "started", "last_active", "sandbox", "usage", "account"];

/// {machine: {"at": when it last answered, "sessions": [...]}}, updated
/// from an answer of `pulsar machine sessions --json`: a machine that
/// answered replaces what was kept of it; one that didn't keeps it.
pub fn remember_machines(seen: Option<&Value>, remote: Option<&Value>, now: i64) -> Dict {
    let mut out = Dict::new();
    if let Some(Value::Dict(d)) = seen.filter(|s| s.truthy()) {
        for (m, v) in d.iter() {
            if v.as_dict().is_some() {
                out.set(m, v.clone());
            }
        }
    }
    let Some(remote @ Value::Dict(_)) = remote else { return out };
    let empty = Vec::new();
    let machines = remote.get_t("machines").and_then(Value::as_list).unwrap_or(&empty);
    let sessions = remote.get_t("sessions").and_then(Value::as_list).unwrap_or(&empty);
    for m in machines {
        if m.get_t("ok").is_some() && m.get_t("name").is_some() {
            let name = str_of(m.get("name"));
            let kept: Vec<Value> = sessions
                .iter()
                .filter(|s| s.get("machine") == m.get("name") && s.get_t("name").is_some() && s.get_t("archived").is_none())
                .map(|s| {
                    let mut d = Dict::new();
                    for k in SEEN_FIELDS {
                        d.set(k, s.get(k).cloned().unwrap_or(Value::Null));
                    }
                    Value::Dict(d)
                })
                .collect();
            out.set(&name, dict! {"at" => now, "sessions" => Value::List(kept)});
        }
    }
    out
}

/// The app's one list: this machine's sessions as they are, then the other
/// machines' (pulsar machine sessions --json), each renamed to
/// "<name>@<machine>" so names never collide, with its own name kept as
/// real_name. A machine that didn't answer (or hasn't yet: remote is None)
/// keeps the sessions it had when it last did (seen), as state "offline",
/// with seen_at and offline = "checking", or why it didn't answer:
/// "unreachable", "closed", "full" or "refused". Only machines still in
/// `machines` (all, when None).
pub fn merge_machine_sessions(local: &[Value], remote: Option<&Value>, seen: Option<&Value>, machines: Option<&[String]>) -> Vec<Value> {
    let mut out: Vec<Value> = local.to_vec();
    let empty = Vec::new();
    let r = remote.filter(|r| r.truthy());
    for s in r.and_then(|r| r.get_t("sessions")).and_then(Value::as_list).unwrap_or(&empty) {
        let Some(m) = s.get_t("machine") else { continue };
        if s.get_t("name").is_none() {
            continue;
        }
        let mut x = s.clone();
        let name = str_of(s.get("name"));
        x.set("real_name", s.get("name").cloned().unwrap_or(Value::Null));
        x.set("name", Value::Str(format!("{name}@{}", str_of(Some(m)))));
        out.push(x);
    }
    let rows = r.and_then(|r| r.get_t("machines")).and_then(Value::as_list).unwrap_or(&empty);
    let answered: Vec<Option<&Value>> = rows.iter().filter(|m| m.get_t("ok").is_some()).map(|m| m.get("name")).collect();
    let why = |name: &str| -> Option<Value> {
        // {m.get("name"): m.get("why")}: the last row of a name wins
        rows.iter().rev().find(|m| m.get_str("name") == Some(name)).map(|m| m.get("why").cloned().unwrap_or(Value::Null))
    };
    let mut kept: Vec<(&str, &Value)> = match seen.filter(|s| s.truthy()) {
        Some(Value::Dict(d)) => d.iter().collect(),
        _ => vec![],
    };
    kept.sort_by(|a, b| a.0.cmp(b.0));
    for (m, k) in kept {
        if answered.iter().any(|a| a.and_then(Value::as_str) == Some(m)) || machines.is_some_and(|ms| !ms.iter().any(|x| x == m)) {
            continue;
        }
        for s in k.get_t("sessions").and_then(Value::as_list).unwrap_or(&empty) {
            if s.get_t("name").is_none() {
                continue;
            }
            let mut x = s.clone();
            let name = str_of(s.get("name"));
            let offline = if remote.is_none() {
                Value::str("checking")
            } else {
                why(m).filter(|w| w.truthy()).unwrap_or(Value::str("unreachable"))
            };
            x.set("machine", Value::str(m));
            x.set("real_name", s.get("name").cloned().unwrap_or(Value::Null));
            x.set("name", Value::Str(format!("{name}@{m}")));
            x.set("state", Value::str("offline"));
            x.set("offline", offline);
            x.set("seen_at", k.get("at").cloned().unwrap_or(Value::Null));
            out.push(x);
        }
    }
    out
}

/// The command for `pulsar agent <args>`: here, or, when an argument names
/// a session on another machine, through `pulsar machine exec` there with
/// that session's own name. Only ever over a connection that is already
/// open: the app connects in one place, its sessions poll.
pub fn agent_argv(sessions: &Dict, args: &[String]) -> Vec<String> {
    // args[0] is the subcommand (diff, undo...), never a session, even when
    // a session here has that name
    for (i, a) in args.iter().enumerate().skip(1) {
        let Some(s) = sessions.get(a) else { continue };
        // the first session named decides; a title after it that happens to
        // read like another session's name doesn't
        let Some(m) = s.get_t("machine") else { break };
        let mut rest = args.to_vec();
        rest[i] = str_of(s.get("real_name"));
        let mut argv = vec![pulsar(), "machine".into(), "--no-connect".into(), "exec".into(), str_of(Some(m)), "--".into(), "agent".into()];
        argv.extend(rest);
        return argv;
    }
    let mut argv = vec![pulsar(), "agent".into()];
    argv.extend(args.iter().cloned());
    argv
}

/// A list of str, for argv literals
#[macro_export]
macro_rules! sv {
    ($($x:expr),* $(,)?) => { vec![$(String::from($x)),*] };
}
