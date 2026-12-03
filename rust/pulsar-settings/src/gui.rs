//! What Settings took from scripts/pulsar_gui.py: where the CLI is, and how
//! an agent session reads to a person. Each function names the Python one
//! it stands for and gives the same text for the same JSON.

use crate::py::{self, Int, Num, Raised, R};
use pulsar_theme::json::Value;
use pulsar_theme::pyfmt;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

/// `PULSAR`: $PULSAR_CLI, else the checkout's cli/pulsar beside the
/// program's folder, else /usr/bin/pulsar
pub fn pulsar_cli(here: &Path) -> OsString {
    match std::env::var_os("PULSAR_CLI") {
        Some(v) if !v.is_empty() => v,
        _ => {
            let checkout = here.parent().unwrap_or(Path::new("/")).join("cli").join("pulsar");
            if checkout.exists() {
                checkout.into_os_string()
            } else {
                OsString::from("/usr/bin/pulsar")
            }
        }
    }
}

/// `TMUX_SOCKET`: $PULSAR_AGENT_TMUX_SOCKET or pulsar-agents
pub fn tmux_socket() -> OsString {
    match std::env::var_os("PULSAR_AGENT_TMUX_SOCKET") {
        Some(v) if !v.is_empty() => v,
        _ => OsString::from("pulsar-agents"),
    }
}

/// `AGENT_NAMES`: what `pulsar agent list` calls them
pub const AGENT_NAMES: [(&str, &str); 6] = [
    ("claude", "Claude Code"),
    ("codex", "Codex CLI"),
    ("agy", "Antigravity CLI"),
    ("opencode", "opencode"),
    ("gemini", "Gemini CLI"),
    ("aider", "aider"),
];

/// os.path.expanduser("~"): HOME (even empty), else the passwd entry's
/// folder, with trailing slashes off ("/" when that leaves nothing); "~"
/// when neither is there
pub fn user_home() -> String {
    let raw: Option<Vec<u8>> = match std::env::var_os("HOME") {
        Some(h) => Some(h.into_vec()),
        None => passwd_home(),
    };
    match raw {
        None => "~".into(),
        Some(mut v) => {
            while v.last() == Some(&b'/') {
                v.pop();
            }
            if v.is_empty() {
                v.push(b'/');
            }
            String::from_utf8_lossy(&v).into_owned()
        }
    }
}

fn passwd_home() -> Option<Vec<u8>> {
    let mut buf = vec![0 as libc::c_char; 16384];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let r = unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if r != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    Some(unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) }.to_bytes().to_vec())
}

/// `home(path)`: a path under the home folder `h` as ~/...; a falsy path
/// as ""; a truthy one that is not a str is the AttributeError of
/// .startswith
pub fn home(path: Option<&Value>, h: &str) -> R<String> {
    if !py::truthy(path) {
        return Ok(String::new());
    }
    match path {
        Some(Value::Str(s)) => {
            let p = s.lossy();
            if p == h {
                return Ok("~".into());
            }
            match p.strip_prefix(&format!("{h}/")) {
                Some(rest) => Ok(format!("~/{rest}")),
                None => Ok(p),
            }
        }
        Some(other) => Err(Raised::new("AttributeError", &format!("'{}' object has no attribute 'startswith'", py::type_name(other)))),
        None => Ok(String::new()),
    }
}

/// strftime("%B") for month 1..=12, in the locale GTK set up
pub fn month_name(month: u32) -> String {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_mon = month as i32 - 1;
    tm.tm_mday = 1;
    tm.tm_year = 100;
    let mut buf = [0u8; 256];
    let n = unsafe { libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), c"%B".as_ptr(), &tm) };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

/// (year, month, day) of a timestamp in local time, as
/// datetime.fromtimestamp sees it; None where it raises
pub fn local_date(ts: Int) -> Option<(i64, u32, u32)> {
    let t: libc::time_t = ts.try_into().ok()?;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return None;
    }
    let year = tm.tm_year as i64 + 1900;
    if !(1..=9999).contains(&year) {
        return None;
    }
    Some((year, tm.tm_mon as u32 + 1, tm.tm_mday as u32))
}

/// `day(ts)`: a timestamp as a date a person reads, "October 3"; None for
/// what int() or fromtimestamp refuse
pub fn day(ts: Option<&Value>) -> Option<String> {
    let n = py::int_of(ts).ok()?;
    let (_, m, d) = local_date(n)?;
    Some(format!("{} {}", month_name(m), d))
}

/// `ago(seconds)`: "4 min", "2 h 5 min", "3 days"
pub fn ago(seconds: Int) -> String {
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

/// `tokens(n)`: 950, 12k, 273k, 3.3M; Err is what int(n or 0) raised
pub fn tokens(n: Option<&Value>) -> R<String> {
    let n: Int = if py::truthy(n) { py::int_of(n)? } else { 0 };
    if n < 1000 {
        return Ok(n.to_string());
    }
    if n < 1_000_000 {
        return Ok(format!("{}k", py::float_to_int(n as f64 / 1000.0 + 0.5)?));
    }
    Ok(format!("{}M", pyfmt::fixed(n as f64 / 1_000_000.0, 1)))
}

/// `session_doing(s, now)`: what a session is doing, in a few words
pub fn session_doing(s: &Value, now: Int) -> R<String> {
    let state = py::get(s, "state")?;
    if py::eq_str(state, "waiting") {
        return Ok(if py::eq_str(py::get(s, "waiting_for")?, "Notification") { "Needs you" } else { "Waiting for you" }.into());
    }
    if py::eq_str(state, "running") {
        let started = py::get(s, "started")?;
        if py::truthy(started) {
            let d = py::num_to_int(py::int_minus(now, started)?)?;
            return Ok(format!("Running for {}", ago(d)));
        }
        return Ok("Running".into());
    }
    Ok("Ended".into())
}

/// `session_subtitle(s, now)`: who, and what it is doing
pub fn session_subtitle(s: &Value, now: Int) -> R<String> {
    let agent = py::get(s, "agent")?;
    py::hashable(agent)?;
    let who = match agent {
        Some(Value::Str(a)) => match AGENT_NAMES.iter().find(|(k, _)| a.is(k)) {
            Some((_, name)) => name.to_string(),
            None => a.lossy(),
        },
        a if py::truthy(a) => py::str_of(a),
        _ => "Started by hand".into(),
    };
    Ok(format!("{who} · {}", session_doing(s, now)?))
}

/// `session_rows(s)`: (title, subtitle) for what a session's row shows when opened
pub fn session_rows(s: &Value, h: &str) -> R<Vec<(String, String)>> {
    let mut rows = Vec::new();
    let mut folder = home(py::get(s, "dir")?, h)?;
    if !folder.is_empty() {
        let wt = py::get(s, "worktree_of")?;
        if py::truthy(wt) {
            let of = home(wt, h)?;
            let name = py::str_of(Some(py::index(s, "name")?));
            folder += &format!(" (worktree of {of}, branch {name})");
        }
        rows.push(("Folder".to_string(), folder));
    }
    let u = py::get(s, "usage")?;
    if let Some(u) = u.filter(|u| py::truthy(Some(u))) {
        let model = py::get(u, "model")?;
        let mut ctx = format!("{} tokens now", tokens(py::get(u, "context")?)?);
        if py::truthy(model) {
            ctx += &format!(" · {}", py::str_of(model));
        }
        rows.push(("Context".to_string(), ctx));
        let mut req = match py::get(u, "requests")? {
            Some(v) => format!("{} requests", py::str_of(Some(v))),
            None => "0 requests".to_string(),
        };
        let sub = py::get(u, "subagent_requests")?;
        if py::truthy(sub) {
            req += &format!(", and {} by subagents", py::str_of(sub));
        }
        let read = tokens(py::get(u, "read")?)?;
        let cached = tokens(py::get(u, "read_cached")?)?;
        let written = tokens(py::get(u, "written")?)?;
        rows.push(("Tokens".to_string(), format!("{read} read ({cached} from the cache) · {written} written · {req}")));
    }
    Ok(rows)
}

/// `forget_body(s)`: the Forget dialog's text. Only a Claude Code session
/// resumes its conversation on Start, so only it loses that.
pub fn forget_body(agent_is_claude: bool, worktree: bool) -> String {
    let mut body = if agent_is_claude {
        "Start can no longer bring its conversation back, and its undo snapshots are deleted.".to_string()
    } else {
        "Its undo snapshots are deleted.".to_string()
    };
    if worktree {
        body += " Its worktree is removed if it has no uncommitted changes. The branch is kept.";
    }
    body
}

/// `forget_left(r)`: (heading, body) for what `agent sessions --forget
/// --json` left behind, or None when it all went
pub fn forget_left(r: Option<&Value>, h: &str) -> R<Option<(String, String)>> {
    let r = match r {
        Some(r @ Value::Object(_)) => r,
        _ => return Ok(None),
    };
    let name = match py::get(r, "name")? {
        Some(v) => py::str_of(Some(v)),
        None => String::new(),
    };
    let dir = py::get(r, "dir")?;
    let folder = home(dir, h)?;
    let kept = py::eq_str(py::get(r, "worktree")?, "kept");
    let mut said = Vec::new();
    if kept {
        said.push(format!(
            "Its worktree {folder} is still there: git won't remove a worktree with uncommitted changes. In a terminal, git worktree remove {} says why.",
            py::str_of(dir)
        ));
    }
    if py::eq_str(py::get(r, "snapshots")?, "left") {
        said.push(format!(
            "{folder} is gone, so its undo snapshots couldn't be deleted. If it was in a git repository, git for-each-ref refs/pulsar/undo/{name}/ there lists them."
        ));
    }
    if said.is_empty() {
        return Ok(None);
    }
    let heading = if kept { "Worktree kept" } else { "Undo snapshots kept" };
    Ok(Some((heading.to_string(), format!("{name} is forgotten. {}", said.join(" ")))))
}

/// `session_order(s)`'s first half: waiting, then running, then the rest
pub fn session_rank(s: &Value) -> R<u8> {
    let st = py::get(s, "state")?;
    py::hashable(st)?;
    Ok(if py::eq_str(st, "waiting") {
        0
    } else if py::eq_str(st, "running") {
        1
    } else {
        2
    })
}

/// `found.sort(key=session_order)`: by rank, then name (s.get("name", ""));
/// Err is the key's error, or the TypeError of names that don't compare
pub fn sort_sessions(found: &mut [Value]) -> R<()> {
    let mut keys = Vec::with_capacity(found.len());
    for s in found.iter() {
        let rank = session_rank(s)?;
        let name = py::get(s, "name")?.cloned().unwrap_or(Value::Str(Default::default()));
        keys.push((rank, name));
    }
    let mut err: Option<Raised> = None;
    let mut idx: Vec<usize> = (0..found.len()).collect();
    idx.sort_by(|&a, &b| {
        let (ra, na) = &keys[a];
        let (rb, nb) = &keys[b];
        ra.cmp(rb).then_with(|| match py_cmp(na, nb) {
            Ok(o) => o,
            Err(e) => {
                err.get_or_insert(e);
                std::cmp::Ordering::Equal
            }
        })
    });
    if let Some(e) = err {
        return Err(e);
    }
    let sorted: Vec<Value> = idx.iter().map(|&i| found[i].clone()).collect();
    found.clone_from_slice(&sorted);
    Ok(())
}

/// The order Python's < gives two names, equal ones first (as a tuple
/// compares); the TypeError for kinds that don't compare
fn py_cmp(a: &Value, b: &Value) -> R<std::cmp::Ordering> {
    use std::cmp::Ordering::*;
    if pulsar_theme::json::py_eq(a, b) {
        return Ok(Equal);
    }
    let num = |v: &Value| match v {
        Value::Bool(x) => Some(Num::I(*x as Int)),
        Value::Int(d) => d.parse::<Int>().ok().map(Num::I),
        Value::Float(f) => Some(Num::F(*f)),
        _ => None,
    };
    match (a, b) {
        (Value::Str(x), Value::Str(y)) => Ok(x.0.cmp(&y.0)),
        // list < list: the first items that differ (==) decide by their <,
        // else the shorter one is less
        (Value::Array(x), Value::Array(y)) => {
            for (p, q) in x.iter().zip(y) {
                if !pulsar_theme::json::py_eq(p, q) {
                    return py_cmp(p, q);
                }
            }
            Ok(x.len().cmp(&y.len()))
        }
        _ => match (num(a), num(b)) {
            (Some(x), Some(y)) => {
                let f = |n: Num| match n {
                    Num::I(i) => i as f64,
                    Num::F(f) => f,
                };
                Ok(f(x).partial_cmp(&f(y)).unwrap_or(Equal))
            }
            _ => Err(Raised::new(
                "TypeError",
                &format!("'<' not supported between instances of '{}' and '{}'", py::type_name(a), py::type_name(b)),
            )),
        },
    }
}

/// The program's own folder (`HERE`): where the picker and the Agents app
/// sit beside it
pub fn here() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}
