//! pulsar agent read / whoami / send / stage / inbox / messages / settings:
//! one session looking at, and talking to, another. What an agent reads is
//! the session's screen, scrollback included. What it sends goes into the
//! message log and the other session's inbox. Then the delivery setting
//! (delivery in agent.conf; Agents > Preferences) decides:
//!   human (Human-Driven, the default): that's all. Pulsar never types it
//!     into that agent's prompt, never wakes the agent with it and never
//!     hands it over from a hook. It reaches the agent only when you let it:
//!     Paste into prompt in the Agents app, or you telling the agent to read
//!     its inbox.
//!   automatic: it goes in on its own, labelled, at the end of the agent's
//!     turn: Claude's mail waiter or Stop hook, agy's Stop hook, or typed
//!     into Codex's and opencode's prompt when they sit at it after a turn
//!     and nobody is looking. Never on a permission question. A sandboxed
//!     session keeps its messages staged.
//! Every message is logged; one session may send another 10 in 10 minutes
//! (message_cap in agent.conf), and messages = off stops them.
//!
//!
//! Files are read and written here with std. The commands run are the ones
//! that act: tmux on the agents' server, flock on a lock file's descriptor
//! (opened at the lowest free number from 10, and left open for what runs
//! while the lock is held), hostname, id, base64 and ssh.
//!
//! What other parts of the CLI call: send (a message to a session on this
//! machine, as a function), agent_send (the command), whoami_sub,
//! delivery_mode and announce_mode (tmux.rs); conf_value, trashed_in and
//! prog (alerts/mail.rs, which does for the bell's hook what the delivery
//! here does, with its paths as bytes). From other groups, what these
//! commands use: sessions.rs's records and tmux server, sandbox.rs's
//! settings files, agents.rs's table and where an agent is installed, and
//! job.rs's job_get. A message to another machine goes through that
//! machine's own `agent stage`, over ssh.

use crate::agents::{agent_command, agent_default_name, agent_rows};
use crate::common::{self, die, exit, or_die, out};
use crate::jv::Value;
use crate::run;
use crate::sessions::{atmux, atmux_running, prompt_now, session_get, sessions_dir, Prompt};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::{Command, Stdio};

// ---------------------------------------------------------------------------
// What the commands ask of the message log
// ---------------------------------------------------------------------------

/// The message log's JSON (crate::jv), filtered and worded. A None is a
/// message of the wrong shape: the command ends with status 5.
pub(crate) mod prog {
    use crate::jv::{self, json, Value};

    /// A text's lines that are one JSON object each; a damaged line is
    /// left out.
    pub fn objects(text: &[u8]) -> Vec<Value> {
        String::from_utf8_lossy(text)
            .split('\n')
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(Value::is_object)
            .collect()
    }

    /// The values as compact JSON, a line each.
    #[cfg(test)]
    pub fn lines(vals: &[Value]) -> String {
        vals.iter().map(jv::compact).collect::<Vec<_>>().join("\n")
    }

    /// " \(.id) " is in `spaced`
    fn within(spaced: &str, id: &Value) -> bool {
        spaced.contains(&format!(" {} ", jv::raw(id)))
    }

    /// The id is one of the lines
    fn seen(read: &str, id: &Value) -> bool {
        id.as_str().is_some_and(|i| read.split('\n').any(|l| !l.is_empty() && l == i))
    }

    fn id_to<'a>(v: &'a Value, n: &str) -> Option<&'a Value> {
        let id = jv::key(v, "id")?;
        (jv::truthy(id) && jv::key(v, "to")?.as_str() == Some(n)).then_some(id)
    }

    /// The log less the messages whose id is in `ids` (" a b ").
    pub fn purge(log: &[Value], ids: &str) -> Vec<Value> {
        log.iter()
            .filter(|v| {
                let id = jv::alt(jv::key(v, "id").unwrap_or(&jv::NULL), Value::from(""));
                !(id != Value::from("") && within(ids, &id))
            })
            .cloned()
            .collect()
    }

    /// The messages to `n` that go in on their own: sent under Automatic,
    /// not read (`read`: the ids, a line each), not deleted (`trash`).
    pub fn pending(log: &[Value], n: &str, read: &str, trash: &str) -> Vec<Value> {
        log.iter()
            .filter(|v| {
                id_to(v, n).is_some_and(|id| {
                    jv::key(v, "auto") == Some(&Value::Bool(true)) && !seen(read, id) && !within(trash, id)
                })
            })
            .cloned()
            .collect()
    }

    /// The id of each, as text.
    pub fn ids(vals: &[Value]) -> Vec<String> {
        vals.iter().map(|v| jv::raw(jv::key(v, "id").unwrap_or(&jv::NULL))).collect()
    }

    /// The ids of the messages to `n`.
    pub fn ids_to(log: &[Value], n: &str) -> Vec<String> {
        log.iter().filter_map(|v| id_to(v, n).map(jv::raw)).collect()
    }

    /// The messages to `n` whose id is in `ids` and not in `trash`.
    pub fn take(log: &[Value], n: &str, ids: &str, trash: &str) -> Vec<Value> {
        log.iter().filter(|v| id_to(v, n).is_some_and(|id| within(ids, id) && !within(trash, id))).cloned().collect()
    }

    /// A session's inbox: the messages to and from `n` that are not
    /// deleted, each with whether it was read; `unread`, only those not.
    pub fn rows(log: &[Value], n: &str, read: &str, trash: &str, unread: bool) -> Option<Vec<Value>> {
        let mut out = Vec::new();
        for v in log {
            let (id, to, from) = (jv::key(v, "id")?, jv::key(v, "to")?, jv::key(v, "from")?);
            if !(jv::truthy(id) && (to.as_str() == Some(n) || from.as_str() == Some(n)) && !within(trash, id)) {
                continue;
            }
            let was_read = to.as_str() != Some(n) || seen(read, id);
            if unread && was_read {
                continue;
            }
            let mut v = v.clone();
            v.as_object_mut()?.insert("read".into(), Value::Bool(was_read));
            out.push(v);
        }
        Some(out)
    }

    /// The ids of the rows to `n` that were not read.
    pub fn unread_ids(rows: &[Value], n: &str) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for v in rows {
            if jv::key(v, "to")?.as_str() == Some(n) && !jv::truthy(jv::key(v, "read")?) {
                out.push(jv::raw(jv::key(v, "id")?));
            }
        }
        Some(out)
    }

    /// How many messages `from` sent `to` since `since`, jobs' aside.
    pub fn recent(log: &[Value], from: &str, to: &str, since: &Value) -> Option<usize> {
        let mut k = 0;
        for v in log {
            if jv::key(v, "from")?.as_str() == Some(from)
                && jv::key(v, "to")?.as_str() == Some(to)
                && jv::key(v, "job")?.is_null()
                && jv::cmp(jv::key(v, "at")?, since) != std::cmp::Ordering::Less
            {
                k += 1;
            }
        }
        Some(k)
    }

    /// Whether a message has this id.
    pub fn any_id(log: &[Value], id: &str) -> Option<bool> {
        let mut any = false;
        for v in log {
            any |= jv::key(v, "id")?.as_str() == Some(id);
        }
        Some(any)
    }

    /// Who the first message with this id is to, as text.
    pub fn to_of(log: &[Value], id: &str) -> Option<String> {
        for v in log {
            if jv::key(v, "id")?.as_str() == Some(id) {
                return Some(jv::raw(jv::key(v, "to")?));
            }
        }
        Some(String::new())
    }

    /// A line of the log. `at` is a JSON value.
    #[allow(clippy::too_many_arguments)]
    pub fn line(id: &str, at: Value, from: &str, to: &str, text: &str, re: &str, job: &str, auto: bool, announce: bool) -> Value {
        let mut v = json!({"id": id, "at": at, "from": from, "to": to, "text": text});
        let o = v.as_object_mut().expect("an object");
        if !re.is_empty() {
            o.insert("re".into(), Value::from(re));
        }
        if !job.is_empty() {
            o.insert("job".into(), Value::from(job));
        }
        if auto {
            o.insert("auto".into(), Value::Bool(true));
        }
        if announce {
            o.insert("announce".into(), Value::Bool(true));
        }
        v
    }

    /// The Agents app's inbox: every message with an id, with whether it
    /// was read (`reads`: "<session> <id>" a line; one to another machine
    /// counts as read) and when it was deleted (`trash`: "<id> <time>" a
    /// line), or null.
    pub fn everyone(log: &[Value], reads: &str, trash: &str) -> Option<Vec<Value>> {
        let read: std::collections::HashSet<&str> = reads.split('\n').filter(|l| !l.is_empty()).collect();
        let mut del: std::collections::HashMap<&str, Value> = std::collections::HashMap::new();
        for l in trash.split('\n').filter(|l| !l.is_empty()) {
            let f: Vec<&str> = l.split(' ').collect();
            // its time, when that is a number; else 0
            let at = serde_json::from_str::<Value>(f.get(1).copied().unwrap_or("0")).ok().filter(Value::is_number);
            del.insert(f[0], at.unwrap_or(Value::from(0)));
        }
        let mut out = Vec::new();
        for v in log {
            let id = jv::key(v, "id")?;
            if !jv::truthy(id) {
                continue;
            }
            let to = jv::key(v, "to")?;
            // a `to` or an id that is no string is the wrong shape
            let was_read = to.as_str()?.contains('@') || read.contains(format!("{} {}", jv::raw(to), jv::raw(id)).as_str());
            let deleted = del.get(id.as_str()?).cloned().unwrap_or(Value::Null);
            let mut v = v.clone();
            let o = v.as_object_mut()?;
            o.insert("read".into(), Value::Bool(was_read));
            o.insert("deleted".into(), deleted);
            out.push(v);
        }
        Some(out)
    }

    /// Messages as the agent reads them: a header in brackets and the
    /// text for each, a blank line between; a line of text that starts
    /// with [ gets a space before it, so no text passes for a header.
    pub fn inbox_text(rows: &[Value]) -> Option<String> {
        let mut parts = Vec::new();
        for v in rows {
            let k = |k: &str| jv::key(v, k);
            let s = |k: &str| jv::key(v, k).map(jv::raw);
            let mut h = if jv::truthy(k("job")?) {
                format!("[Pulsar: the job {} has ended", s("job")?)
            } else if jv::truthy(k("announce")?) {
                format!("[Pulsar: a session started in this project, {}", s("from")?)
            } else if matches!(k("from")?.as_str(), Some("") | Some("you")) {
                "[A message via Pulsar, from a sender that gave no name".to_string()
            } else {
                format!("[From the agent session {}, via Pulsar", s("from")?)
            };
            if jv::truthy(k("id")?) {
                h.push_str(&format!(", id {}", s("id")?));
            }
            if jv::truthy(k("re")?) {
                h.push_str(&format!(", answering {}", s("re")?));
            }
            h.push_str("]\n");
            let text = k("text")?.as_str()?.replace("\r\n", "\n").replace('\r', "\n");
            let text: String = text
                .chars()
                .filter(|&c| !matches!(c as u32, 0x00..=0x08 | 0x0b..=0x1f | 0x7f..=0x9f))
                .collect();
            let body: Vec<String> =
                text.split('\n').map(|l| if l.starts_with('[') { format!(" {l}") } else { l.to_string() }).collect();
            parts.push(h + &body.join("\n"));
        }
        Some(parts.join("\n\n"))
    }

    /// Seconds since 1970 as "Dec 05 04:52", in UTC.
    fn stamp(at: &Value) -> Option<String> {
        let t = chrono::DateTime::from_timestamp(at.as_f64()?.floor() as i64, 0)?;
        Some(t.format("%b %d %H:%M").to_string())
    }

    /// A row of `pulsar agent inbox`, as people read it.
    pub fn listed(v: &Value, n: &str) -> Option<String> {
        let s = |k: &str| jv::key(v, k).map(jv::raw);
        let who = if jv::key(v, "to")?.as_str() == Some(n) {
            let from = jv::key(v, "from")?;
            format!("from {}", if from.as_str() == Some("") { "outside a session".to_string() } else { jv::raw(from) })
        } else {
            format!("to {}", s("to")?)
        };
        let re = if jv::truthy(jv::key(v, "re")?) { format!("  answering {}", s("re")?) } else { String::new() };
        let new = if jv::truthy(jv::key(v, "read")?) { "" } else { "  new" };
        Some(format!("{who}  {}  {}{re}{new}\n{}\n", stamp(jv::key(v, "at")?)?, s("id")?, s("text")?))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// What jq 1.8.2 printed for the programs these replaced (2026-12-04).
        #[test]
        fn the_inbox_reads_as_jq_wrote_it() {
            let log = objects(br#"{"id":"m1","at":1796446365,"from":"a","to":"n","text":"hi\r\n[x]\u0007\rz","re":"m0"}
not json
[1]
{"id":"m2","at":0,"from":"","to":"n","text":"t","job":"build"}
{"id":"m3","at":86399.9,"from":"n","to":"b@talos","text":"u","announce":true,"auto":true}
{"at":5,"from":"you","to":"n","text":""}
"#);
            assert_eq!(log.len(), 4);
            assert_eq!(
                inbox_text(&log).as_deref(),
                Some("[From the agent session a, via Pulsar, id m1, answering m0]\nhi\n [x]\nz\n\n[Pulsar: the job build has ended, id m2]\nt\n\n[Pulsar: a session started in this project, n, id m3]\nu\n\n[A message via Pulsar, from a sender that gave no name]\n")
            );
            let rows = rows(&log, "n", "m2\n", " m9 ", false).unwrap();
            assert_eq!(
                lines(&rows),
                r#"{"id":"m1","at":1796446365,"from":"a","to":"n","text":"hi\r\n[x]\u0007\rz","re":"m0","read":false}
{"id":"m2","at":0,"from":"","to":"n","text":"t","job":"build","read":true}
{"id":"m3","at":86399.9,"from":"n","to":"b@talos","text":"u","announce":true,"auto":true,"read":true}"#
            );
            assert_eq!(unread_ids(&rows, "n").unwrap(), ["m1"]);
            let l: Vec<String> = rows.iter().map(|r| listed(r, "n").unwrap()).collect();
            assert_eq!(l[0], "from a  Dec 05 04:52  m1  answering m0  new\nhi\r\n[x]\u{7}\rz\n");
            assert_eq!(l[1], "from outside a session  Jan 01 00:00  m2\nt\n");
            assert_eq!(l[2], "to b@talos  Jan 01 23:59  m3\nu\n");
            assert_eq!(
                lines(&everyone(&log[..3], "n m1\n", "m2 77\nm1\n").unwrap()),
                r#"{"id":"m1","at":1796446365,"from":"a","to":"n","text":"hi\r\n[x]\u0007\rz","re":"m0","read":true,"deleted":0}
{"id":"m2","at":0,"from":"","to":"n","text":"t","job":"build","read":false,"deleted":77}
{"id":"m3","at":86399.9,"from":"n","to":"b@talos","text":"u","announce":true,"auto":true,"read":true,"deleted":null}"#
            );
            assert_eq!(lines(&pending(&log, "b@talos", "", "  ")), lines(&log[2..3]));
            assert_eq!(recent(&log, "a", "n", &json!(1796446365)), Some(1));
            assert_eq!(recent(&log, "", "n", &json!(0)), Some(0));
            assert_eq!(lines(&purge(&log, " m1 m3 ")), lines(&[log[1].clone(), log[3].clone()]));
            assert_eq!(lines(&take(&log, "n", " m1 m2 ", " m2 ")), lines(&log[..1]));
            assert_eq!(ids_to(&log, "n"), ["m1", "m2"]);
            assert_eq!(to_of(&log, "m3").as_deref(), Some("b@talos"));
            assert_eq!(any_id(&log, "m2"), Some(true));
            assert_eq!(
                jv::compact(&line("i", json!(7), "f", "t", "x", "r", "", true, false)),
                r#"{"id":"i","at":7,"from":"f","to":"t","text":"x","re":"r","auto":true}"#
            );
        }
    }
}

const OFF: &str = "messages between sessions are off (Agents > Preferences, or pulsar agent messages on)";
const SEND_USAGE: &str =
    "usage: pulsar agent send <session> [--from <session>] [--reply-to <id>] <text> | --file <path> | --stdin";
const INBOX_USAGE: &str = "usage: pulsar agent inbox [<session>] [--unread] [--keep] [--take <id>... [--paste <into>]] [--mark-read] [--json]
       pulsar agent inbox --everyone --json | --set-read|--set-unread|--delete|--restore <id>... | --empty-trash";

// ---------------------------------------------------------------------------
// Failures, the time, files, locks
// ---------------------------------------------------------------------------

/// What a command can't go on without: an Err ends the run saying why.
fn must<T>(r: Result<T, String>) -> T {
    r.unwrap_or_else(|e| die(&e))
}

/// A file operation's failure as `<what>: <why>`.
fn why<T>(r: std::io::Result<T>, what: &str) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {e}"))
}

/// Seconds since 1970.
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Text added to the end of a file, which is made if it isn't there.
fn add(path: &str, text: &str) -> Result<(), String> {
    let r = std::fs::OpenOptions::new().append(true).create(true).open(path).and_then(|mut f| f.write_all(text.as_bytes()));
    why(r, path)
}

/// A file written again without the lines `drop` picks: beside it, then
/// renamed over it.
fn drop_lines(file: &str, drop: impl Fn(&[u8]) -> bool) {
    let data = or_die(std::fs::read(file), file);
    let mut kept = Vec::new();
    for l in data.split_inclusive(|&b| b == b'\n') {
        let l = l.strip_suffix(b"\n").unwrap_or(l);
        if !drop(l) {
            kept.extend_from_slice(l);
            kept.push(b'\n');
        }
    }
    let tmp = format!("{file}.tmp");
    or_die(std::fs::write(&tmp, kept), &tmp);
    or_die(std::fs::rename(&tmp, file), file);
}

/// A lock that is held: its file open at the lowest free descriptor from
/// 10, which the commands run meanwhile inherit (flock is handed its
/// number). Dropped, the lock is let go.
struct Held(RawFd);

impl Drop for Held {
    fn drop(&mut self) {
        unsafe { libc::close(self.0) };
    }
}

/// The lock on a file, waited for up to 10 s; `busy` is what to say when
/// someone else keeps it.
fn hold(path: &str, busy: &str) -> Result<Held, String> {
    let f = why(std::fs::File::create(path), path)?;
    let fd = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_DUPFD, 10) };
    if fd < 0 {
        return Err(format!("{path}: {}", std::io::Error::last_os_error()));
    }
    let held = Held(fd);
    if run::status(Command::new("flock").args(["-w", "10", &fd.to_string()])) != 0 {
        return Err(busy.into());
    }
    Ok(held)
}

extern "C" {
    fn iswspace(wc: u32) -> libc::c_int;
}

/// Something in it besides blanks, in the locale's own sense of a blank.
fn has_words(s: &str) -> bool {
    s.chars().any(|c| unsafe { iswspace(c as u32) } == 0)
}

/// A message's id: m<digits>-<hex>
fn is_id(s: &str) -> bool {
    let Some(r) = s.strip_prefix('m') else { return false };
    let Some((a, b)) = r.split_once('-') else { return false };
    !a.is_empty()
        && a.bytes().all(|c| c.is_ascii_digit())
        && !b.is_empty()
        && b.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Letters, digits, _ and - only.
fn name_chars(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// ---------------------------------------------------------------------------
// Where things are
// ---------------------------------------------------------------------------

fn msg_log() -> String {
    format!("{}/messages.log", sessions_dir())
}

fn msg_trash() -> String {
    format!("{}/messages.trash", sessions_dir())
}

/// The days a deleted message is kept (PULSAR_MSG_TRASH_DAYS): digits,
/// else 30
fn trash_days() -> String {
    let d = common::env_or("PULSAR_MSG_TRASH_DAYS", "30");
    if d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) {
        "30".into()
    } else {
        d
    }
}

const AGENT_ALERTS_REL: &str = ".local/state/pulsar/agent-alerts";

/// A key of a session's record; empty when it has none
fn session_val(s: &str, key: &str) -> String {
    session_get(s, key).unwrap_or_default()
}

/// hook_id <session>: the id a Claude session's hooks were started with
fn hook_id(s: &str) -> Option<String> {
    session_get(s, "hook_id").or_else(|| session_get(s, "id"))
}

/// tmux is here, and the session runs in it
fn running(s: &str) -> bool {
    common::have("tmux") && atmux_running(s)
}

/// Whether someone is looking at a session: a client on it (or on a view
/// of it), in a focused terminal.
fn atmux_watched(s: &str) -> bool {
    let (st, clients) = run::capture(
        &mut atmux(&["list-clients", "-F", "#{?session_grouped,#{session_group},#{session_name}}\t#{client_flags}"]),
        None,
        true,
    );
    st == 0
        && String::from_utf8_lossy(&clients).split('\n').any(|l| {
            let mut f = l.split('\t');
            f.next() == Some(s) && f.next().is_some_and(|flags| flags.contains("focused"))
        })
}

// ---------------------------------------------------------------------------
// The settings (agent.conf)
// ---------------------------------------------------------------------------

/// A line of agent.conf as its key and its value: `key = value`, the
/// spaces around the = left out, the value ending at a second =. A line
/// with no = is a key with no value.
fn conf_line(line: &[u8]) -> (&[u8], &[u8]) {
    fn until_eq(s: &[u8]) -> (&[u8], Option<&[u8]>) {
        let Some(i) = s.iter().position(|&b| b == b'=') else { return (s, None) };
        let (mut k, mut rest) = (&s[..i], &s[i + 1..]);
        while let [h @ .., b' '] = k {
            k = h;
        }
        while let [b' ', t @ ..] = rest {
            rest = t;
        }
        (k, Some(rest))
    }
    let (key, rest) = until_eq(line);
    (key, rest.map_or(&b""[..], |r| until_eq(r).0))
}

/// The value agent.conf's text gives a key: the last line with that key
/// counts. None for a key that isn't there, or has no value.
pub(crate) fn conf_value(conf: &[u8], key: &str) -> Option<Vec<u8>> {
    let v = conf.split(|&b| b == b'\n').map(conf_line).filter(|(k, _)| *k == key.as_bytes()).last()?.1;
    (!v.is_empty()).then(|| v.to_vec())
}

/// agent.conf's value for a key: messages, message_cap, delivery, announce
fn agent_conf_get(key: &str) -> Option<String> {
    let conf = crate::sandbox::agent_conf();
    if !common::readable(&conf) {
        return None;
    }
    let v = conf_value(&std::fs::read(&conf).ok()?, key)?;
    Some(String::from_utf8_lossy(&v).into_owned())
}

fn msg_cap() -> String {
    let mut c = common::env_str("PULSAR_MSG_CAP");
    if c.is_empty() {
        c = agent_conf_get("message_cap").unwrap_or_else(|| "10".into());
    }
    if c.is_empty() || !c.bytes().all(|b| b.is_ascii_digit()) || c == "0" {
        c = "10".into();
    }
    c
}

/// human (the default) or automatic
pub fn delivery_mode() -> &'static str {
    if agent_conf_get("delivery").as_deref() == Some("automatic") {
        "automatic"
    } else {
        "human"
    }
}

/// on or off (the default): a new session tells the others in its project
pub fn announce_mode() -> &'static str {
    if agent_conf_get("announce").as_deref() == Some("on") {
        "on"
    } else {
        "off"
    }
}

/// The global setting written to agent.conf, the other settings kept as
/// they are: the new text beside it (0600), then renamed over it.
fn setting_write(key: &str, value: &str) {
    let conf = crate::sandbox::agent_conf();
    let dir = Path::new(&conf).parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    or_die(std::fs::create_dir_all(dir), &dir.to_string_lossy());
    let mut text: Vec<u8> = Vec::new();
    if common::readable(&conf) {
        for l in std::fs::read(&conf).unwrap_or_default().split_inclusive(|&b| b == b'\n') {
            let l = l.strip_suffix(b"\n").unwrap_or(l);
            if conf_line(l).0 != key.as_bytes() {
                text.extend_from_slice(l);
                text.push(b'\n');
            }
        }
    }
    text.extend_from_slice(format!("{key} = {value}\n").as_bytes());
    let mut tmp = or_die(tempfile::NamedTempFile::new_in(dir), &conf);
    or_die(tmp.write_all(&text), &conf);
    or_die(tmp.persist(&conf).map(|_| ()).map_err(|e| e.error), &conf);
}

// ---------------------------------------------------------------------------
// The log, the trash, the lock
// ---------------------------------------------------------------------------

/// The message log's messages, a damaged line left out; with no log,
/// none.
fn logged() -> std::io::Result<Vec<Value>> {
    let log = msg_log();
    if !common::is_file(&log) {
        return Ok(Vec::new());
    }
    std::fs::read(&log).map(|b| prog::objects(&b))
}

/// logged, for a command that can't go on without the log.
fn logged_or_err() -> Result<Vec<Value>, String> {
    logged().map_err(|e| format!("could not read the message log {}: {e}", msg_log()))
}

/// logged, for a command that goes on with no messages: it says why.
fn logged_or_none() -> Vec<Value> {
    logged().unwrap_or_else(|e| {
        common::flush();
        eprintln!("pulsar: {}: {e}", msg_log());
        Vec::new()
    })
}

/// A file's text, nothing where it can't be read.
fn text_or_none(path: &str) -> String {
    common::read_text(path).unwrap_or_default()
}

/// The log kept to its last 10000 messages once it passes 20000.
fn log_trim() -> Result<(), String> {
    let log = msg_log();
    // a log that is no plain file (a link to /dev/null) is nothing to trim
    if !common::is_file(&log) {
        return Ok(());
    }
    let Ok(data) = std::fs::read(&log) else { return Ok(()) };
    let lines: Vec<&[u8]> = data.split_inclusive(|&b| b == b'\n').collect();
    if data.iter().filter(|&&b| b == b'\n').count() <= 20000 {
        return Ok(());
    }
    let tmp = format!("{log}.tmp");
    why(std::fs::write(&tmp, lines[lines.len() - 10000..].concat()), &tmp)?;
    why(std::fs::rename(&tmp, &log), &log)
}

/// The ids in the trash's text ("<id> <time>" a line), each between
/// spaces, which is how prog's filters look one up: " a b  ".
pub(crate) fn trashed_in(text: &str) -> String {
    let ids: String =
        text.split('\n').filter_map(|l| l.split([' ', '\t']).find(|f| !f.is_empty())).map(|i| format!("{i} ")).collect();
    format!(" {ids} ")
}

/// trashed_in of the trash; with no trash, no ids.
fn trashed() -> std::io::Result<String> {
    let t = msg_trash();
    if !common::is_file(&t) {
        return Ok(trashed_in(""));
    }
    std::fs::read(&t).map(|b| trashed_in(&String::from_utf8_lossy(&b)))
}

/// m<time>-<64 random bits>: two messages in the same second never share one
fn new_id(at: i64) -> Result<String, String> {
    let mut b = [0u8; 8];
    why(std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)), "/dev/urandom")?;
    Ok(format!("m{at}-{:016x}", u64::from_ne_bytes(b)))
}

/// One rewrite of the log or the trash at a time, and no append during one.
fn log_lock() -> Result<Held, String> {
    let d = sessions_dir();
    why(std::fs::create_dir_all(&d), &d)?;
    hold(&format!("{d}/messages.lock"), "the message log is busy; try again")
}

/// Messages deleted before `cut` (now less the days a deleted message is
/// kept, by default) taken out of the log and the trash. A trash line with
/// no time goes with them.
fn purge(cut: Option<i64>) {
    let trash = msg_trash();
    if !common::nonempty(&trash) {
        return;
    }
    let cut = cut.unwrap_or_else(|| now().wrapping_sub(common::number(&trash_days()).wrapping_mul(86400)));
    let data = or_die(std::fs::read(&trash), &trash);
    let (mut old, mut kept) = (String::new(), Vec::new());
    for l in data.split(|&b| b == b'\n') {
        let mut f = l.split(|b| matches!(b, b' ' | b'\t')).filter(|f| !f.is_empty());
        let (Some(id), Some(at)) = (f.next(), f.next()) else { continue };
        // a time that is no whole number is compared as text
        let at = String::from_utf8_lossy(at);
        if common::int(&at).map_or(*at < *cut.to_string(), |t| t < cut) {
            old.push_str(&format!("{} ", String::from_utf8_lossy(id)));
        } else {
            kept.extend_from_slice(l);
            kept.push(b'\n');
        }
    }
    if old.is_empty() {
        return;
    }
    let log = msg_log();
    if let Some(b) = std::fs::read(&log).ok().filter(|_| common::is_file(&log)) {
        let left = prog::purge(&prog::objects(&b), &format!(" {old} "));
        let text: String = left.iter().map(|v| format!("{}\n", crate::jv::compact(v))).collect();
        let tmp = format!("{log}.tmp");
        match std::fs::write(&tmp, text) {
            Ok(()) => or_die(std::fs::rename(&tmp, &log), &log),
            Err(e) => {
                common::flush();
                eprintln!("pulsar: {tmp}: {e}");
            }
        }
    }
    let tmp = format!("{trash}.tmp");
    or_die(std::fs::write(&tmp, kept), &tmp);
    or_die(std::fs::rename(&tmp, &trash), &trash);
}

// ---------------------------------------------------------------------------
// Delivery: mail for the hooks, typing at a prompt
// ---------------------------------------------------------------------------

/// The agents whose turn ends Pulsar can tell
fn deliverable_agent(a: &str) -> bool {
    matches!(a, "claude" | "agy" | "codex" | "opencode")
}

/// Where a session's Stop hook looks for its mail: Claude's in your home,
/// agy's beside the session's record. Never in a sandbox's home.
fn mail_path(n: &str) -> Option<String> {
    if session_val(n, "sandbox") == "on" {
        return None;
    }
    match session_get(n, "agent")?.as_str() {
        "claude" => {
            let id = hook_id(n).filter(|i| !i.is_empty())?;
            Some(format!("{}/{AGENT_ALERTS_REL}/{id}.mail", common::home()))
        }
        "agy" => Some(format!("{}/{n}.mail", sessions_dir())),
        _ => None,
    }
}

/// The messages to <n> that go in on their own (sent under Automatic, not
/// read, not deleted), oldest first. None when the log can't be read.
fn msg_pending(n: &str) -> Vec<Value> {
    let log = msg_log();
    if !common::is_file(&log) {
        return Vec::new();
    }
    let Ok(log) = std::fs::read(&log) else { return Vec::new() };
    // a log that names nobody of that name has nothing for it
    if !String::from_utf8_lossy(&log).contains(&format!("\"to\":\"{n}\"")) {
        return Vec::new();
    }
    let read = text_or_none(&format!("{}/{n}.read", sessions_dir()));
    let trash = trashed().unwrap_or_else(|_| trashed_in(""));
    prog::pending(&prog::objects(&log), n, &read, &trash)
}

/// Mail taken back before typing: renamed away, so a hook can't take it too.
fn mail_cancel(n: &str) {
    if let Some(m) = mail_path(n) {
        let c = format!("{m}.cancel");
        if std::fs::rename(&m, &c).is_ok() {
            let _ = std::fs::remove_file(&c);
        }
    }
}

/// Nothing left for a session's hooks to hand over (Human-Driven): its
/// mail and the queue an older Pulsar typed in.
fn mail_clear(n: &str) -> Result<(), String> {
    let d = sessions_dir();
    let mut files = vec![format!("{d}/{n}.inbox"), format!("{d}/{n}.mail")];
    if let Some(id) = hook_id(n).filter(|i| !i.is_empty()) {
        files.push(format!("{}/{AGENT_ALERTS_REL}/{id}.mail", common::home()));
    }
    let mut first = Ok(());
    for f in files {
        let r = why(common::gone(&f), &f);
        if first.is_ok() {
            first = r;
        }
    }
    first
}

/// What waits for <n>, as the answer its Stop hook gives: line 1 the hook's
/// JSON, line 2 the ids it carries, then the messages. No file when nothing
/// waits or delivery is Human-Driven.
fn mail_render(n: &str) -> Result<(), String> {
    let Some(m) = mail_path(n) else { return Ok(()) };
    let pending = if delivery_mode() == "automatic" { msg_pending(n) } else { Vec::new() };
    if pending.is_empty() {
        return why(common::gone(&m), &m);
    }
    let Some(text) = prog::inbox_text(&pending) else { return Ok(()) };
    let text = run::trimmed(text.as_bytes());
    let word = if session_val(n, "agent") != "agy" { "block" } else { "continue" };
    let json = crate::jv::compact(&crate::jv::json!({"decision": word, "reason": text}));
    let ids: String = prog::ids(&pending).iter().map(|i| format!("{i} ")).collect();
    if let Some(d) = Path::new(&m).parent() {
        why(std::fs::create_dir_all(d), &d.to_string_lossy())?;
    }
    let tmp = format!("{m}.tmp");
    why(std::fs::write(&tmp, format!("{json}\n{ids}\n{text}\n")), &tmp)?;
    why(std::fs::rename(&tmp, &m), &m)
}

/// Re-render a session's mail file after its read or trash state changed,
/// under the session's queue lock so it doesn't race with send or notify.
fn mail_refresh(n: &str) {
    if mail_path(n).is_none() {
        return;
    }
    let d = sessions_dir();
    if std::fs::create_dir_all(&d).is_err() {
        return;
    }
    if let Ok(_queue) = hold(&format!("{d}/{n}.lock"), &format!("{n}'s messages are busy; try again")) {
        let _ = mail_render(n);
    }
}

/// Whether Claude's mail waiter took the mail within a few seconds
/// (PULSAR_MAIL_WAIT, 3 by default).
fn mail_wait(n: &str) -> Result<bool, String> {
    let wait = common::env_or("PULSAR_MAIL_WAIT", "3");
    let Some(secs) = common::int(&wait) else { return Err(format!("{wait}: not a number")) };
    // tenths of a second
    let mut left = secs.wrapping_mul(10);
    let m = mail_path(n);
    loop {
        if !m.as_deref().is_some_and(common::is_file) {
            return Ok(true);
        }
        if left <= 0 {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        left -= 1;
    }
}

/// What waits for <to>, into its prompt as one message, then Enter. Only
/// under Automatic, outside a sandbox, into an agent still running in its
/// pane that asked for bracketed paste. The one place the CLI types into a
/// pane. Whether it went in; an Err when the message log's lock can't be
/// had.
fn agent_deliver(to: &str) -> Result<bool, String> {
    if delivery_mode() != "automatic" {
        return Ok(false);
    }
    if session_val(to, "sandbox") == "on" {
        return Ok(false);
    }
    let agent = session_val(to, "agent");
    if !deliverable_agent(&agent) {
        return Ok(false);
    }
    let t = format!("={to}:");
    // its agent exited: the pane is a shell now, where the text would run
    if !run::text(&mut atmux(&["display", "-p", "-t", &t, "#{@pulsar-exited}"]), None, true).1.is_empty() {
        return Ok(false);
    }
    if run::text(&mut atmux(&["display-message", "-p", "-t", &t, "#{pane_in_mode} #{bracket_paste_flag}"]), None, true).1
        != "0 1"
    {
        return Ok(false);
    }
    let pending = msg_pending(to);
    if pending.is_empty() {
        return Ok(false);
    }
    // typed: the mail is taken back first, so a hook can't give it again
    mail_cancel(to);
    let Some(text) = prog::inbox_text(&pending) else { return Ok(false) };
    let text = run::trimmed(text.as_bytes());
    let mut lb = atmux(&["load-buffer", "-b", "pulsar-message", "-"]);
    lb.stdin(Stdio::from(run::fed(text.into_bytes()).0));
    if run::status(&mut lb) != 0 {
        return Ok(false);
    }
    if run::status(&mut atmux(&["paste-buffer", "-p", "-d", "-b", "pulsar-message", "-t", &t])) != 0 {
        return Ok(false);
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    run::status(&mut atmux(&["send-keys", "-t", &t, "Enter"]));
    // they reached the agent: read. It was typed in whether or not that
    // can be written down.
    let held = log_lock()?;
    let ids: String = prog::ids(&pending).iter().map(|i| format!("{i}\n")).collect();
    let _ = add(&format!("{}/{to}.read", sessions_dir()), &ids);
    drop(held);
    // it has something to do now: not waiting or idle between turns
    run::status_quiet(&mut atmux(&["set-option", "-u", "-t", &t, "@pulsar-alert"]));
    run::status_quiet(&mut atmux(&["set-option", "-t", &t, "@pulsar-since", &now().to_string()]));
    if agent == "agy" {
        run::status_quiet(&mut atmux(&["set-option", "-u", "-t", &t, "@pulsar-agy-idle"]));
    }
    Ok(true)
}

/// Automatic delivery of what waits for <to> (the sender holds its lock):
/// handed to Claude's waiter, typed in at its prompt, or left for the end of
/// its turn. What happened to message <id>, as the sender is told.
fn deliver_now(to: &str, id: &str) -> Result<String, String> {
    let agent = session_val(to, "agent");
    if session_val(to, "sandbox") == "on" {
        return Ok(format!(
            "staged for {to} ({id}): it is sandboxed, so its messages wait for you even with Automatic delivery"
        ));
    }
    if !deliverable_agent(&agent) {
        let a = if agent.is_empty() { "an unknown agent" } else { &agent };
        return Ok(format!("staged for {to} ({id}): it runs {a}, whose turn ends Pulsar can't tell, so it waits for you"));
    }
    if agent == "claude" && mail_path(to).is_some() {
        // Claude: its mail waiter takes it between turns, nothing typed
        mail_render(to)?;
        if mail_wait(to)? {
            return Ok(format!("delivered to {to} ({id})"));
        }
    }
    // typed only at its own prompt, with nobody looking
    let prompt = prompt_now(to);
    let watched = atmux_watched(to);
    if prompt == Prompt::Free && !watched && agent_deliver(to)? {
        return Ok(format!("delivered to {to} ({id})"));
    }
    mail_render(to)?;
    // when it goes in: at a turn's end from a hook, or typed once it's at
    // its prompt and nobody is looking (agent notify, agent settle)
    let when = match prompt {
        Prompt::Free if watched => "the user is looking at it, so it goes in when they look away",
        Prompt::Yours => "the user has a draft or a menu open in it, so it goes in at the end of its next turn, or when they clear that and look away",
        Prompt::Asking => "it is asking the user something, so it goes in once that is answered",
        Prompt::Starting => "it isn't known to be at its prompt yet, so it goes in when it is",
        Prompt::Free | Prompt::Working => "it goes in at the end of its turn",
    };
    Ok(format!("queued for {to} ({id}): {when}"))
}

// ---------------------------------------------------------------------------
// Another machine: its own `pulsar agent stage`, over ssh
// ---------------------------------------------------------------------------

/// Where what the way to another machine prints is kept: one pipe for
/// stdout and stderr, read as it fills.
struct Sink {
    w: std::io::PipeWriter,
    reader: std::thread::JoinHandle<Vec<u8>>,
}

impl Sink {
    fn new() -> Sink {
        let (mut r, w) = std::io::pipe().unwrap_or_else(|e| die(&e.to_string()));
        let reader = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = r.read_to_end(&mut v);
            v
        });
        Sink { w, reader }
    }
    fn stdio(&self) -> Stdio {
        self.w.try_clone().map(|w| Stdio::from(OwnedFd::from(w))).unwrap_or_else(|_| Stdio::null())
    }
    /// stdout and stderr both into the sink
    fn both(&self, c: &mut Command) {
        c.stdout(self.stdio()).stderr(self.stdio());
    }
    /// A failure's line, kept with the rest
    fn fail(&mut self, msg: &str) -> i32 {
        let c = common::colors();
        let _ = write!(self.w, "{}pulsar:{} {}\n", c.fail, c.reset, msg);
        1
    }
    fn finish(self) -> String {
        drop(self.w);
        run::trimmed(&self.reader.join().unwrap_or_default())
    }
}

/// A command's output as text, its stderr into the sink
fn sink_text(s: &Sink, c: &mut Command, input: Option<&[u8]>) -> (i32, String) {
    c.stderr(s.stdio());
    run::text(c, input, false)
}

/// `pulsar agent <words>` run on the machine <m> over ssh: its status and
/// what it printed, stderr with stdout.
fn machine_exec(m: &str, words: &[String]) -> (i32, String) {
    let mut s = Sink::new();
    let st = machine_exec_in(&mut s, m, words);
    (st, s.finish())
}

fn machine_exec_in(s: &mut Sink, m: &str, words: &[String]) -> i32 {
    let machines = common::env_or("PULSAR_MACHINES", &format!("{}/pulsar/machines", common::config_home()));
    // the machines file: a name, a tab, where ssh reaches it
    let target = std::fs::read(&machines).ok().and_then(|b| {
        String::from_utf8_lossy(&b).split('\n').find_map(|l| {
            let mut f = l.split('\t');
            (f.next() == Some(m)).then(|| f.next().unwrap_or("").to_string())
        })
    });
    let Some(target) = target else { return s.fail(&format!("no machine called {m} (pulsar machine list)")) };
    // the app's own view of a session, there as here
    let mut line_words: Vec<String> = Vec::new();
    if common::env_str("PULSAR_AGENT_VIEW") == "1" {
        line_words.extend(["env", "PULSAR_AGENT_VIEW=1", "PULSAR_AGENT_VIEW_MOUSE=on"].map(String::from));
        let tag = common::env_str("PULSAR_AGENT_VIEW_TAG");
        if !tag.is_empty() && name_chars(&tag) {
            line_words.push(format!("PULSAR_AGENT_VIEW_TAG={tag}"));
        }
    }
    line_words.push(common::env_or("PULSAR_REMOTE_CLI", "/usr/bin/pulsar"));
    line_words.push("agent".into());
    line_words.extend(words.iter().cloned());
    // one connection kept for the next command, in a folder only you can read
    let rt = common::env_str("XDG_RUNTIME_DIR");
    let rt = if rt.is_empty() { format!("/run/user/{}", sink_text(s, Command::new("id").arg("-u"), None).1) } else { rt };
    let d = format!("{rt}/pulsar");
    let mut opts: Vec<String> =
        ["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15"].map(String::from).to_vec();
    if std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d).is_ok() {
        opts.extend(["-o", "ControlMaster=auto", "-o", &format!("ControlPath={d}/ssh-%C"), "-o", "ControlPersist=yes"].map(String::from));
    } else {
        opts.extend(["-o", "ControlPath=none"].map(String::from));
    }
    // the words quoted for a shell, as base64, for whatever shell is there
    let line = match shlex::try_join(line_words.iter().map(String::as_str)) {
        Ok(l) => l,
        Err(e) => return s.fail(&format!("a command for {m} can't hold that: {e}")),
    };
    let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &line);
    let ssh = common::env_or("PULSAR_SSH", "ssh");
    let mut c = Command::new(&ssh);
    c.args(&opts).arg(&target).arg("--").arg(format!("bash -c \"$(printf %s {b64} | base64 -d)\""));
    s.both(&mut c);
    common::flush();
    match c.status() {
        Ok(st) => run::code(st),
        Err(e) => {
            let (msg, st) = run::not_started_words(std::ffi::OsStr::new(&ssh), &e);
            let _ = writeln!(s.w, "{msg}");
            st
        }
    }
}

// ---------------------------------------------------------------------------
// The commands
// ---------------------------------------------------------------------------

/// pulsar agent messages [on|off] [--cap N] [delivery human|automatic]
/// [announce on|off]
pub fn agent_messages(json: bool, args: &[String]) -> ! {
    let usage = "usage: pulsar agent messages [on|off] [--cap N] [delivery human|automatic] [announce on|off]";
    let (mut onoff, mut cap, mut delivery, mut announce) = (String::new(), String::new(), String::new(), String::new());
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let next = args.get(i + 1);
        match a {
            "on" | "off" => onoff = a.into(),
            "--cap" => {
                let Some(v) = next else { die(usage) };
                cap = v.clone();
                i += 1;
            }
            "delivery" => {
                let Some(v) = next else { die(usage) };
                match v.as_str() {
                    "human" | "automatic" => delivery = v.clone(),
                    _ => die("delivery is human or automatic"),
                }
                i += 1;
            }
            "announce" => {
                let Some(v) = next else { die(usage) };
                match v.as_str() {
                    "on" | "off" => announce = v.clone(),
                    _ => die("announce is on or off"),
                }
                i += 1;
            }
            "-h" | "--help" => {
                out(&format!("{usage}\n"));
                exit(0)
            }
            _ => die(usage),
        }
        i += 1;
    }
    if !cap.is_empty() && (!cap.bytes().all(|b| b.is_ascii_digit()) || cap == "0") {
        die("--cap is a number from 1");
    }
    if !onoff.is_empty() {
        setting_write("messages", &onoff);
    }
    if !cap.is_empty() {
        setting_write("message_cap", &cap);
    }
    if !announce.is_empty() {
        setting_write("announce", &announce);
    }
    if !delivery.is_empty() {
        setting_write("delivery", &delivery);
        // back to Human-Driven: nothing is left where a hook would hand it over
        if delivery == "human" {
            for r in common::matches(&sessions_dir(), "*.session") {
                // a link to nothing is no session's record
                if !common::exists(&r) {
                    continue;
                }
                let n = Path::new(&r).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                must(mail_clear(&n));
            }
        }
    }
    let now = agent_conf_get("messages").unwrap_or_else(|| "on".into());
    if json {
        let c = msg_cap();
        let (d, a) = (delivery_mode(), announce_mode());
        // a cap that is no JSON number (it starts with 0) ends the run: 2
        let Some(c) = crate::jv::value(c.as_bytes()) else { exit(2) };
        out(&format!("{}\n", crate::jv::compact(&crate::jv::json!({"messages": now, "message_cap": c, "delivery": d, "announce": a}))));
        exit(0);
    }
    out(&format!("messages between sessions: {now}, at most {} from one to another in 10 minutes\n", msg_cap()));
    if delivery_mode() == "automatic" {
        out("delivery: automatic (a message goes in at the end of the agent's turn)\n");
    } else {
        out("delivery: human-driven (a message waits until you hand it over)\n");
    }
    out(&format!("announce a new session to its project: {}\n", announce_mode()));
    exit(0)
}

/// What the Agents app's Preferences show: the default agent, the installed
/// ones, the global sandbox and push settings, and messages.
pub fn agent_settings(json: bool, args: &[String]) -> ! {
    if !args.is_empty() {
        die("usage: pulsar agent settings");
    }
    let def = agent_default_name().unwrap_or_default();
    let mut inst = String::new();
    for n in agent_rows().into_iter().map(|r| r.name) {
        if agent_command(&n).is_some() {
            if !inst.is_empty() {
                inst.push(' ');
            }
            inst.push_str(&n);
        }
    }
    let sb = crate::sandbox::setting_resolve("sandbox", "").0;
    let push = crate::sandbox::setting_resolve("push", "").0;
    let msgs = agent_conf_get("messages").unwrap_or_else(|| "on".into());
    let cap = msg_cap();
    let (dl, an) = (delivery_mode(), announce_mode());
    if json {
        use crate::jv::{json, Value};
        let Some(c) = crate::jv::value(cap.as_bytes()) else { exit(2) };
        let installed: Vec<&str> = inst.split(' ').filter(|x| !x.is_empty()).collect();
        out(&format!(
            "{}\n",
            crate::jv::compact(&json!({"default": if def.is_empty() { Value::Null } else { Value::from(def.as_str()) },
                "installed": installed, "sandbox": sb, "push": push, "messages": msgs, "message_cap": c,
                "delivery": dl, "announce": an}))
        ));
        exit(0);
    }
    let or_none = |s: &str| if s.is_empty() { "none".to_string() } else { s.to_string() };
    out(&format!(
        "default   {}\ninstalled {}\nsandbox   {sb}\npush      {push}\nmessages  {msgs}, at most {cap} in 10 minutes\ndelivery  {dl}\nannounce  {an}\n",
        or_none(&def),
        or_none(&inst)
    ));
    exit(0)
}

/// pulsar agent read <session> [--lines N] [--json]
pub fn agent_read(json: bool, args: &[String]) -> ! {
    let usage = "usage: pulsar agent read <session> [--lines N] [--json]";
    let (mut n, mut lines) = (String::new(), "80".to_string());
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--lines" => {
                let Some(v) = args.get(i + 1) else { die(usage) };
                lines = v.clone();
                i += 1;
            }
            "-h" | "--help" => {
                out(&format!("{usage}\n"));
                exit(0)
            }
            x if x.starts_with('-') => die(usage),
            _ => {
                if !n.is_empty() {
                    die(usage);
                }
                n = a.into();
            }
        }
        i += 1;
    }
    if n.is_empty() || !name_chars(&n) {
        die(usage);
    }
    if lines.is_empty() || !lines.bytes().all(|b| b.is_ascii_digit()) {
        die("--lines wants a number");
    }
    if !common::int_or_say(&lines).is_some_and(|l| l <= 2000) {
        lines = "2000".into();
    }
    if !running(&n) {
        die(&format!("{n} is not running (pulsar agent sessions)"));
    }
    // the screen, the blank lines at its end left out
    let (st, text) = run::capture(
        &mut atmux(&["capture-pane", "-p", "-J", "-S", &format!("-{lines}"), "-t", &format!("={n}:")]),
        None,
        true,
    );
    if st != 0 {
        die(&format!("could not read {n}"));
    }
    let text = run::trimmed(&text);
    if json {
        let a = session_val(&n, "agent");
        use crate::jv::{json, Value};
        out(&format!(
            "{}\n",
            crate::jv::compact(&json!({"name": n, "agent": if a.is_empty() { Value::Null } else { Value::from(a.as_str()) }, "text": text}))
        ));
        exit(0);
    }
    out(&format!("{text}\n"));
    exit(0)
}

/// Which session this is: the pane's own record, else the tmux pane whose
/// process this descends from. None where it's in none.
fn whoami_name() -> Option<String> {
    let rec = common::env_str("PULSAR_SESSION_RECORD");
    if !rec.is_empty() {
        let name = Path::new(&rec).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return Some(name.strip_suffix(".session").unwrap_or(&name).to_string()).filter(|n| !n.is_empty());
    }
    if !common::have("tmux") {
        return None;
    }
    // every pane's process and session; a view of a session (its name has
    // a ~) is not one
    let (st, p) = run::capture(&mut atmux(&["list-panes", "-a", "-F", "#{pane_pid} #{session_name}"]), None, true);
    let panes = if st == 0 { run::trimmed(&p) } else { String::new() };
    let panes: Vec<(&str, &str)> = panes
        .split('\n')
        .map(|l| {
            let mut f = l.split_ascii_whitespace();
            (f.next().unwrap_or(""), f.next().unwrap_or(""))
        })
        .filter(|(_, name)| !name.contains('~'))
        .collect();
    let mut pid = unsafe { libc::getppid() }.to_string();
    while common::int(&pid).is_some_and(|p| p > 1) {
        if let Some((_, name)) = panes.iter().find(|(p, _)| *p == pid) {
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
        // on to its parent
        pid = std::fs::read_to_string(format!("/proc/{pid}/status"))
            .ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("PPid:").map(|p| p.trim().to_string())))
            .unwrap_or_default();
    }
    None
}

/// pulsar agent whoami [--json]
pub fn agent_whoami(json: bool) -> ! {
    let Some(name) = whoami_name() else { die("not in an agent session") };
    if json {
        out(&format!("{}\n", crate::jv::compact(&crate::jv::json!({"name": name}))));
        exit(0);
    }
    out(&format!("{name}\n"));
    exit(0)
}

/// whoami for another command: None where this is no session, nothing
/// said. The tmux it runs sees JSON=0 in its environment.
pub fn whoami_sub() -> Option<String> {
    let old = std::env::var_os("JSON");
    std::env::set_var("JSON", "0");
    let r = whoami_name();
    match old {
        Some(v) => std::env::set_var("JSON", v),
        None => std::env::remove_var("JSON"),
    }
    r
}

/// pulsar agent send <session> [--from <session>] [--reply-to <id>] <text>
/// | --file <path> | --stdin; and agent stage (`stage`), which another
/// machine's agent send calls: only a message's text and who it's from.
pub fn agent_send(stage: bool, args: &[String]) -> ! {
    if stage {
        std::env::set_var("AGENT_STAGE", "1");
    }
    let staging = { let s = common::env_str("AGENT_STAGE"); !s.is_empty() && s != "0" };
    let (mut to, mut from, mut text, mut re, mut job, mut src) =
        (String::new(), String::new(), String::new(), String::new(), String::new(), String::new());
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let next = args.get(i + 1);
        match a {
            "--from" => {
                let Some(v) = next else { die(SEND_USAGE) };
                from = v.clone();
                i += 1;
            }
            // the text from a file or stdin: the command line stays one
            // line, the same every time (an agent's "always allow" matches it)
            "--file" | "--stdin" | "--job" => {
                if staging {
                    die(&format!("agent stage takes a message's text, not {a}"));
                }
                match a {
                    "--file" => {
                        let Some(v) = next else { die(SEND_USAGE) };
                        src = v.clone();
                        i += 1;
                    }
                    "--stdin" => src = "-".into(),
                    _ => {
                        // Pulsar's own notice that a job ended (job done)
                        let Some(v) = next else { die(SEND_USAGE) };
                        job = v.clone();
                        i += 1;
                    }
                }
            }
            "--now" => die("--now is gone: a message goes in at the end of the agent's turn (Automatic delivery) or when you hand it over (Human-Driven)"),
            "--reply-to" => {
                let Some(v) = next else { die(SEND_USAGE) };
                re = v.clone();
                i += 1;
            }
            "-h" | "--help" => {
                out(&format!("{SEND_USAGE}\n"));
                exit(0)
            }
            "--" => {
                text = args[i + 1..].join(" ");
                break;
            }
            _ => {
                if to.is_empty() {
                    to = a.into();
                } else {
                    text = args[i..].join(" ");
                    break;
                }
            }
        }
        i += 1;
    }
    if !src.is_empty() {
        if !text.is_empty() {
            die("the text is either on the command line or from --file/--stdin, not both");
        }
        let read = if src == "-" {
            let mut b = Vec::new();
            match std::io::stdin().lock().read_to_end(&mut b) {
                Ok(_) => b,
                Err(_) => die("could not read the text from stdin"),
            }
        } else {
            if !(common::is_file(&src) && common::readable(&src)) {
                die(&format!("no file to read the text from: {src}"));
            }
            std::fs::read(&src).unwrap_or_else(|_| die(&format!("could not read {src}")))
        };
        text = run::trimmed_warn(&read);
    }
    // <session>@<machine>: to a session on another of your machines, through
    // that machine's own `agent stage`; from <you>@<this machine's name>
    if to.contains('@') {
        send_remote(&to, &from, &re, &text);
    }
    match send_as(&to, &from, &text, &re, &job, false) {
        Ok(said) => {
            out(&format!("{said}\n"));
            exit(0)
        }
        Err(e) => die(&e),
    }
}

/// A message to a session on this machine, as `pulsar agent send <to>
/// --from <from> -- <text>` sends one: the same checks, the same line in
/// the message log, the same delivery. Ok is what the command prints,
/// without its line end; Err is why it didn't go, as the command's
/// `pulsar: ...` line says it, without that prefix. Nothing is printed and
/// the run goes on either way. `announce` marks agent run's own notice
/// that a session started.
pub fn send(to: &str, from: &str, text: &str, announce: bool) -> Result<String, String> {
    send_as(to, from, text, "", "", announce)
}

/// send, answering the message `re` when one is given, or as the notice
/// that the job `job` ended.
fn send_as(to: &str, from: &str, text: &str, re: &str, job: &str, announce: bool) -> Result<String, String> {
    if to.is_empty() || to.starts_with('-') || !name_chars(to) {
        return Err(SEND_USAGE.into());
    }
    // from another machine's session it reads <session>@<machine>
    if from.matches('@').count() >= 2 || from.starts_with('@') || from.ends_with('@') {
        return Err("--from is a session's name".into());
    }
    if !from.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'@' || b == b'-') {
        return Err("--from is a session's name".into());
    }
    if !has_words(text) {
        return Err(SEND_USAGE.into());
    }
    if from == to {
        return Err("a session can't message itself".into());
    }
    if !running(to) {
        return Err(format!("{to} is not running (pulsar agent sessions)"));
    }
    if !(job.is_empty() || job.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')) {
        return Err("--job is a job's name".into());
    }
    if !name_chars(job) {
        return Err("--job is a job's name".into());
    }
    if !job.is_empty() {
        let jt = crate::job::job_get(job, "token").unwrap_or_default();
        let ok = !jt.is_empty()
            && common::env_str("PULSAR_JOB_TOKEN") == jt
            && crate::job::job_get(job, "notify").unwrap_or_default() == to;
        if !ok {
            return Err("--job is for Pulsar's own notice that a job ended, from that job".into());
        }
    }
    let d = sessions_dir();
    why(std::fs::create_dir_all(&d), &d)?;
    // one message at a time into a session's queue, until this is done
    let _queue = hold(&format!("{d}/{to}.lock"), &format!("{to}'s messages are busy; try again"))?;
    let at = now();
    // the switch and the cap hold for every sender, named or not; Pulsar's
    // own job notices are one per job and only to the session that asked
    if job.is_empty() && agent_conf_get("messages").as_deref() == Some("off") {
        return Err(OFF.into());
    }
    let log = logged_or_err()?;
    if job.is_empty() {
        let Some(recent) = prog::recent(&log, from, to, &Value::from(at.wrapping_sub(600))) else {
            return Err(format!("could not read the message log {}", msg_log()));
        };
        if !common::int_or_say(&msg_cap()).is_some_and(|cap| (recent as i64) < cap) {
            let who = if from.is_empty() { "a sender that gave no name" } else { from };
            return Err(format!("{who} has sent {to} {recent} messages in 10 minutes; that's the limit (a loop?)"));
        }
    }
    if !re.is_empty() {
        if !is_id(re) {
            return Err("--reply-to is a message's id (pulsar agent inbox)".into());
        }
        if prog::any_id(&log, re) != Some(true) {
            return Err(format!("no message {re} (pulsar agent inbox)"));
        }
    }
    let id = new_id(at)?;
    // auto: sent while delivery was Automatic, so it goes in on its own
    let mode = delivery_mode();
    let line = crate::jv::compact(&prog::line(&id, Value::from(at), from, to, text, re, job, mode == "automatic", announce));
    let held = log_lock()?;
    add(&msg_log(), &format!("{line}\n"))?;
    log_trim()?;
    drop(held);
    if mode != "automatic" {
        // nothing left where a hook would hand it over
        mail_clear(to)?;
        return Ok(format!(
            "staged for {to} ({id}): it reaches the agent when you paste it in from the Agents app, or tell the agent to read its inbox"
        ));
    }
    deliver_now(to, &id)
}

/// agent send <session>@<machine>: that machine's own agent stage, then
/// logged here under the id it has there.
fn send_remote(to: &str, from: &str, re: &str, text: &str) -> ! {
    let (rname, rm) = (&to[..to.rfind('@').unwrap_or(0)], &to[to.rfind('@').map_or(0, |i| i + 1)..]);
    if rname.is_empty() || rname.starts_with('-') || !name_chars(rname) {
        die(SEND_USAGE);
    }
    if rm.is_empty() || !rm.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        die(SEND_USAGE);
    }
    if !name_chars(from) {
        die("--from is a session's name here");
    }
    if !has_words(text) {
        die(SEND_USAGE);
    }
    if agent_conf_get("messages").as_deref() == Some("off") {
        die(OFF);
    }
    // this machine's short name, in lower case, anything but a-z 0-9 - a -
    let (st, h) = run::capture(Command::new("hostname").arg("-s"), None, true);
    let h: Vec<u8> = h
        .iter()
        .map(|b| b.to_ascii_lowercase())
        .map(|b| if b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'\n' { b } else { b'-' })
        .collect();
    let here_name = if st == 0 { run::trimmed(&h) } else { String::new() };
    let mut fwd: Vec<String> = vec!["stage".into(), rname.into()];
    if !from.is_empty() {
        fwd.push("--from".into());
        fwd.push(format!("{from}@{}", if here_name.is_empty() { "here" } else { &here_name }));
    }
    if !re.is_empty() {
        fwd.push("--reply-to".into());
        fwd.push(re.into());
    }
    fwd.push("--".into());
    fwd.push(text.into());
    let at = now();
    let (st, o) = machine_exec(rm, &fwd);
    if st != 0 {
        if o.contains("unknown agent command: stage") {
            die(&format!(
                "{rm} runs an older Pulsar, which types messages into the agent's prompt; update {rm} to message it"
            ));
        }
        die(if o.is_empty() { format!("could not reach {rm}") } else { o }.as_str());
    }
    // logged here once it's there, under the id it has there (the ids in
    // brackets on the first line that has one), so the Inbox lists it as sent
    let there = regex::Regex::new(r"\(m[0-9]*-[0-9a-f]*\)").expect("a pattern");
    let mut id = o
        .split('\n')
        .find(|l| there.is_match(l))
        .map(|l| there.find_iter(l).map(|m| m.as_str().replace(['(', ')'], "")).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default();
    if id.is_empty() {
        id = must(new_id(at));
    }
    let held = must(log_lock());
    let line = crate::jv::compact(&prog::line(&id, Value::from(at), from, to, text, re, "", false, false));
    must(add(&msg_log(), &format!("{line}\n")));
    drop(held);
    out(&format!("{o}\n"));
    exit(0)
}

/// The Agents app's inbox, across every session: `op` on the messages
/// `ids`.
fn inbox_manage(json: bool, op: &str, ids: &[String]) -> ! {
    let held = must(log_lock());
    purge(None);
    let log = must(logged_or_err());
    let trash = msg_trash();
    let d = sessions_dir();
    if op == "everyone" {
        drop(held);
        if !json {
            die("--everyone is for the Agents app; add --json");
        }
        // "<session> <id>" a line, for every message a session has read
        let mut reads = String::new();
        for f in common::matches(&d, "*.read") {
            if !common::exists(&f) {
                continue;
            }
            let b = Path::new(&f).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let text = String::from_utf8_lossy(&or_die(std::fs::read(&f), &f)).into_owned();
            if text.is_empty() {
                continue;
            }
            for l in text.strip_suffix('\n').unwrap_or(&text).split('\n') {
                reads.push_str(&format!("{b} {l}\n"));
            }
        }
        let Some(all) = prog::everyone(&log, &reads, &text_or_none(&trash)) else { exit(5) };
        out(&format!("{}\n", crate::jv::compact(&Value::Array(all))));
        exit(0);
    }
    if op == "empty-trash" {
        let k = trashed().map_or(0, |t| t.split(' ').filter(|i| !i.is_empty()).count());
        purge(Some(now().wrapping_add(1)));
        drop(held);
        out(&format!("deleted {k} message{} for good\n", if k == 1 { "" } else { "s" }));
        exit(0);
    }
    let now = now();
    let mut touched: Vec<String> = Vec::new();
    for i in ids {
        let Some(to) = prog::to_of(&log, i) else { exit(5) };
        if to.is_empty() {
            die(&format!("no message {i} (pulsar agent inbox --everyone --json)"));
        }
        if !to.contains('@') && name_chars(&to) && !touched.contains(&to) {
            touched.push(to.clone());
        }
        match op {
            "delete" => {
                if !text_or_none(&trash).split('\n').any(|l| l.starts_with(&format!("{i} "))) {
                    must(add(&trash, &format!("{i} {now}\n")));
                }
            }
            "restore" => {
                if common::is_file(&trash) {
                    drop_lines(&trash, |l| l.starts_with(format!("{i} ").as_bytes()));
                }
            }
            _ => {
                // a message to another machine's session is read there
                if to.contains('@') || !name_chars(&to) {
                    continue;
                }
                let rf = format!("{d}/{to}.read");
                if op == "set-read" {
                    if !text_or_none(&rf).split('\n').any(|l| l == i) {
                        must(add(&rf, &format!("{i}\n")));
                    }
                } else if common::is_file(&rf) {
                    drop_lines(&rf, |l| l == i.as_bytes());
                }
            }
        }
    }
    drop(held);
    for to in &touched {
        mail_refresh(to);
    }
    let what = match op {
        "set-read" => "marked read",
        "set-unread" => "marked unread",
        "delete" => "deleted",
        "restore" => "restored",
        _ => "",
    };
    out(&format!("{what} {} message{}\n", ids.len(), if ids.len() == 1 { "" } else { "s" }));
    exit(0)
}

/// --take ... --paste <into>: only into a pane whose program asked for
/// bracketed paste; a pane scrolled back is brought down first.
fn inbox_paste_ready(p: &str) {
    if !running(p) {
        die(&format!("{p} is not running"));
    }
    let t = format!("={p}:");
    let ask = || {
        let (st, f) =
            run::text(&mut atmux(&["display-message", "-p", "-t", &t, "#{pane_in_mode} #{bracket_paste_flag}"]), None, true);
        if st == 0 {
            f
        } else {
            String::new()
        }
    };
    let mut f = ask();
    if f.split(' ').next() == Some("1") {
        run::status_quiet(&mut atmux(&["copy-mode", "-q", "-t", &t]));
        f = ask();
    }
    if f != "0 1" {
        die(&format!(
            "the program in {p} isn't taking a paste now (it didn't ask for bracketed paste, so each line would run): Copy them instead, nothing was taken"
        ));
    }
}

/// pulsar agent inbox [<session>] [--unread] [--keep] [--take <id>...
/// [--paste <into>]] [--mark-read] [--json]; and the Agents app's inbox,
/// every session's at once: --everyone --json, --set-read, --set-unread,
/// --delete, --restore <id>..., --empty-trash.
pub fn agent_inbox(json: bool, args: &[String]) -> ! {
    let (mut n, mut unread, mut keep, mut markall, mut op, mut paste) =
        (String::new(), false, false, false, String::new(), String::new());
    let (mut take, mut ids): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let next = args.get(i + 1);
        match a {
            "--unread" => unread = true,
            "--keep" => keep = true,
            "--mark-read" => markall = true,
            "--paste" => {
                let Some(v) = next else { die(INBOX_USAGE) };
                if v.is_empty() || v.starts_with('-') || !name_chars(v) {
                    die("--paste names the session it goes into");
                }
                paste = v.clone();
                i += 1;
            }
            "--everyone" | "--empty-trash" => {
                if !op.is_empty() {
                    die(INBOX_USAGE);
                }
                op = a[2..].into();
            }
            "--set-read" | "--set-unread" | "--delete" | "--restore" => {
                if !(op.is_empty() || op == a[2..]) {
                    die(INBOX_USAGE);
                }
                op = a[2..].into();
                let Some(v) = next else { die(INBOX_USAGE) };
                if !is_id(v) {
                    die(&format!("{a} takes a message's id (pulsar agent inbox)"));
                }
                ids.push(v.clone());
                i += 1;
            }
            "--take" => {
                let Some(v) = next else { die(INBOX_USAGE) };
                if !is_id(v) {
                    die("--take is a message's id (pulsar agent inbox)");
                }
                take.push(v.clone());
                i += 1;
            }
            "-h" | "--help" => {
                out(&format!("{INBOX_USAGE}\n"));
                exit(0)
            }
            x if x.starts_with('-') => die(INBOX_USAGE),
            _ => {
                if !n.is_empty() {
                    die(INBOX_USAGE);
                }
                n = a.into();
            }
        }
        i += 1;
    }
    if !op.is_empty() {
        if !(n.is_empty() && take.is_empty() && !markall) {
            die(INBOX_USAGE);
        }
        inbox_manage(json, &op, &ids);
    }
    if n.is_empty() {
        n = whoami_sub().unwrap_or_else(|| die("which session? pulsar agent inbox <session>"));
    }
    if !name_chars(&n) {
        die(INBOX_USAGE);
    }
    let held = must(log_lock());
    purge(None);
    drop(held);
    let d = sessions_dir();
    let read = format!("{d}/{n}.read");
    let trash = must(why(trashed(), &msg_trash()));
    if markall {
        if !take.is_empty() {
            die("--take or --mark-read, not both");
        }
        // every message to it that is neither read nor deleted
        let seen = text_or_none(&read);
        let seen: std::collections::HashSet<&str> = seen.split('\n').chain(trash.split(' ')).filter(|i| !i.is_empty()).collect();
        let new: Vec<String> =
            prog::ids_to(&logged_or_none(), &n).into_iter().filter(|i| !i.is_empty() && !seen.contains(i.as_str())).collect();
        let held = must(log_lock());
        if !new.is_empty() {
            must(add(&read, &format!("{}\n", new.join("\n"))));
        }
        drop(held);
        mail_refresh(&n);
        let k = new.len();
        out(&format!("marked {k} message{} to {n} read\n", if k == 1 { "" } else { "s" }));
        exit(0);
    }
    if !paste.is_empty() && take.is_empty() {
        die("--paste goes with --take");
    }
    if !take.is_empty() {
        // an id given twice is taken once
        let mut once: Vec<String> = Vec::new();
        for t in take {
            if !once.contains(&t) {
                once.push(t);
            }
        }
        let take = once;
        if !paste.is_empty() {
            inbox_paste_ready(&paste);
        }
        let want = format!(" {} ", take.join(" "));
        let got = prog::take(&must(logged_or_err()), &n, &want, &trash);
        if got.len() != take.len() {
            die(&format!("not every one of {} is a message to {n} (pulsar agent inbox {n})", take.join(" ")));
        }
        or_die(std::fs::create_dir_all(&d), &d);
        let Some(text) = prog::inbox_text(&got) else { die("could not read the messages") };
        out(&format!("{text}\n"));
        let held = must(log_lock());
        must(add(&read, &take.iter().map(|t| format!("{t}\n")).collect::<String>()));
        drop(held);
        mail_refresh(&n);
        exit(0);
    }
    // reading another session's inbox doesn't mark its messages read
    let me = whoami_sub().unwrap_or_default();
    if !(n == me || me.is_empty()) {
        keep = true;
    }
    let rows_v = prog::rows(&logged_or_none(), &n, &text_or_none(&read), &trash, unread).unwrap_or_default();
    let rows = crate::jv::compact(&Value::Array(rows_v.clone()));
    if !keep {
        let held = must(log_lock());
        let Some(ids) = prog::unread_ids(&rows_v, &n) else { exit(5) };
        must(add(&read, &ids.iter().map(|i| format!("{i}\n")).collect::<String>()));
        drop(held);
        mail_refresh(&n);
    }
    if json {
        out(&format!("{rows}\n"));
        exit(0);
    }
    if rows_v.is_empty() {
        out(&format!("no messages{} for {n}\n", if unread { " unread" } else { "" }));
        exit(0);
    }
    for r in &rows_v {
        match prog::listed(r, &n) {
            Some(l) => out(&format!("{l}\n")),
            None => exit(5),
        }
    }
    exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_the_last_line_with_its_key_spaces_around_the_equals_left_out() {
        let conf = b"messages = on\ndelivery=human\n delivery = x\ndelivery  =   automatic  = more\nannounce =\ncap\nlast = a b  ";
        assert_eq!(conf_value(conf, "delivery").as_deref(), Some(&b"automatic"[..]));
        assert_eq!(conf_value(conf, "messages").as_deref(), Some(&b"on"[..]));
        assert_eq!(conf_value(conf, "last").as_deref(), Some(&b"a b  "[..]));
        // a key with no value, a line with no =, a key that isn't there
        assert_eq!(conf_value(conf, "announce"), None);
        assert_eq!(conf_value(conf, "cap"), None);
        assert_eq!(conf_value(conf, "nosuch"), None);
        // a later line with no value takes the earlier one's away
        assert_eq!(conf_value(b"k = v\nk =\n", "k"), None);
        assert_eq!(conf_line(b" delivery = x"), (&b" delivery"[..], &b"x"[..]));
    }

    #[test]
    fn the_trash_gives_each_lines_id_between_spaces() {
        assert_eq!(trashed_in("m1-a 17\n\n  m2-b\t18\nm3-c\n"), " m1-a m2-b m3-c  ");
        assert_eq!(trashed_in(""), "  ");
    }
}
