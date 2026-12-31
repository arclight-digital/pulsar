//! pulsar agent sessions and agent usage: the agents' tmux sessions, live
//! and ended, from their records (AGENT_SESSIONS/<name>.session) and the
//! agents' server (tmux -L pulsar-agents); a session's title, archive, end
//! and forgetting; and what a Claude session's conversation has cost in
//! tokens, read from its own transcript.
//!
//! External commands run by name through PATH: tmux on the agents'
//! server, git (the repository named from its files, nothing it holds
//! run), du, sort and pgrep. The transcripts an agent can write are read
//! only through pulsar_core::safe_fs, which reads regular files only.
//!
//! Three steps return a failure to their caller instead of ending the
//! program: `--tidy`'s forget of each session, the usage count, and an
//! account. In the `--json` list a failed command ends the loop: the
//! sessions listed so far are still printed, and the program exits with
//! that command's status.
//!
//! The session's start, agent_tmux and agent attach, are tmux.rs's.

use crate::common::{self, out};
use crate::run;
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};

/// A failure's exit status: 1 after a message that says why, or the
/// status of the command that failed.
type R<T> = Result<T, i32>;

const USAGE: &str = "usage: pulsar agent sessions [--kill|--forget|--archive|--unarchive <name> | --title <name> <text> | --tidy [--days <n>]] [--json]";
const USAGE_USAGE: &str = "usage: pulsar agent usage <session> [--json]";

/// tmux list-sessions' row for each session: name, created, last activity,
/// @pulsar-alert and @pulsar-exited, - for a field with no value (the row
/// is split at runs of tabs, so an empty field would vanish).
const LIVE_FMT: &str = "#{session_name}\t#{session_created}\t#{session_activity}\t#{?@pulsar-alert,#{@pulsar-alert},-}\t#{?#{!=:#{@pulsar-exited},},#{@pulsar-exited},-}\t#{?@pulsar-since,#{@pulsar-since},-}\t#{?#{&&:#{pane_pipe},#{@pulsar-status}},#{@pulsar-status},-}";

/// Where a run's output goes, and whether a failed command ends it. A
/// run inside another (`sub`: --tidy's forget of one session) keeps what
/// it prints in `buf`, and a failed command does not end it.
struct Cx {
    json: bool,
    sub: bool,
    buf: Vec<u8>,
}

impl Cx {
    fn say(&mut self, s: &str) {
        if self.sub {
            self.buf.extend_from_slice(s.as_bytes());
        } else {
            out(s);
        }
    }

    /// A step's status: one that failed ends the run with it, except in
    /// a `sub` run.
    fn chk(&self, st: i32) -> R<()> {
        if st != 0 && !self.sub {
            Err(st)
        } else {
            Ok(())
        }
    }
}

/// die's words; the caller ends the run (or the `sub` run) with 1.
fn fail(msg: &str) -> i32 {
    common::flush();
    let c = common::colors();
    eprint!("{}pulsar:{} {}\n", c.fail, c.reset, msg);
    1
}

// ---------------------------------------------------------------------------
// Where things are.
// ---------------------------------------------------------------------------

pub fn sessions_dir() -> String {
    let st = common::env_str("XDG_STATE_HOME");
    let st = if st.is_empty() { format!("{}/.local/state", common::home()) } else { st };
    common::env_or("PULSAR_AGENT_SESSIONS", &format!("{st}/pulsar/agents"))
}

pub fn record(n: &str) -> String {
    format!("{}/{n}.session", sessions_dir())
}

/// The folder that holds the sandbox's own home for each agent.
pub fn sandbox_homes() -> String {
    let d = common::env_str("XDG_DATA_HOME");
    let d = if d.is_empty() { format!("{}/.local/share", common::home()) } else { d };
    common::env_or("PULSAR_SANDBOX_HOMES", &format!("{d}/pulsar/sandbox"))
}

fn claude_config() -> String {
    common::env_or("CLAUDE_CONFIG_DIR", &format!("{}/.claude", common::home()))
}

const MIB: u64 = 1 << 20;

/// What `prog` gives for each JSON value of a file, joined as lines, and
/// a status. The file is read by common::file_text: a regular file's
/// contents, read for at most 2 s and `max` bytes, nothing for a link or
/// a FIFO. `prog` gives a line, nothing, or Err for a value of the wrong
/// shape. The status is 5 after an Err, 2 for text that is not JSON, 1
/// for a file that was not read, and otherwise 0.
fn file_text_json(f: &str, max: u64, prog: &dyn Fn(&crate::jv::Value) -> Result<Option<String>, ()>) -> (i32, String) {
    let (s1, text) = match common::file_text(f, max) {
        Some(t) => (0, t),
        None => (1, Vec::new()),
    };
    let mut s2 = 0;
    let mut lines = Vec::new();
    match crate::jv::values(&text) {
        None => s2 = 2,
        Some(vals) => {
            for v in &vals {
                match prog(v) {
                    Ok(Some(l)) => lines.push(l),
                    Ok(None) => {}
                    Err(()) => s2 = 5,
                }
            }
        }
    }
    (if s2 != 0 { s2 } else { s1 }, crate::jv::joined(&lines))
}

/// The text at a path of keys; nothing where what is there is no text.
/// Err where the path meets a value that has no keys.
fn text_or_nothing(v: &crate::jv::Value, keys: &[&str]) -> Result<Option<String>, ()> {
    Ok(crate::jv::path(v, keys).ok_or(())?.as_str().map(str::to_string))
}

/// The email in a Codex id token (a JWT: its second part is base64url of
/// a JSON object); nothing where there is none, Err where it does not
/// decode (not base64, not JSON).
fn codex_email(v: &crate::jv::Value) -> Result<Option<String>, ()> {
    let Some(tok) = crate::jv::path(v, &["tokens", "id_token"]).ok_or(())?.as_str() else { return Ok(None) };
    let Some(part) = tok.split('.').nth(1) else { return Ok(None) };
    if part.is_empty() {
        return Ok(None);
    }
    // base64url, its padding left off
    let mut bits: u32 = 0;
    let mut n = 0;
    let mut bytes = Vec::new();
    for c in part.bytes() {
        let d = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return Err(()),
        };
        bits = (bits << 6) | d as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            bytes.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    let inner = serde_json::from_slice::<crate::jv::Value>(String::from_utf8_lossy(&bytes).as_bytes()).map_err(|_| ())?;
    text_or_nothing(&inner, &["email"])
}

// ---------------------------------------------------------------------------
// The agents' tmux server.
// ---------------------------------------------------------------------------

fn socket() -> String {
    common::env_or("PULSAR_AGENT_TMUX_SOCKET", "pulsar-agents")
}

/// tmux, on the agents' server. The config only matters when this starts it.
pub fn atmux(args: &[&str]) -> Command {
    let conf = common::env_or("PULSAR_AGENT_TMUX_CONF", "/usr/share/pulsar/agents-tmux.conf");
    let mut c = Command::new("tmux");
    c.args(["-L", &socket()]);
    if common::readable(&conf) {
        c.args(["-f", &conf]);
    }
    c.args(args);
    c
}

pub fn atmux_running(n: &str) -> bool {
    run::status_quiet(&mut atmux(&["has-session", "-t", &format!("={n}")])) == 0
}

/// A session and every view of it: a view left behind would keep its
/// windows, and so the agent, running. kill-session's status.
fn atmux_end(n: &str) -> i32 {
    let (_, o) = run::capture(&mut atmux(&["list-sessions", "-F", "#{session_name}"]), None, true);
    let pre = format!("{n}~");
    for v in complete_lines(&o) {
        if v.starts_with(&pre) {
            run::status_quiet(&mut atmux(&["kill-session", "-t", &format!("={v}")]));
        }
    }
    run::status(&mut atmux(&["kill-session", "-t", &format!("={n}")]))
}

/// The lines of a command's output: each one that ends in a newline, NUL
/// bytes dropped. A last line without a newline is left out.
fn complete_lines(b: &[u8]) -> Vec<String> {
    b.split_inclusive(|&c| c == b'\n')
        .filter_map(|l| l.strip_suffix(b"\n"))
        .map(|l| String::from_utf8_lossy(&l.iter().copied().filter(|&c| c != 0).collect::<Vec<u8>>()).into_owned())
        .collect()
}

/// A session's screen: its size, and a hash of what's on it.
pub fn screen_key(n: &str) -> Option<String> {
    let t = format!("={n}:");
    let (st, size) = run::text(
        atmux(&["display", "-p", "-t", &t, "#{pane_width}x#{pane_height}"]).stdin(Stdio::null()),
        None,
        true,
    );
    if st != 0 || size.is_empty() {
        return None;
    }
    // the first 16 hex digits of the MD5 of what the pane shows
    let (_, shown) = run::capture(atmux(&["capture-pane", "-p", "-t", &t]).stdin(Stdio::null()), None, true);
    let sum: String = <md5::Md5 as md5::Digest>::digest(&shown).iter().take(8).map(|b| format!("{b:02x}")).collect();
    Some(format!("{size}:{sum}"))
}

fn before_colon(s: &str) -> &str {
    s.split(':').next().unwrap_or(s)
}

/// The session's alert as it stands. A Codex or agy one lasts while the
/// screen is the one the turn ended on; a new size only moves that
/// baseline.
pub fn alert_now(n: &str) -> String {
    let t = format!("={n}:");
    let opt = |o: &str| {
        let (st, v) = run::text(atmux(&["show-options", "-v", "-t", &t, o]).stdin(Stdio::null()), None, true);
        if st == 0 { v } else { String::new() }
    };
    let a = opt("@pulsar-alert");
    if a.is_empty() || a == "Notification" && answered(n) {
        return String::new();
    }
    let k = opt("@pulsar-alert-screen");
    if !k.is_empty() {
        if let Some(now) = screen_key(n) {
            if before_colon(&now) != before_colon(&k) {
                run::status_quiet(
                    atmux(&["set-option", "-t", &t, "@pulsar-alert-screen", &now]).stdin(Stdio::null()),
                );
            } else if now != k {
                return String::new();
            }
        }
    }
    a
}

/// Whether something other than its empty prompt has the cursor: a question or
/// a menu (Claude Code hides it there), or a draft of yours. None: not known,
/// for a session whose prompt's column nobody has kept (@pulsar-prompt).
pub fn dialog_up(n: &str) -> Option<bool> {
    let f = "#{cursor_flag} #{cursor_x} #{@pulsar-prompt}";
    let (_, v) = run::text(atmux(&["display-message", "-p", "-t", &format!("={n}:"), f]).stdin(Stdio::null()), None, true);
    let v: Vec<i64> = v.split(' ').map_while(|x| x.parse().ok()).collect();
    match v[..] {
        [shown, x, empty] => Some(shown != 1 || x != empty),
        _ => None,
    }
}

/// Claude Code doesn't say that you answered its question, but its cursor is
/// back at its prompt then: it works on.
fn answered(n: &str) -> bool {
    if get_or(n, "agent", "") != "claude" || dialog_up(n) != Some(false) {
        return false;
    }
    let t = format!("={n}:");
    run::status_quiet(atmux(&["set-option", "-t", &t, "@pulsar-since", &now_secs()]).stdin(Stdio::null()));
    run::status_quiet(atmux(&["set-option", "-u", "-t", &t, "@pulsar-alert"]).stdin(Stdio::null()));
    true
}

/// What the agent last said it's doing (alerts/follow.rs): starting, idle,
/// working, blocked or done. Empty for one that isn't followed: Claude has its
/// hooks, and a session an older Pulsar started has no pipe.
pub fn status_now(n: &str) -> String {
    let f = "#{?#{&&:#{pane_pipe},#{@pulsar-status}},#{@pulsar-status},}";
    let (st, v) = run::text(atmux(&["display-message", "-p", "-t", &format!("={n}:"), f]).stdin(Stdio::null()), None, true);
    if st == 0 && matches!(v.as_str(), "starting" | "idle" | "working" | "blocked" | "done") { v } else { String::new() }
}

/// Whether a message can be typed into a session now, and why not
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Prompt {
    /// at its own prompt, which is empty
    Free,
    /// in a turn
    Working,
    /// it hasn't come to its prompt since it started, as far as is known
    Starting,
    /// it asks you something: Enter would answer it
    Asking,
    /// a draft of yours is in the prompt, or a menu is open
    Yours,
}

/// The one rule for typing into a session, for a message sent (agent send)
/// and one that waited (agent notify, agent settle).
pub fn prompt_now(n: &str) -> Prompt {
    let t = format!("={n}:");
    let alert = alert_now(n);
    let status = status_now(n);
    // (one that says what it does is asked; its alert may be a moment old)
    if status == "blocked" || (status.is_empty() && alert == "Notification") {
        return Prompt::Asking;
    }
    // agy at its prompt while its background tasks go on (its Stop hook)
    let between = || {
        let (st, v) = run::text(atmux(&["show-options", "-v", "-t", &t, "@pulsar-agy-idle"]).stdin(Stdio::null()), None, true);
        st == 0 && !v.is_empty()
    };
    if status.is_empty() {
        return match alert.as_str() {
            "Stop" if get_or(n, "agent", "") == "claude" && dialog_up(n) == Some(true) => Prompt::Yours,
            "Stop" | "Waiting" => Prompt::Free,
            // its screen stands still, which a question's does too
            "Still" => Prompt::Starting,
            _ if between() => Prompt::Free,
            _ => Prompt::Working,
        };
    }
    match status.as_str() {
        "starting" => return Prompt::Starting,
        "working" if !between() => return Prompt::Working,
        _ => {}
    }
    let f = "#{cursor_flag} #{cursor_x} #{@pulsar-prompt}";
    let (_, v) = run::text(atmux(&["display-message", "-p", "-t", &t, f]).stdin(Stdio::null()), None, true);
    let mut v = v.split(' ');
    let (shown, x, empty) = (v.next(), v.next(), v.next().filter(|e| !e.is_empty()));
    if shown != Some("1") || empty.is_some_and(|e| x != Some(e)) {
        return Prompt::Yours;
    }
    Prompt::Free
}

/// A Claude or Codex session not marked waiting whose screen has stood
/// still for PULSAR_QUIET_SECONDS (20) is waiting for you, so it is marked
/// so, and says so. "Still", not a turn's end: it may be at its prompt or
/// at a question, so nothing is typed into it. Claude's, once its hooks
/// have run (@pulsar-hooked), is its prompt: they say when it asks.
fn agent_quiet(n: &str, agent: &str) -> Option<String> {
    if agent != "claude" && agent != "codex" {
        return None;
    }
    let k = screen_key(n)?;
    let now = now_secs();
    let t = format!("={n}:");
    let set = |args: &[&str]| {
        let mut a = vec!["set-option"];
        a.extend_from_slice(args);
        run::status_quiet(atmux(&a).stdin(Stdio::null()))
    };
    let (st, q) = run::text(atmux(&["show-options", "-qv", "-t", &t, "@pulsar-quiet"]).stdin(Stdio::null()), None, true);
    let q = if st == 0 { q } else { String::new() };
    // the screen seen last: what follows the first space, if there is one
    let seen = q.split_once(' ').map_or(q.as_str(), |(_, b)| b);
    if seen != k {
        set(&["-t", &t, "@pulsar-quiet", &format!("{now} {k}")]);
        return None;
    }
    let since = q.split(' ').next().unwrap_or(&q);
    // still for PULSAR_QUIET_SECONDS, 20 unless set: a time or a setting
    // that is no number leaves the session as it is
    let num = |v: &str| common::int(v);
    let (now_n, since_n) = (num(&now)?, num(since)?);
    let wait = common::int_or_say(&common::env_or("PULSAR_QUIET_SECONDS", "20"))?;
    if now_n.wrapping_sub(since_n) < wait {
        return None;
    }
    set(&["-u", "-t", &t, "@pulsar-quiet"]);
    if agent == "claude" {
        let (_, hooked) = run::text(atmux(&["show-options", "-qv", "-t", &t, "@pulsar-hooked"]).stdin(Stdio::null()), None, true);
        let word = if hooked.is_empty() { "Still" } else { "Stop" };
        set(&["-t", &t, "@pulsar-since", since]);
        if set(&["-t", &t, "@pulsar-alert", word]) != 0 {
            return None;
        }
        Some(word.into())
    } else {
        set(&["-t", &t, "@pulsar-since", since]);
        if set(&["-t", &t, "@pulsar-alert-screen", &k]) != 0 || set(&["-t", &t, "@pulsar-alert", "Still"]) != 0 {
            return None;
        }
        Some("Still".into())
    }
}

// ---------------------------------------------------------------------------
// The records.
// ---------------------------------------------------------------------------

/// One key of a session's record. The record is key=value lines; a last
/// line with no newline is not read, and NUL bytes are dropped.
pub fn session_get(n: &str, key: &str) -> Option<String> {
    let f = record(n);
    if !common::readable(&f) {
        return None;
    }
    let data = std::fs::read(&f).ok()?;
    let data: Vec<u8> = data.into_iter().filter(|&b| b != 0).collect();
    let text = String::from_utf8_lossy(&data);
    for l in text.split_inclusive('\n') {
        let Some(l) = l.strip_suffix('\n') else { break };
        let (k, mut v) = match l.split_once('=') {
            Some((k, v)) => (k, v),
            None => (l, ""),
        };
        // the value is the rest of the line, less a trailing "=" when
        // what's left holds no other "=" ("b=" is b, "d==" stays)
        if let Some(t) = v.strip_suffix('=') {
            if !t.contains('=') {
                v = t;
            }
        }
        if k == key {
            return Some(v.to_string());
        }
    }
    None
}

fn get_or(n: &str, key: &str, dflt: &str) -> String {
    session_get(n, key).unwrap_or_else(|| dflt.to_string())
}

/// A new empty file in a folder, its name the prefix and six random
/// characters (tempfile), mode 0600: its path.
pub fn new_file(dir: &str, prefix: &str) -> R<String> {
    match tempfile::Builder::new().prefix(prefix).suffix("").rand_bytes(6).tempfile_in(dir).and_then(|f| f.keep().map_err(|e| e.error)) {
        Ok((_, p)) => Ok(p.to_string_lossy().into_owned()),
        Err(e) => {
            eprintln!("pulsar: {dir}/{prefix}: {e}");
            Err(1)
        }
    }
}

fn random_bytes(n: usize) -> Vec<u8> {
    let h = common::random_hex(n);
    h.as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap_or("0"), 16).unwrap_or(0))
        .collect()
}

/// session_set <session> <key> <value>: one line of its record; an empty
/// value takes the key out. The record's time is when the session was
/// last active, so it is kept (touch -r).
pub fn session_set(n: &str, key: &str, val: &str) -> R<()> {
    session_set_many(n, &[(key, val)])
}

/// Updates one or more keys of a session's record in one atomic rewrite.
fn session_set_many(n: &str, updates: &[(&str, &str)]) -> R<()> {
    let f = record(n);
    if !common::exists(&f) {
        return Err(1);
    }
    let tmp = new_file(&sessions_dir(), &format!(".{n}."))?;
    // A record that can't be read is left alone: rewriting it from nothing
    // would replace the session's record with one line.
    let old = match std::fs::read(&f) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("pulsar: {f}: {}", e);
            let _ = std::fs::remove_file(&tmp);
            return Err(1);
        }
    };
    let mut text = Vec::new();
    for l in old.split_inclusive(|&c| c == b'\n') {
        let body = l.strip_suffix(b"\n").unwrap_or(l);
        let skip = updates.iter().any(|(k, _)| {
            body.len() > k.len() && body.starts_with(k.as_bytes()) && body[k.len()] == b'='
        });
        if !skip {
            text.extend_from_slice(body);
            text.push(b'\n');
        }
    }
    for (k, val) in updates {
        if !val.is_empty() {
            text.extend_from_slice(format!("{k}={}\n", val.replace('\n', " ")).as_bytes());
        }
    }
    replace_record(&tmp, &f, &text, Some(&f))
}

/// replace_record <tmp> <record> <text> [<keep the times of>]: the text
/// into tmp, flushed to disk, then renamed over the record. Any failure
/// removes tmp and leaves the record as it was. Flushing first is what
/// catches a full disk: btrfs can take a write and report ENOSPC only when
/// the data goes out, and without it a full /var renamed empty files over
/// two session records (2026-12-03).
pub fn replace_record(tmp: &str, rec: &str, text: &[u8], times: Option<&str>) -> R<()> {
    use std::io::Write;
    let res = (|| -> std::io::Result<()> {
        let mut fh = std::fs::OpenOptions::new().write(true).truncate(true).open(tmp)?;
        fh.write_all(text)?;
        fh.sync_all()?;
        drop(fh);
        if let Some(src) = times {
            copy_times(src, tmp)?;
        }
        std::fs::rename(tmp, rec)
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(tmp);
        eprintln!("pulsar: {rec}: {}", e);
        return Err(1);
    }
    Ok(())
}

/// touch -r <from> <to>: its access and modification times.
fn copy_times(from: &str, to: &str) -> std::io::Result<()> {
    let m = std::fs::metadata(from)?;
    let ts = [
        libc::timespec { tv_sec: m.atime() as libc::time_t, tv_nsec: m.atime_nsec() as _ },
        libc::timespec { tv_sec: m.mtime() as libc::time_t, tv_nsec: m.mtime_nsec() as _ },
    ];
    let c = std::ffi::CString::new(to).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    if unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// git on a project's files from the host: pulsar_core::git.
// ---------------------------------------------------------------------------

/// ugit <top> <git args>; None (and git's own words) when top holds no
/// repository.
fn ugit(top: &str, args: &[&str]) -> Option<Command> {
    pulsar_core::git::ugit(top, args).ok()
}

/// undo_top <dir>: the top of the repository a folder is in, by git's own
/// search.
fn undo_top(d: &str) -> Option<String> {
    let (st, o) = pulsar_core::git::undo_top(d);
    (st == 0).then(|| o.to_string_lossy().into_owned())
}

/// session_top <session>: the repository its snapshots live in, as its
/// start found it, else found from its folder.
pub fn session_top(n: &str) -> Option<String> {
    if let Some(t) = session_get(n, "top") {
        if !t.is_empty() {
            return if common::is_dir(&t) { Some(t) } else { None };
        }
    }
    let d = session_get(n, "dir")?;
    if !common::is_dir(&d) {
        return None;
    }
    undo_top(&d)
}

// ---------------------------------------------------------------------------
// Small things the commands share.
// ---------------------------------------------------------------------------

/// The time now, in seconds since 1970, as text.
fn now_secs() -> String {
    chrono::Utc::now().timestamp().to_string()
}

/// One count of a session's usage, as people read it (950, 12k, 25.1M).
fn tokens(u: &str, key: &str) -> String {
    common::human_tokens(format!("{}\n", usage_field(u, key)).as_bytes())
}

/// One key of a session's usage (a line of JSON), as text.
fn usage_field(u: &str, key: &str) -> String {
    let mut lines = Vec::new();
    for v in crate::jv::values(u.as_bytes()).unwrap_or_default() {
        if let Some(x) = crate::jv::key(&v, key) {
            lines.push(crate::jv::raw(x));
        }
    }
    crate::jv::joined(&lines)
}

/// `s` padded on the right with spaces to `n` bytes.
fn pad(s: &str, n: usize) -> String {
    let mut v = s.to_string();
    while v.len() < n {
        v.push(' ');
    }
    v
}

/// One line as at most `n` tab-separated fields. A run of tabs is one
/// separator, the tabs at both ends are trimmed, and the last field takes
/// the rest of the line.
fn tab_fields(line: &str, n: usize) -> Vec<String> {
    let mut rest = line.trim_start_matches('\t');
    let mut v = Vec::new();
    for i in 0..n {
        if i + 1 == n {
            v.push(rest.trim_end_matches('\t').to_string());
            break;
        }
        match rest.find('\t') {
            Some(p) => {
                v.push(rest[..p].to_string());
                rest = rest[p..].trim_start_matches('\t');
            }
            None => {
                v.push(rest.to_string());
                rest = "";
            }
        }
    }
    v
}

/// The lines of a text, the last one too when it has no newline.
fn records(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let t = text.strip_suffix('\n').unwrap_or(text);
    t.split('\n').collect()
}

/// The rows of `live` whose first tab-separated field is `n`.
fn rows_of(live: &str, n: &str) -> String {
    let mut v = Vec::new();
    for l in live.split('\n') {
        if l.split('\t').next().unwrap_or("") == n {
            v.push(l.to_string());
        }
    }
    run::trimmed(v.join("\n").as_bytes())
}

/// An age for the list: 75 s -> 1m, 7300 -> 2h 1m, 200000 -> 2d 7h.
fn age_words(secs: i64) -> String {
    let d = chrono::TimeDelta::try_seconds(secs).unwrap_or(chrono::TimeDelta::MAX);
    if d.num_hours() < 1 {
        format!("{}m", d.num_minutes())
    } else if d.num_days() < 1 {
        format!("{}h {}m", d.num_hours(), d.num_minutes() % 60)
    } else {
        format!("{}d {}h", d.num_days(), d.num_hours() % 24)
    }
}

#[cfg(test)]
mod age_tests {
    #[test]
    fn an_age_in_minutes_hours_and_days() {
        for (t, s) in [(0, "0m"), (75, "1m"), (3599, "59m"), (3600, "1h 0m"), (7300, "2h 1m"), (86400, "1d 0h"), (200000, "2d 7h"), (-100, "-1m")] {
            assert_eq!(super::age_words(t), s, "{t}");
        }
    }
}

/// A file's name without the folder, and without the suffix when it ends
/// in it and is more than it.
fn name_of(p: &str, suffix: &str) -> String {
    let b = std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match b.strip_suffix(suffix) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => b,
    }
}

/// A file's modification time, in seconds and nanoseconds.
fn mtime(p: &str) -> Option<(i64, i64)> {
    std::fs::metadata(p).ok().map(|m| (m.mtime(), m.mtime_nsec()))
}

/// Whether `a` was modified after `b`, or `a` is there and `b` is not.
fn newer(a: &str, b: &str) -> bool {
    match (mtime(a), mtime(b)) {
        (Some(x), Some(y)) => x > y,
        (Some(_), None) => true,
        _ => false,
    }
}

/// A file's size and modification time as `<bytes>:<seconds>`; why on
/// stderr, and nothing, for one that is gone.
fn size_time(p: &str) -> Option<String> {
    match std::fs::metadata(p) {
        Ok(m) => Some(format!("{}:{}", m.len(), m.mtime())),
        Err(e) => {
            eprintln!("pulsar: {p}: {e}");
            None
        }
    }
}

/// A regular file that is not reached through a link.
fn plain(p: &str) -> bool {
    common::is_file(p) && !common::is_link(p)
}

unsafe extern "C" {
    fn iswprint(wc: u32) -> libc::c_int;
}

/// The text, if it is printable and at most 120 characters long, counted
/// in the locale's characters; empty otherwise.
fn one_line(a: String) -> String {
    // whether the locale's character set is UTF-8
    let codeset = unsafe { libc::nl_langinfo(libc::CODESET) };
    let utf8 = !codeset.is_null()
        && matches!(unsafe { std::ffi::CStr::from_ptr(codeset) }.to_bytes().to_ascii_uppercase().as_slice(), b"UTF-8" | b"UTF8");
    let (ok, len) = if utf8 {
        (a.chars().all(|c| unsafe { iswprint(c as u32) } != 0), a.chars().count())
    } else {
        (a.bytes().all(|b| (0x20..0x7f).contains(&b)), a.len())
    };
    if ok && len <= 120 { a } else { String::new() }
}

// ---------------------------------------------------------------------------
// The agents' own files.
// ---------------------------------------------------------------------------

/// agent_account <agent> <sandbox on|off>: the account the agent signs in
/// with, from its own files in the home it runs with: an email, or
/// nothing. Only who; no token is read out.
fn agent_account(agent: &str, mode: &str) -> String {
    let h = if mode == "on" { format!("{}/{agent}", sandbox_homes()) } else { common::home() };
    let mut a = String::new();
    match agent {
        "claude" => a = file_text_json(&format!("{h}/.claude.json"), 4 * MIB, &|v| text_or_nothing(v, &["oauthAccount", "emailAddress"])).1,
        "codex" => {
            let f = if mode == "on" {
                format!("{h}/.codex/auth.json")
            } else {
                format!("{}/auth.json", common::env_or("CODEX_HOME", &format!("{h}/.codex")))
            };
            a = file_text_json(&f, MIB, &codex_email).1
        }
        "agy" => a = file_text_json(&format!("{h}/.gemini/google_accounts.json"), MIB, &|v| text_or_nothing(v, &["active"])).1,
        _ => {}
    }
    one_line(a)
}

/// agy_conversation <sandbox on|off> <folder>: the conversation agy had
/// last in that folder, from its own cache.
pub fn agy_conversation(mode: &str, dir: &str) -> Option<String> {
    let f = if mode == "on" {
        format!("{}/agy/.gemini/antigravity-cli/cache/last_conversations.json", sandbox_homes())
    } else {
        format!("{}/.gemini/antigravity-cli/cache/last_conversations.json", common::home())
    };
    let (st, c) = file_text_json(&f, MIB, &|v| text_or_nothing(v, &[dir]));
    if st != 0 || c.is_empty() || !c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    Some(c)
}

/// The conversation a process of agy holds the presence lock of: the
/// first of its open files (/proc/<p>/fd) that is presence/<id>.lock
/// names it.
fn presence_lock(p: &str) -> Option<String> {
    let rd = std::fs::read_dir(format!("/proc/{p}/fd")).ok()?;
    for e in rd.flatten() {
        let Ok(t) = std::fs::read_link(e.path()) else { continue };
        let t = t.to_string_lossy().into_owned();
        let Some(s) = t.strip_suffix(".lock") else { continue };
        if s.len() < 36 || !s.is_char_boundary(s.len() - 36) {
            continue;
        }
        let (head, id) = s.split_at(s.len() - 36);
        if head.ends_with("/presence/") && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-')) {
            return Some(id.to_string());
        }
    }
    None
}

/// agy_live_conversation <session>: the conversation the session's running
/// agy has open: the presence lock it holds names it. The pane's shell,
/// its agy, in a toolbox or sandbox a few levels down.
fn agy_live_conversation(n: &str) -> Option<String> {
    let (st, pp) = run::text(&mut atmux(&["display", "-p", "-t", &format!("={n}:"), "#{pane_pid}"]), None, true);
    if st != 0 || pp.is_empty() {
        return None;
    }
    let mut todo = vec![pp];
    let mut depth = 0;
    while !todo.is_empty() && depth < 4 {
        let mut kids = Vec::new();
        for p in &todo {
            let comm = std::fs::read(format!("/proc/{p}/comm")).map(|b| run::trimmed(&b)).unwrap_or_default();
            if comm == "agy" {
                if let Some(c) = presence_lock(p) {
                    return Some(c);
                }
            }
            let (_, o) = run::capture(Command::new("pgrep").args(["-P", p]), None, true);
            kids.extend(complete_lines(&o));
            // a last line without its newline counts too
            if let Some(last) = o.rsplit(|&c| c == b'\n').next() {
                if !last.is_empty() {
                    kids.push(String::from_utf8_lossy(last).into_owned());
                }
            }
        }
        todo = kids;
        depth += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// agent usage: what a session's conversation has cost in tokens.
// ---------------------------------------------------------------------------

/// A Claude Code conversation id (UUID: lowercase hex digits and hyphens).
fn valid_claude_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

/// The newest plain transcript file `<cfg>/projects/*/<id>.jsonl`.
fn claude_transcript_in(cfg: &str, id: &str) -> Option<String> {
    let mut f = String::new();
    let projects = format!("{cfg}/projects");
    for d in common::matches(&projects, "*") {
        let t = format!("{d}/{id}.jsonl");
        if !plain(&t) {
            continue;
        }
        if f.is_empty() || newer(&t, &f) {
            f = t;
        }
    }
    (!f.is_empty()).then_some(f)
}

/// Follows derived-from transcripts in `folder` starting from `(start_f, start_id)`.
/// Returns `(latest_file, latest_id, saw_empty)` where `saw_empty` is true if any
/// newer `.jsonl` in the folder had 0 bytes (just created, header not written yet).
fn follow_derived_in_folder(folder: &str, start_f: &str, start_id: &str) -> (String, String, bool) {
    let mut cur_f = start_f.to_string();
    let mut cur_id = start_id.to_string();
    let mut saw_empty = false;
    for _ in 0..16 {
        let mut next = String::new();
        let mut next_id = String::new();
        let pat = format!("\"id\":\"{cur_id}\",\"via\":");
        for t2 in common::matches(folder, "*.jsonl") {
            if !plain(&t2) || !newer(&t2, &cur_f) {
                continue;
            }
            if std::fs::metadata(&t2).is_ok_and(|m| m.len() == 0) {
                saw_empty = true;
                continue;
            }
            // Claude writes derived-from in the first few lines; cap the read so
            // multi-hundred-MB transcripts never blow RAM or time out.
            let text = read_head_within(&t2, 65536, 5);
            let has = |p: &str| text.as_ref().is_some_and(|t| t.windows(p.len()).any(|w| w == p.as_bytes()));
            if has(&pat) && has("\"type\":\"derived-from\"") && (next.is_empty() || newer(&t2, &next)) {
                let cand = name_of(&t2, ".jsonl");
                if valid_claude_id(&cand) && cand != cur_id {
                    next = t2;
                    next_id = cand;
                }
            }
        }
        if next.is_empty() {
            break;
        }
        cur_f = next;
        cur_id = next_id;
    }
    (cur_f, cur_id, saw_empty)
}

/// Follows derived-from transcripts for `id` inside Claude config dir `cfg`,
/// returning the latest successor id if Claude moved on (/clear, /resume).
pub fn claude_follow_transcript(cfg: &str, id: &str) -> Option<String> {
    let f = claude_transcript_in(cfg, id)?;
    let folder = f.rsplit_once('/').map_or(f.as_str(), |(a, _)| a);
    let (_, next_id, _) = follow_derived_in_folder(folder, &f, id);
    (next_id != id).then_some(next_id)
}

/// session_usage <session>: one JSON object, or None when there is nothing.
fn session_usage(s: &str) -> Option<String> {
    if session_get(s, "agent").as_deref() != Some("claude") {
        return None;
    }
    let id = session_get(s, "id")?;
    if id.is_empty() {
        return None;
    }
    // in the home it runs with: a sandboxed one's, which every sandboxed
    // session can write, is never read for one that isn't
    let c = if session_get(s, "sandbox").as_deref() == Some("on") {
        format!("{}/claude/.claude", sandbox_homes())
    } else {
        claude_config()
    };
    let mut f = claude_transcript_in(&c, &id)?;
    // Claude can carry on in another transcript (/clear, /resume): a newer
    // one in the same folder whose derived-from header names this id. Keyed
    // on both the folder's stat (so creating a new file on /clear triggers a
    // scan even while the old file stays untouched) and this file's state
    // (follow_seen), and remembered as the session's id.
    let folder = f.rsplit_once('/').map_or(f.as_str(), |(a, _)| a).to_string();
    let dir_state = std::fs::metadata(&folder)
        .map(|m| format!("{}:{}:{}", m.mtime(), m.mtime_nsec(), m.len()))
        .unwrap_or_default();
    let mt = size_time(&f).unwrap_or_default();
    let state = format!("{dir_state}|{mt}");
    let seen = get_or(s, "follow_seen", "");
    if seen != state {
        let (next_f, next_id, saw_empty) = follow_derived_in_folder(&folder, &f, &id);
        if next_id != id {
            // its hooks keep the id they were started with (hook_id)
            let mut updates: Vec<(&str, &str)> = Vec::new();
            if session_get(s, "hook_id").is_none() {
                updates.push(("hook_id", &id));
            }
            updates.push(("id", &next_id));
            updates.push(("follow_seen", ""));
            let _ = session_set_many(s, &updates);
            f = next_f;
        } else if !saw_empty {
            let _ = session_set(s, "follow_seen", &state);
        }
    }
    let mut files = vec![f.clone()];
    let base = f.strip_suffix(".jsonl").unwrap_or(&f);
    for t in common::matches(&format!("{base}/subagents"), "*.jsonl") {
        if common::is_file(&t) && !common::is_link(&t) {
            files.push(t);
        }
    }
    // Kept in a cache, keyed by the files' sizes and times: a session at
    // rest costs nothing, and one over 16 MB is counted again at most
    // every 15 seconds while it grows.
    let x = common::env_str("XDG_CACHE_HOME");
    let cache = format!("{}/pulsar/usage", if x.is_empty() { format!("{}/.cache", common::home()) } else { x });
    let cf = format!("{cache}/{s}.json");
    let mut sig = format!("{f} ");
    for t in &files {
        if let Some(st) = size_time(t) {
            sig.push_str(&st);
            sig.push(' ');
        }
    }
    if common::is_file(&cf) {
        if let Ok(b) = std::fs::read(&cf) {
            // the first line, if it ends in a newline
            if let Some(nl) = b.iter().position(|&c| c == b'\n') {
                let line = String::from_utf8_lossy(&b[..nl].iter().copied().filter(|&c| c != 0).collect::<Vec<u8>>())
                    .into_owned();
                let hit = line == sig || {
                    std::fs::metadata(&f).map_or(false, |m| m.len() > 16000000)
                        && line.split(' ').next().unwrap_or(&line) == f
                        && {
                            let age = common::number(&now_secs())
                                - std::fs::metadata(&cf).map(|m| m.mtime()).unwrap_or(0);
                            age < 15
                        }
                };
                if hit {
                    // the lines after the first, the empty ones left out
                    let rest = &b[nl + 1..];
                    let rest = rest.strip_suffix(b"\n").unwrap_or(rest);
                    let kept: Vec<&[u8]> = rest.split(|&c| c == b'\n').filter(|l| !l.is_empty()).collect();
                    if kept.is_empty() {
                        return None;
                    }
                    return Some(run::trimmed(&kept.join(&b'\n')));
                }
            }
        }
    }
    let out_ = session_usage_count(&f, &files).unwrap_or_default();
    // kept for the next time, if it can be
    if let Err(e) = std::fs::create_dir_all(&cache) {
        eprintln!("pulsar: {cache}: {e}");
    } else {
        let tmp = format!("{cf}.{}", std::process::id());
        if std::fs::write(&tmp, format!("{sig}\n{out_}\n")).is_ok() {
            let _ = std::fs::rename(&tmp, &cf);
        }
    }
    if out_.is_empty() {
        return None;
    }
    Some(out_)
}

/// Up to `max_bytes` from the start of a plain file, or None when it can't
/// be opened and read in `secs` seconds (the read is left behind in its
/// thread).
fn read_head_within(path: &str, max_bytes: u64, secs: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let (tx, rx) = std::sync::mpsc::channel();
    let p = path.to_string();
    std::thread::spawn(move || {
        let res = pulsar_core::safe_fs::open_regular(&p).and_then(|mut f| {
            let mut buf = Vec::new();
            (&mut f).take(max_bytes).read_to_end(&mut buf)?;
            Ok(buf)
        });
        let _ = tx.send(res.ok());
    });
    rx.recv_timeout(std::time::Duration::from_secs(secs)).ok().flatten()
}

/// session_usage_count <main transcript> <all transcripts>: the numbers.
/// Read through safe_fs: a sandboxed Claude writes these as it runs, and a
/// FIFO swapped in for one would hang the read.
fn session_usage_count(f: &str, files: &[String]) -> Option<String> {
    // its permission mode as it stands: Claude writes it down when it changes
    let b1 = pulsar_core::safe_fs::read_regular(f, None).unwrap_or_default();
    let mut mode = usage_json::mode(&b1).unwrap_or_default();
    if !mode.bytes().all(|b| b.is_ascii_alphabetic()) {
        mode.clear();
    }
    // every transcript that is a plain file, one after another
    let mut all = Vec::new();
    for t in files {
        if let Ok(b) = pulsar_core::safe_fs::read_regular(t, None) {
            all.extend(b);
        }
    }
    usage_json::sum(&all, &mode)
}

/// A session's usage out of its transcripts: its permission mode, a row
/// for each of the assistant's answers, and their sum. A transcript is
/// JSON values one after another. A value of the wrong shape fails the
/// whole reading (no mode, no usage), null and false count as no value
/// where a default is given, and an object keeps its keys in the order
/// they came. These are crate::jv's conventions.
mod usage_json {
    use serde_json::Value;
    use std::cmp::Ordering;
    use std::collections::HashMap;

    /// Every value of the text, or None where one does not parse (a last
    /// line still being written).
    fn values(b: &[u8]) -> Option<Vec<Value>> {
        let text = String::from_utf8_lossy(b);
        let mut out = Vec::new();
        for v in serde_json::Deserializer::from_str(&text).into_iter::<Value>() {
            out.push(v.ok()?);
        }
        Some(out)
    }

    /// A key's value: null of null and of a missing key, None of what has
    /// no keys.
    fn key<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
        const NULL: Value = Value::Null;
        match v {
            Value::Null => Some(&NULL),
            Value::Object(o) => Some(o.get(k).unwrap_or(&NULL)),
            _ => None,
        }
    }

    /// `a`, or `b` where `a` is null or false.
    fn alt(a: &Value, b: Value) -> Value {
        match a {
            Value::Null | Value::Bool(false) => b,
            _ => a.clone(),
        }
    }

    fn truthy(v: &Value) -> bool {
        !matches!(v, Value::Null | Value::Bool(false))
    }

    /// The order of two values: by kind, then by value (arrays and
    /// objects, which no row holds, count as equal among themselves).
    fn cmp(a: &Value, b: &Value) -> Ordering {
        fn kind(v: &Value) -> u8 {
            match v {
                Value::Null => 0,
                Value::Bool(false) => 1,
                Value::Bool(true) => 2,
                Value::Number(_) => 3,
                Value::String(_) => 4,
                Value::Array(_) => 5,
                Value::Object(_) => 6,
            }
        }
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => {
                x.as_f64().unwrap_or(0.0).partial_cmp(&y.as_f64().unwrap_or(0.0)).unwrap_or(Ordering::Equal)
            }
            (Value::String(x), Value::String(y)) => x.as_bytes().cmp(y.as_bytes()),
            _ => kind(a).cmp(&kind(b)),
        }
    }

    /// The permission mode a transcript last wrote down: the
    /// permissionMode of its last "permission-mode" value that holds one
    /// as text. Of a mode with a newline in it, the last line.
    pub fn mode(b: &[u8]) -> Option<String> {
        let mut last = None;
        for v in values(b)? {
            if key(&v, "type")?.as_str() == Some("permission-mode") {
                if let Some(s) = key(&v, "permissionMode")?.as_str() {
                    last = Some(s.to_string());
                }
            }
        }
        // a mode with a newline in it is its last line
        last.map(|s| s.rsplit('\n').next().unwrap_or("").to_string())
    }

    /// A value as a number to add up; None where it is no number.
    fn num(v: &Value) -> Option<f64> {
        v.as_f64()
    }

    fn shown(n: f64) -> Value {
        if n.fract() == 0.0 && n.abs() < 9.0e15 {
            Value::from(n as i64)
        } else {
            Value::from(n)
        }
    }

    /// The usage of a transcript's answers, as one line of JSON; None
    /// where there is none (nothing to count, or a value of the wrong
    /// shape).
    pub fn sum(b: &[u8], mode: &str) -> Option<String> {
        // id -> the row of its answer with the most output tokens (a
        // streamed answer is written more than once), in the order the
        // ids first came
        let mut rows: Vec<[Value; 8]> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        for v in values(b)? {
            if key(&v, "type")?.as_str() != Some("assistant") {
                continue;
            }
            let m = key(&v, "message")?;
            let u = key(m, "usage")?;
            if u.is_null() {
                continue;
            }
            let id = key(m, "id")?;
            if id.is_null() {
                continue;
            }
            let model = key(m, "model")?;
            if model.as_str() == Some("<synthetic>") {
                continue;
            }
            let row = [
                id.clone(),
                alt(key(&v, "isSidechain")?, Value::Bool(false)),
                alt(model, Value::from("")),
                alt(key(&v, "timestamp")?, Value::from("")),
                alt(key(u, "input_tokens")?, Value::from(0)),
                alt(key(u, "cache_creation_input_tokens")?, Value::from(0)),
                alt(key(u, "cache_read_input_tokens")?, Value::from(0)),
                alt(key(u, "output_tokens")?, Value::from(0)),
            ];
            // an id that is no string fails the reading
            let k = row[0].as_str()?.to_string();
            match at.get(&k) {
                Some(&i) => {
                    if cmp(&row[7], &rows[i][7]) == Ordering::Greater {
                        rows[i] = row;
                    }
                }
                None => {
                    at.insert(k, rows.len());
                    rows.push(row);
                }
            }
        }
        if rows.is_empty() {
            return None;
        }
        // max_by(.[3]) of the main thread's: the last of equals
        let mut last: Option<&[Value; 8]> = None;
        for r in rows.iter().filter(|r| !truthy(&r[1])) {
            if last.is_none_or(|l| cmp(&r[3], &l[3]) != Ordering::Less) {
                last = Some(r);
            }
        }
        let read3 = |r: &[Value; 8]| Some(num(&r[4])? + num(&r[5])? + num(&r[6])?);
        let mut read = 0.0;
        let mut cached = 0.0;
        let mut written = 0.0;
        for r in &rows {
            read += read3(r)?;
            cached += num(&r[6])?;
            written += num(&r[7])?;
        }
        let mut o = serde_json::Map::new();
        o.insert("model".into(), last.map(|l| l[2].clone()).unwrap_or_else(|| Value::from("")));
        o.insert("requests".into(), Value::from(rows.iter().filter(|r| !truthy(&r[1])).count()));
        o.insert("subagent_requests".into(), Value::from(rows.iter().filter(|r| truthy(&r[1])).count()));
        o.insert("context".into(), match last {
            Some(l) => shown(read3(l)?),
            None => Value::from(0),
        });
        o.insert("read".into(), shown(read));
        o.insert("read_cached".into(), shown(cached));
        o.insert("written".into(), shown(written));
        if !mode.is_empty() {
            o.insert("mode".into(), Value::from(mode));
        }
        serde_json::to_string(&Value::Object(o)).ok()
    }

    /// Each expectation is what jq 1.8.2 printed for the same text
    /// (2026-12-04).
    #[cfg(test)]
    mod tests {
        use super::{mode, sum};

        const A: &str = r#"{"type":"permission-mode","permissionMode":"plan"}
{"type":"assistant","timestamp":"2026-12-04T10:00:00Z","message":{"id":"m2","model":"claude-x","usage":{"input_tokens":5,"cache_creation_input_tokens":7,"cache_read_input_tokens":11,"output_tokens":1}}}
{"type":"assistant","timestamp":"2026-12-04T10:00:00Z","message":{"id":"m1","model":"claude-y","usage":{"input_tokens":2,"cache_read_input_tokens":3,"output_tokens":4}}}
{"type":"assistant","timestamp":"2026-12-04T10:00:01Z","message":{"id":"m2","model":"claude-x","usage":{"input_tokens":5,"cache_creation_input_tokens":7,"cache_read_input_tokens":11,"output_tokens":9}}}
{"type":"assistant","timestamp":"2026-12-04T09:00:00Z","message":{"id":"m2","model":"claude-old","usage":{"input_tokens":50,"output_tokens":9}}}
{"type":"assistant","isSidechain":true,"timestamp":"2026-12-04T11:00:00Z","message":{"id":"s1","model":"claude-sub","usage":{"input_tokens":100,"output_tokens":20}}}
{"type":"assistant","message":{"id":"x","model":"<synthetic>","usage":{"input_tokens":1000}}}
{"type":"assistant","message":{"id":null,"usage":{"input_tokens":1000}}}
{"type":"assistant","isSidechain":false,"message":{"id":"m3","usage":{"output_tokens":null}}}
{"type":"user","message":"hello"}
null
{"type":"permission-mode","permissionMode":"acceptEdits"}
{"type":"permission-mode","permissionMode":7}
"#;

        fn without(text: &str, what: &str) -> String {
            text.lines().filter(|l| !l.contains(what)).map(|l| format!("{l}\n")).collect()
        }

        #[test]
        fn a_streamed_answer_counts_once_and_the_last_main_answer_gives_the_model_and_context() {
            assert_eq!(mode(A.as_bytes()).as_deref(), Some("acceptEdits"));
            assert_eq!(
                sum(A.as_bytes(), "acceptEdits").as_deref(),
                Some(r#"{"model":"claude-x","requests":3,"subagent_requests":1,"context":23,"read":128,"read_cached":14,"written":33,"mode":"acceptEdits"}"#)
            );
            assert_eq!(
                sum(A.as_bytes(), "").as_deref(),
                Some(r#"{"model":"claude-x","requests":3,"subagent_requests":1,"context":23,"read":128,"read_cached":14,"written":33}"#)
            );
        }

        #[test]
        fn subagents_alone_have_no_model_and_no_context() {
            let t = without(&without(&without(A, r#""m1""#), r#""m2""#), r#""m3""#);
            assert_eq!(
                sum(t.as_bytes(), "").as_deref(),
                Some(r#"{"model":"","requests":0,"subagent_requests":1,"context":0,"read":100,"read_cached":0,"written":20}"#)
            );
        }

        #[test]
        fn a_line_still_being_written_or_a_value_with_no_keys_is_no_mode_and_no_usage() {
            let cut = format!("{A}{}", r#"{"type":"assis"#);
            assert_eq!(mode(cut.as_bytes()), None);
            assert_eq!(sum(cut.as_bytes(), ""), None);
            let text = format!("{A}{}\n", r#""text""#);
            assert_eq!(mode(text.as_bytes()), None);
            assert_eq!(sum(text.as_bytes(), ""), None);
        }

        #[test]
        fn no_answers_is_no_usage() {
            let t = without(A, "assistant");
            assert_eq!(mode(t.as_bytes()).as_deref(), Some("acceptEdits"));
            assert_eq!(sum(t.as_bytes(), ""), None);
        }
    }
}

/// pulsar agent usage <session> [--json]
pub fn agent_usage(json: bool, args: &[String]) -> ! {
    match usage(json, args) {
        Ok(()) => common::exit(0),
        Err(c) => common::exit(c),
    }
}

fn usage(json: bool, a: &[String]) -> R<()> {
    let s = a.first().cloned().unwrap_or_default();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err(fail(USAGE_USAGE));
    }
    if a.len() != 1 {
        return Err(fail(USAGE_USAGE));
    }
    let Some(agent) = session_get(&s, "agent") else {
        return Err(fail(&format!("no session called {s} (pulsar agent sessions)")));
    };
    if agent != "claude" {
        return Err(fail(&format!("{s} runs {agent}; usage is read from Claude Code's transcripts only")));
    }
    let Some(u) = session_usage(&s) else {
        return Err(fail(&format!("{s} has no conversation on disk yet")));
    };
    if json {
        out(&format!("{u}\n"));
        return Ok(());
    }
    out(&format!("{s}  {}\n", usage_field(&u, "model")));
    out(&format!("  context now  {} tokens\n", tokens(&u, "context")));
    out(&format!("  requests     {}", usage_field(&u, "requests")));
    if usage_field(&u, "subagent_requests") != "0" {
        out(&format!(", and {} by subagents", usage_field(&u, "subagent_requests")));
    }
    let read = tokens(&u, "read");
    let cached = tokens(&u, "read_cached");
    out(&format!("\n  read         {read} tokens ({cached} of them from the cache)\n"));
    out(&format!("  written      {} tokens\n", tokens(&u, "written")));
    Ok(())
}

// ---------------------------------------------------------------------------
// agent sessions
// ---------------------------------------------------------------------------

/// pulsar agent sessions [...]
pub fn agent_sessions(json: bool, args: &[String]) -> ! {
    let mut cx = Cx { json, sub: false, buf: Vec::new() };
    match sessions(&mut cx, args) {
        Ok(()) => common::exit(0),
        Err(c) => common::exit(c),
    }
}

fn bad_name(s: &str) -> bool {
    s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn sessions(cx: &mut Cx, a: &[String]) -> R<()> {
    let first = a.first().map(String::as_str).unwrap_or("");
    match first {
        "-h" | "--help" => {
            cx.say(&format!("{USAGE}\n"));
            return Ok(());
        }
        "--kill" | "--forget" | "--archive" | "--unarchive" | "--title" => {
            if a.len() != if first == "--title" { 3 } else { 2 } {
                return Err(fail(USAGE));
            }
            if bad_name(&a[1]) {
                return Err(fail(&format!("not a session name: '{}'", a[1])));
            }
        }
        "--tidy" => {
            match (a.len(), a.get(1).map(String::as_str).unwrap_or("")) {
                (1, "") => {}
                (3, "--days") => {
                    if a[2].is_empty() || !a[2].bytes().all(|b| b.is_ascii_digit()) {
                        return Err(fail("--days wants a number of days"));
                    }
                }
                _ => return Err(fail(USAGE)),
            }
            let days = if a.len() == 3 { a[2].clone() } else { common::env_or("PULSAR_SESSION_TIDY_DAYS", "7") };
            return tidy(cx, &days);
        }
        "" if a.is_empty() => {}
        _ => return Err(fail(USAGE)),
    }
    let name = a.get(1).cloned().unwrap_or_default();
    let running = common::have("tmux") && atmux_running(&name);
    match first {
        "--archive" => {
            if !common::exists(&record(&name)) {
                return Err(fail(&format!("no session called {name}")));
            }
            // an archived session is one that is done with: it stops
            if running {
                cx.chk(atmux_end(&name))?;
            }
            let at = now_secs();
            chk_set(cx, session_set(&name, "archived", &at))?;
            if cx.json {
                // a date that is no JSON is status 2
                let Some(a) = crate::jv::value(at.as_bytes()) else { return cx.chk(2) };
                cx.say(&format!("{}\n", crate::jv::compact(&crate::jv::json!({"name": name, "archived": a}))));
            } else {
                cx.say(&format!(
                    "archived {name}{}; its files, worktree and undo snapshots stay (pulsar agent sessions --unarchive {name})\n",
                    if running { " and ended it" } else { "" }
                ));
            }
            Ok(())
        }
        "--unarchive" => {
            if !common::exists(&record(&name)) {
                return Err(fail(&format!("no session called {name}")));
            }
            chk_set(cx, session_set(&name, "archived", ""))?;
            if cx.json {
                cx.say(&format!("{}\n", crate::jv::compact(&crate::jv::json!({"name": name, "archived": null}))));
            } else {
                cx.say(&format!("unarchived {name}\n"));
            }
            Ok(())
        }
        "--title" => {
            if !common::exists(&record(&name)) {
                return Err(fail(&format!("no session called {name}")));
            }
            if cx.json {
                return Err(fail("'agent sessions --title' has no --json output"));
            }
            // a new name is a new face: the app draws the session's icon from
            // this seed when there is one (else from its name)
            let was = get_or(&name, "title", "");
            chk_set(cx, session_set(&name, "title", &a[2]))?;
            if get_or(&name, "title", "") != was {
                let r = random_bytes(4);
                let seed = format!("{:08x}", u32::from_ne_bytes([r[0], r[1], r[2], r[3]]));
                chk_set(cx, session_set(&name, "icon", &format!("{name}:{seed}")))?;
            }
            if !a[2].is_empty() {
                let t = get_or(&name, "title", "");
                cx.say(&format!("{name} is titled: {t}\n"));
            } else {
                cx.say(&format!("{name} has no title\n"));
            }
            Ok(())
        }
        "--kill" => {
            if !running {
                return Err(fail(&format!("{name} is not running")));
            }
            cx.chk(atmux_end(&name))?;
            if get_or(&name, "agent", "") == "claude" {
                cx.say(&format!("ended {name}; pulsar agent attach {name} brings it back on the same conversation\n"));
            } else {
                cx.say(&format!("ended {name}; pulsar agent attach {name} starts it again\n"));
            }
            Ok(())
        }
        "--forget" => forget(cx, &name, running),
        _ => list(cx),
    }
}

/// session_set's result as a step: a failure ends the run, except in a
/// `sub` run.
fn chk_set(cx: &Cx, r: R<()>) -> R<()> {
    match r {
        Ok(()) => Ok(()),
        Err(c) => cx.chk(c),
    }
}

/// A command's status, and its stdout and stderr through one pipe, as
/// they came.
fn capture_both(prog: &str, args: &[&str]) -> (i32, Vec<u8>) {
    use std::io::Read;
    common::flush();
    let Ok((mut r, w)) = std::io::pipe() else { return (1, Vec::new()) };
    let Ok(w2) = w.try_clone() else { return (1, Vec::new()) };
    let child = {
        let mut c = std::process::Command::new(prog);
        c.args(args).stdout(w).stderr(w2);
        let ch = c.spawn();
        drop(c);
        ch
    };
    let mut child = match child {
        Ok(ch) => ch,
        Err(e) => {
            let (why, st) = run::not_started_words(std::ffi::OsStr::new(prog), &e);
            let msg = format!("{why}\n");
            return (st, msg.into_bytes());
        }
    };
    let mut o = Vec::new();
    let _ = r.read_to_end(&mut o);
    let st = child.wait().map(run::code).unwrap_or(1);
    (st, o)
}

fn forget(cx: &mut Cx, n: &str, running: bool) -> R<()> {
    if running {
        return Err(fail(&format!("{n} is running; end it first (pulsar agent sessions --kill {n})")));
    }
    let rec = record(n);
    if !common::exists(&rec) {
        return Err(fail(&format!("no session called {n}")));
    }
    let repo = get_or(n, "repo", "");
    let dir = get_or(n, "dir", "");
    // the snapshots, so a later session of this name starts clean; a
    // worktree's are in its repository's refs, gone folder or not
    let top = if let Some(t) = session_top(n) {
        t
    } else if !repo.is_empty() && common::is_dir(&repo) {
        undo_top(&repo).unwrap_or_default()
    } else {
        String::new()
    };
    let mut snaps = "none";
    if !top.is_empty() {
        let (a, b, c) = (format!("refs/pulsar/undo/{n}/"), format!("refs/pulsar/undone/{n}/"), format!("refs/pulsar/turn/{n}/"));
        let refs = match ugit(&top, &["for-each-ref", "--format=%(refname)", &a, &b, &c]) {
            Some(mut g) => run::capture(&mut g, None, false).1,
            None => Vec::new(),
        };
        for r in complete_lines(&refs) {
            let st = match ugit(&top, &["update-ref", "-d", &r]) {
                Some(mut g) => run::status(&mut g),
                None => 128,
            };
            cx.chk(st)?;
        }
        snaps = "dropped";
    } else if !dir.is_empty() && !common::is_dir(&dir) {
        snaps = "left";
    }
    let (mut wt, mut why) = ("none", String::new());
    if !repo.is_empty() && common::is_dir(&dir) {
        // never forced: what is in it might be the only copy. git's own
        // refusal is the reason, so it is passed on as it is.
        let (st, o) = capture_both("git", &["-C", &repo, "worktree", "remove", &dir]);
        if st == 0 {
            wt = "removed";
        } else {
            wt = "kept";
            let w = run::trimmed(&o);
            // the lines that are not blank, joined with ";", and then a
            // space after every ";"
            let lines: Vec<&str> = w
                .split('\n')
                .filter(|l| !l.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\x0b' | '\x0c')))
                .collect();
            why = lines.join(";").replace(';', "; ");
        }
    }
    if let Err(e) = std::fs::remove_file(&rec) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("pulsar: {rec}: {e}");
            cx.chk(1)?;
        }
    }
    // its scratch folder: made for leftovers, so it goes whole
    let scratch_root = crate::disk::agent_scratch();
    let scratch = format!("{scratch_root}/{n}");
    let mut freed = "0".to_string();
    if common::is_dir(&scratch) {
        // its size in bytes, as du counts it; 0 where du fails
        let (st, o) = run::capture(Command::new("du").args(["-sb", &scratch]), None, true);
        freed = if st == 0 {
            let t = String::from_utf8_lossy(&o).into_owned();
            let cut: Vec<&str> = records(&t).into_iter().map(|l| l.split('\t').next().unwrap_or("")).collect();
            run::trimmed(cut.join("\n").as_bytes())
        } else {
            "0".into()
        };
        common::remove_inside(&scratch, &scratch_root);
    }
    let freed_or0 = if freed.is_empty() { "0".to_string() } else { freed.clone() };
    // --json: what was left behind, for Pulsar Settings to say so
    if cx.json {
        let Some(f) = crate::jv::value(freed_or0.as_bytes()) else { return cx.chk(2) };
        cx.say(&format!(
            "{}\n",
            crate::jv::compact(&crate::jv::json!({"name": n, "snapshots": snaps, "worktree": wt, "dir": dir, "reason": why, "scratch_freed": f}))
        ));
        return Ok(());
    }
    // said for a size that isn't 0, and for one that is no number
    if common::int(&freed_or0).map_or(true, |v| v != 0) {
        let hb = common::human_bytes(&freed);
        cx.say(&format!("deleted its scratch folder ({hb})\n"));
    }
    if snaps == "left" {
        cx.say(&format!(
            "note: {} is gone, so its undo snapshots could not be dropped; if it was in a git repository, git for-each-ref refs/pulsar/undo/{n}/ refs/pulsar/undone/{n}/ there lists them (git update-ref -d each)\n",
            common::tilde(&dir)
        ));
    }
    match wt {
        "removed" => cx.say(&format!("removed the worktree {}; the branch {n} stays\n", common::tilde(&dir))),
        "kept" => {
            if !why.is_empty() {
                cx.say(&format!("kept the worktree {}; git worktree remove said: {why}\n", common::tilde(&dir)));
            } else {
                cx.say(&format!("kept the worktree {}; git worktree remove failed and gave no reason\n", common::tilde(&dir)));
            }
        }
        _ => {}
    }
    cx.say(&format!("forgot {n} (the agent's own history is not touched)\n"));
    Ok(())
}

/// Archived sessions older than this many days are forgotten by --tidy (the
/// Agents app runs it at each start). --forget's rules hold: a worktree
/// with work in it stays, and so does every branch.
fn tidy(cx: &mut Cx, days: &str) -> R<()> {
    let now = now_secs();
    let mut gone: Vec<String> = Vec::new();
    // read at the first archived session: with none, nothing is said
    let mut days_v = None;
    let mut days_of = || -> i64 {
        *days_v.get_or_insert_with(|| match common::int(&days) {
            Some(d) => d,
            None => common::die(&format!("{days}: not a number of days")),
        })
    };
    for f in common::matches(&sessions_dir(), "*.session") {
        if !common::exists(&f) {
            continue;
        }
        let n = name_of(&f, ".session");
        let Some(at) = session_get(&n, "archived") else { continue };
        if at.is_empty() || !at.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        // archived for at least `days` days; a days that is no number
        // ends the run here, at the first archived session
        let age = common::number(&now).wrapping_sub(common::number(&at));
        if age < days_of().wrapping_mul(86400) {
            continue;
        }
        if common::have("tmux") && atmux_running(&n) {
            continue;
        }
        // forgotten as --json forgets it, what that prints kept; one
        // that fails is passed over
        let mut sub = Cx { json: true, sub: true, buf: Vec::new() };
        if sessions(&mut sub, &["--forget".into(), n.clone()]).is_err() {
            continue;
        }
        gone.push(run::trimmed(&sub.buf));
    }
    if cx.json {
        // the objects each forget printed, as one list
        let mut all = Vec::new();
        for g in &gone {
            match crate::jv::values(g.as_bytes()) {
                Some(v) => all.extend(v),
                None => return cx.chk(2),
            }
        }
        cx.say(&format!("{}\n", crate::jv::compact(&crate::jv::Value::Array(all))));
        return Ok(());
    }
    for g in &gone {
        let Some(vals) = crate::jv::values(g.as_bytes()) else { return cx.chk(2) };
        for v in &vals {
            let f = |k: &str| crate::jv::key(v, k).map(crate::jv::raw);
            let (Some(name), Some(wt), Some(dir), Some(reason)) = (f("name"), crate::jv::key(v, "worktree"), f("dir"), f("reason")) else {
                return cx.chk(5);
            };
            let kept = if wt.as_str() == Some("kept") {
                format!("; kept its worktree {dir} (git worktree remove said: {reason})")
            } else {
                String::new()
            };
            cx.say(&format!("forgot {name}{kept}\n"));
        }
    }
    Ok(())
}

/// The live sessions (not the app's views), each with its "waiting" as it
/// stands: a Codex or agy session's (alert_now), a Claude or Codex one at
/// its prompt with nothing to say so (agent_quiet).
fn live_rows() -> String {
    if !common::have("tmux") {
        return String::new();
    }
    let (st, o) = run::capture(&mut atmux(&["list-sessions", "-F", LIVE_FMT]), None, true);
    if st != 0 {
        return String::new();
    }
    let text = String::from_utf8_lossy(&o).into_owned();
    let kept: Vec<&str> =
        records(&text).into_iter().filter(|l| !l.split('\t').next().unwrap_or("").contains('~')).collect();
    let live = run::trimmed(kept.join("\n").as_bytes());
    let mut rows = Vec::new();
    for line in live.split('\n') {
        let f = tab_fields(line, 7);
        let (ln, lc, la, mut lal, le, mut ls, lst) = (&f[0], &f[1], &f[2], f[3].clone(), &f[4], f[5].clone(), &f[6]);
        if ln.is_empty() {
            continue;
        }
        if lal != "-" {
            lal = alert_now(ln);
            if lal.is_empty() {
                lal = "-".into();
                if get_or(ln, "agent", "") == "claude" {
                    // answered just now (alert_now)
                    ls = now_secs();
                }
            }
        }
        // (one that says what it does needs no guess)
        if lal == "-" && le == "-" && (lst.is_empty() || lst == "-") {
            lal = agent_quiet(ln, &get_or(ln, "agent", "")).unwrap_or_else(|| "-".into());
            if lal != "-" {
                // agent_quiet said since when: read with the next list
                ls = "-".into();
            }
        }
        rows.push(format!("{ln}\t{lc}\t{la}\t{lal}\t{le}\t{ls}"));
    }
    run::trimmed(rows.join("\n").as_bytes())
}

fn list(cx: &mut Cx) -> R<()> {
    let live = live_rows();
    // the live ones (each row's first field) and the recorded ones (the
    // records' names), the empty ones left out, once each. sort, the
    // command, puts them in the order of the user's locale, which is the
    // order the list has always printed in
    let mut input = String::new();
    for l in live.split('\n') {
        let f = l.split('\t').next().unwrap_or("");
        if !f.is_empty() {
            input.push_str(f);
            input.push('\n');
        }
    }
    for f in common::matches(&sessions_dir(), "*.session") {
        if common::exists(&f) {
            let b = name_of(&f, ".session");
            if !b.is_empty() {
                input.push_str(&b);
                input.push('\n');
            }
        }
    }
    let names = run::text(std::process::Command::new("sort").arg("-u"), Some(input.as_bytes()), false).1;
    if cx.json {
        // a session that can't be read is left out and named, and the others
        // are listed. git that can't be started is said once, every session
        // is listed, and its status is the list's
        let mut objs = Vec::new();
        let mut no_git = 0;
        for n in names.split('\n') {
            if n.is_empty() {
                continue;
            }
            match session_json(n, &rows_of(&live, n), &mut no_git) {
                Ok(b) => objs.extend_from_slice(&b),
                Err(_) => eprintln!("pulsar: the session {n} was left out of the list"),
            }
        }
        // the sessions' objects as one list
        let st = match crate::jv::values(&objs) {
            Some(all) => {
                cx.say(&format!("{}\n", crate::jv::pretty(&crate::jv::Value::Array(all))));
                no_git
            }
            None => 2,
        };
        return cx.chk(st);
    }
    if names.is_empty() {
        cx.say("no agent sessions  (pulsar agent run <name> --tmux <session>)\n");
        return Ok(());
    }
    let now = now_secs();
    cx.say(&format!(
        "{} {} {} {} {} {}\n",
        pad("NAME", 16),
        pad("AGENT", 9),
        pad("STATE", 8),
        pad("SINCE", 8),
        pad("CONTEXT", 8),
        "FOLDER"
    ));
    for n in names.split('\n') {
        let row = rows_of(&live, n);
        let agent = get_or(n, "agent", "-");
        let dir = get_or(n, "dir", "-");
        let (mut state, mut since, mut ctx) = ("ended".to_string(), "-".to_string(), "-".to_string());
        if !row.is_empty() {
            let f = tab_fields(row.split('\n').next().unwrap_or(""), 6);
            since = age_words(common::number(&now).wrapping_sub(common::number(&f[1])));
            state = if f[3].is_empty() || f[3] == "-" { "running".into() } else { "waiting".into() };
        }
        if agent == "claude" {
            if let Some(u) = session_usage(n) {
                ctx = tokens(&u, "context");
            }
        }
        cx.say(&format!(
            "{} {} {} {} {} {}\n",
            pad(n, 16),
            pad(&agent, 9),
            pad(&state, 8),
            pad(&since, 8),
            pad(&ctx, 8),
            common::tilde(&dir)
        ));
    }
    Ok(())
}

/// agent_session_json: one session, as `agent sessions --json` lists it,
/// from its record and its tmux row (empty when it isn't live). A failed
/// command gives its status, and nothing more. `no_git` is the status of
/// a git that could not be started (126, 127), 0 until then: the session
/// is listed with no snapshots counted, and git is not tried again.
fn session_json(n: &str, row: &str, no_git: &mut i32) -> R<Vec<u8>> {
    let (mut created, mut activity, mut alert, mut exited) = (String::new(), String::new(), String::new(), String::new());
    let mut since = String::new();
    if !row.is_empty() {
        let f = tab_fields(row.split('\n').next().unwrap_or(""), 6);
        created = f[1].clone();
        activity = f[2].clone();
        alert = f[3].clone();
        exited = f[4].clone();
        since = f[5].clone();
    }
    if since == "-" {
        since.clear();
    }
    if alert == "-" {
        alert.clear();
    }
    if exited == "-" {
        exited.clear();
    }
    let dir = get_or(n, "dir", "");
    let repo = get_or(n, "repo", "");
    let agent = get_or(n, "agent", "");
    let mut conv = get_or(n, "id", "");
    let mut top = String::new();
    let mut snaps = "0".to_string();
    if let Some(t) = session_top(n) {
        top = t;
        // how many snapshots of its start the repository holds
        let r = format!("refs/pulsar/undo/{n}/");
        // a folder whose repository is gone (deleted or moved after the
        // session) holds none, and the session is still listed: failing here
        // took every session with it, and both apps read that as the whole
        // machine not answering (talos, 2026-12-31)
        if *no_git == 0 && pulsar_core::git::ugit_dirs(&top).is_some() {
            let (st, o) = match ugit(&top, &["for-each-ref", "--format=x", &r]) {
                Some(mut g) => run::capture(&mut g, None, false),
                None => (128, Vec::new()),
            };
            match st {
                0 => snaps = o.iter().filter(|&&c| c == b'\n').count().to_string(),
                126 | 127 => *no_git = st,
                // git said why
                _ => {}
            }
        }
    }
    // the project it belongs to: a worktree's repository, else its checkout
    let project = if !repo.is_empty() {
        repo.clone()
    } else if !top.is_empty() {
        top.clone()
    } else {
        dir.clone()
    };
    // while it runs: the conversation its agy has open, if that's another
    // (agy moved on by itself, or you switched to it there)
    if agent == "agy" && !row.is_empty() {
        if let Some(live) = agy_live_conversation(n) {
            if live != conv {
                conv = live;
                session_set(n, "id", &conv)?;
                session_set(n, "agy_before", "")?;
            }
        }
    }
    // agy names its conversation itself; while this session runs it is the
    // last one in its folder. Not while the folder's cache still names the
    // one it had before a fresh start.
    if agent == "agy" && conv.is_empty() && !row.is_empty() && !dir.is_empty() {
        if let Some(c) = agy_conversation(&get_or(n, "sandbox", "off"), &dir) {
            conv = c;
            if conv == get_or(n, "agy_before", "") {
                conv.clear();
            } else {
                session_set(n, "id", &conv)?;
                session_set(n, "agy_before", "")?;
            }
        }
    }
    let rec = record(n);
    let last = if !row.is_empty() {
        if activity.is_empty() { created.clone() } else { activity.clone() }
    } else if common::exists(&rec) {
        match std::fs::metadata(&rec) {
            Ok(m) => m.mtime().to_string(),
            Err(e) => {
                eprintln!("pulsar: {rec}: {e}");
                return Err(1);
            }
        }
    } else {
        String::new()
    };
    let u = session_usage(n).unwrap_or_else(|| "null".into());
    if agent == "claude" {
        conv = get_or(n, "id", "");
    }
    let (staged, queued) = staged_count(n);
    let live_flag = if row.is_empty() { "" } else { "1" };
    let archived = get_or(n, "archived", "");
    let title = get_or(n, "title", "");
    let sandbox = get_or(n, "sandbox", "");
    let icon = get_or(n, "icon", "");
    let account = agent_account(&agent, &get_or(n, "sandbox", "off"));
    use crate::jv::{self, json, Value};
    // "" is null; a number is tonumber's (its error is status 5), and
    // --argjson's text must be JSON (2)
    let text = |s: &str| if s.is_empty() { Value::Null } else { Value::from(s) };
    let num = |s: &str| -> Result<Value, i32> {
        if s.is_empty() {
            return Ok(Value::Null);
        }
        match serde_json::from_str::<Value>(s) {
            Ok(v) if v.is_number() && !s.starts_with(char::is_whitespace) && !s.ends_with(char::is_whitespace) => Ok(v),
            _ => {
                eprintln!("pulsar: {}: not a number", jv::compact(&Value::from(s)));
                Err(5)
            }
        }
    };
    let arg = |s: &str| jv::value(s.as_bytes()).ok_or(2);
    let (snaps_v, usage_v, staged_v) = (arg(&snaps)?, arg(&u)?, arg(&staged)?);
    let state = if live_flag.is_empty() {
        "ended"
    } else if !alert.is_empty() {
        "waiting"
    } else {
        "running"
    };
    let v = json!({
        "name": n, "agent": text(&agent), "state": state, "waiting_for": text(&alert),
        "started": num(&created)?, "since": num(&since)?, "dir": text(&dir), "worktree_of": text(&repo), "conversation": text(&conv),
        "snapshots": snaps_v, "usage": usage_v, "archived": num(&archived)?, "title": text(&title),
        "last_active": num(&last)?, "project": text(&project),
        "exited": if live_flag.is_empty() { Value::Null } else { num(&exited)? },
        "sandbox": text(&sandbox), "icon": text(&icon), "account": text(&account), "staged": staged_v,
        // of those, the ones that go in on their own
        "queued": queued,
        // this CLI takes the wheel keys (atmux_view): the app on another
        // machine may send them, with the mouse of its view off
        "view_wheel": "keys",
    });
    Ok(format!("{}\n", jv::compact(&v)).into_bytes())
}

/// Messages to a session that nobody has given it yet (agent send stages
/// them): the log's ids to it, less the ones it read and the deleted ones.
/// How many, and how many of them go in on their own: sent under Automatic
/// delivery, with it still on, to a session that isn't sandboxed.
fn staged_count(n: &str) -> (String, usize) {
    let dir = sessions_dir();
    let log = format!("{dir}/messages.log");
    let pat = format!("\"to\":\"{n}\"");
    if !common::is_file(&log) {
        return ("0".into(), 0);
    }
    let Ok(b) = std::fs::read(&log) else { return ("0".into(), 0) };
    let has = |l: &[u8]| l.windows(pat.len()).any(|w| w == pat.as_bytes());
    if !has(&b) {
        return ("0".into(), 0);
    }
    // the log's lines that hold the pattern
    let mut lines = Vec::new();
    for l in b.split_inclusive(|&c| c == b'\n') {
        if has(l) {
            lines.extend_from_slice(l);
            if !l.ends_with(b"\n") {
                lines.push(b'\n');
            }
        }
    }
    // of those, each line that is one JSON object to this session with
    // an id: its id
    let mut ids: Vec<u8> = Vec::new();
    let mut auto = std::collections::HashSet::new();
    for l in String::from_utf8_lossy(&lines).split('\n') {
        let Ok(v) = serde_json::from_str::<crate::jv::Value>(l) else { continue };
        let Some(o) = v.as_object() else { continue };
        if o.get("to").and_then(|t| t.as_str()) != Some(n) {
            continue;
        }
        if let Some(id) = o.get("id").filter(|i| crate::jv::truthy(i)) {
            if o.get("auto") == Some(&crate::jv::Value::Bool(true)) {
                auto.insert(crate::jv::raw(id).into_bytes());
            }
            ids.extend_from_slice(crate::jv::raw(id).as_bytes());
            ids.push(b'\n');
        }
    }
    // how many of those ids are neither read (<session>.read) nor in the
    // trash
    let mut pats = std::fs::read(format!("{dir}/{n}.read")).unwrap_or_default();
    let trash = format!("{dir}/messages.trash");
    if common::is_file(&trash) {
        if let Ok(t) = std::fs::read(&trash) {
            for l in String::from_utf8_lossy(&t).split('\n') {
                if let Some(id) = l.split([' ', '\t']).find(|w| !w.is_empty()) {
                    pats.extend_from_slice(id.as_bytes());
                    pats.push(b'\n');
                }
            }
        }
    }
    pats.extend_from_slice(b".\n");
    let pats: Vec<&[u8]> = {
        let t = pats.strip_suffix(b"\n").unwrap_or(&pats);
        t.split(|&c| c == b'\n').collect()
    };
    let ids_t = ids.strip_suffix(b"\n").unwrap_or(&ids);
    if ids.is_empty() {
        return ("0".into(), 0);
    }
    let left: Vec<&[u8]> = ids_t.split(|&c| c == b'\n').filter(|l| !pats.contains(l)).collect();
    let on_its_own = crate::messages::delivery_mode() == "automatic" && get_or(n, "sandbox", "") != "on";
    let queued = if on_its_own { left.iter().filter(|l| auto.contains(**l)).count() } else { 0 };
    (left.len().to_string(), queued)
}

#[cfg(test)]
mod record_tests {
    /// A write the disk refuses (/dev/full answers every write with ENOSPC)
    /// leaves the record as it was and no temp file behind.
    #[test]
    fn a_full_disk_leaves_the_record_as_it_was() {
        let d = std::env::temp_dir().join(format!("rec-full-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let rec = d.join("s.session");
        let tmp = d.join(".s.tmp");
        std::fs::write(&rec, "agent=claude\ndir=/x\n").unwrap();
        std::os::unix::fs::symlink("/dev/full", &tmp).unwrap();
        let r = super::replace_record(tmp.to_str().unwrap(), rec.to_str().unwrap(), b"agent=claude\n", None);
        assert_eq!(r, Err(1));
        assert_eq!(std::fs::read_to_string(&rec).unwrap(), "agent=claude\ndir=/x\n");
        assert!(std::fs::symlink_metadata(&tmp).is_err(), "temp left behind");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
