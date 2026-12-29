//! What agent notify does with messages between sessions: the delivery
//! setting, the mail a Claude or agy session's Stop hook takes (read, then
//! written again with what came since), and Automatic delivery's typing
//! into an agent at its prompt.
//!
//! The rules are messages.rs's, whose settings, trash and log filters
//! (conf_value, trashed_in, prog) this uses; the paths here are bytes, as
//! in the rest of agent notify (a home need not be UTF-8).

use super::*;
use crate::messages::prog;

fn msg_log() -> B {
    join(&[&agent_sessions(), b"/messages.log"])
}

fn msg_trash() -> B {
    join(&[&agent_sessions(), b"/messages.trash"])
}

/// human (the default) or automatic, from agent.conf's `delivery = ...`.
pub(super) fn delivery_mode() -> &'static str {
    let conf = agent_conf();
    let d = if readable(&conf) {
        std::fs::read(path(&conf)).ok().and_then(|t| crate::messages::conf_value(&t, "delivery"))
    } else {
        None
    };
    if d.as_deref() == Some(&b"automatic"[..]) {
        "automatic"
    } else {
        "human"
    }
}

/// An agent at its own prompt after a turn: Claude's Stop, or the
/// turn-end hooks Pulsar gives the others (Waiting).
pub(super) fn at_prompt(event: &[u8]) -> bool {
    event == b"Stop" || event == b"Waiting"
}

fn deliverable_agent(a: &[u8]) -> bool {
    matches!(a, b"claude" | b"agy" | b"codex" | b"opencode")
}

/// Where a session's Stop hook looks for its mail. Claude's in your home
/// (<conversation>.mail), agy's beside the session's record. Never in a
/// sandbox's home: every sandboxed session shares it and can write it.
fn mail_path(n: &[u8]) -> Option<B> {
    if session_val(n, "sandbox") == b"on" {
        return None;
    }
    match session_get(n, "agent")?.as_slice() {
        b"claude" => {
            let id = hook_id(n).filter(|i| !i.is_empty())?;
            Some(join(&[&env_b("HOME"), b"/", ALERTS_REL, b"/", &id, b".mail"]))
        }
        b"agy" => Some(join(&[&agent_sessions(), b"/", n, b".mail"])),
        _ => None,
    }
}

/// The messages to a session that go in on their own (sent under
/// Automatic, not read, not deleted), oldest first; none when the log
/// can't be read.
fn msg_pending(n: &[u8]) -> Vec<crate::jv::Value> {
    let log = msg_log();
    if !is_file(&log) {
        return Vec::new();
    }
    let Ok(log) = std::fs::read(path(&log)) else { return Vec::new() };
    // a log that names nobody of that name has nothing for it
    let needle = join(&[b"\"to\":\"", n, b"\""]);
    if !log.windows(needle.len()).any(|w| w == needle) {
        return Vec::new();
    }
    let read = lossy(&std::fs::read(path(&join(&[&agent_sessions(), b"/", n, b".read"]))).unwrap_or_default());
    let trash = msg_trash();
    let trash = if is_file(&trash) { std::fs::read(path(&trash)).unwrap_or_default() } else { B::new() };
    prog::pending(&prog::objects(&log), &lossy(n), &read, &crate::messages::trashed_in(&lossy(&trash)))
}

/// Whether anything waits to go into a session on its own.
pub(super) fn waits(n: &[u8]) -> bool {
    !msg_pending(n).is_empty()
}

/// The messages as the agent reads them; None for one of the wrong shape.
fn inbox_text(pending: &[crate::jv::Value]) -> Option<B> {
    prog::inbox_text(pending).map(|t| run::trimmed_bytes(t.as_bytes()))
}

/// What's given, done under the message log's lock: one rewrite of the
/// log or the trash at a time, and no append during one.
fn with_msg_lock(f: impl FnOnce()) {
    let sessions = agent_sessions();
    let _ = std::fs::create_dir_all(path(&sessions));
    let lock = join(&[&sessions, b"/messages.lock"]);
    let fd = common::or_die(open_fd(&lock), &lossy(&lock));
    if run::status(Command::new("flock").args(["-w", "10", &fd.to_string()])) != 0 {
        die("the message log is busy; try again");
    }
    f();
    unsafe { libc::close(fd) };
}

/// Those messages to a session marked read: they reached the agent.
fn msg_mark_delivered(n: &[u8], ids: &[B]) {
    if ids.is_empty() {
        return;
    }
    with_msg_lock(|| {
        let f = join(&[&agent_sessions(), b"/", n, b".read"]);
        let mut data = B::new();
        for i in ids {
            data.extend_from_slice(i);
            data.push(b'\n');
        }
        warn(std::fs::OpenOptions::new().append(true).create(true).open(path(&f)).and_then(|mut h| h.write_all(&data)), &f);
    });
}

/// What waits for a session, as the answer its Stop hook gives: line 1 the
/// hook's JSON (Claude's "block", agy's "continue", the messages as the
/// reason), line 2 the ids it carries, then the messages. No file when
/// nothing waits or delivery is Human-Driven.
fn agent_mail_render(n: &[u8]) {
    let Some(m) = mail_path(n) else { return };
    let pending = if delivery_mode() == "automatic" { msg_pending(n) } else { Vec::new() };
    if pending.is_empty() {
        warn(gone(&m), &m);
        return;
    }
    let Some(text) = inbox_text(&pending) else { return };
    let word = if session_val(n, "agent") == b"agy" { "continue" } else { "block" };
    let json = crate::jv::compact(&crate::jv::json!({"decision": word, "reason": String::from_utf8_lossy(&text)}));
    let ids: String = prog::ids(&pending).iter().map(|i| format!("{i} ")).collect();
    if let Some(d) = path(&m).parent() {
        warn(std::fs::create_dir_all(d), d.as_os_str().as_bytes());
    }
    let tmp = join(&[&m, b".tmp"]);
    match std::fs::write(path(&tmp), join(&[json.as_bytes(), b"\n", ids.as_bytes(), b"\n", &text, b"\n"])) {
        Ok(()) => warn(std::fs::rename(path(&tmp), path(&m)), &m),
        Err(e) => warn(Err(e), &tmp),
    }
}

/// After a Stop hook (or Claude's waiter) took a session's mail: those
/// messages reached the agent, so they're read; what came since goes in
/// the next mail. False when nothing was taken.
pub(super) fn agent_mail_taken(n: &[u8]) -> bool {
    let Some(m) = mail_path(n) else { return false };
    let taken = join(&[&m, b".taken"]);
    if !is_file(&taken) {
        return false;
    }
    // its second line: the ids it carried, blanks between
    let text = std::fs::read(path(&taken)).unwrap_or_else(|e| {
        warn(Err(e), &taken);
        B::new()
    });
    let ids: Vec<B> = text
        .split(|&b| b == b'\n')
        .nth(1)
        .unwrap_or(&[])
        .split(|&b| b == b' ' || b == b'\t')
        .filter(|w| !w.is_empty())
        .map(|w| w.iter().copied().filter(|&b| b != 0).collect())
        .collect();
    warn(gone(&taken), &taken);
    msg_mark_delivered(n, &ids);
    agent_mail_render(n);
    alert(n, None);
    if session_val(n, "agent") == b"agy" {
        atmux_quiet(&[o("set-option"), o("-u"), o("-t"), os(&win(n)), o("@pulsar-agy-idle")]);
    }
    true
}

/// Mail taken back before typing: renamed away, so a hook can't take it
/// too.
fn mail_cancel(n: &[u8]) {
    if let Some(m) = mail_path(n) {
        let c = join(&[&m, b".cancel"]);
        if std::fs::rename(path(&m), path(&c)).is_ok() {
            warn(gone(&c), &c);
        }
    }
}

/// Nothing left for a session's hooks to hand over (Human-Driven
/// delivery): its mail (<id>.mail for Claude, beside the record for agy)
/// and the queue an older Pulsar typed in (<session>.inbox). One that
/// can't be removed ends the run.
pub(super) fn mail_clear(n: &[u8]) {
    let s = agent_sessions();
    let mut files = vec![join(&[&s, b"/", n, b".inbox"]), join(&[&s, b"/", n, b".mail"])];
    if let Some(id) = hook_id(n).filter(|i| !i.is_empty()) {
        files.push(join(&[&env_b("HOME"), b"/", ALERTS_REL, b"/", &id, b".mail"]));
    }
    for f in files {
        common::or_die(gone(&f), &lossy(&f));
    }
}

/// What waits for a session, into its prompt as one message, then Enter.
/// Only under Automatic, outside a sandbox, into an agent still running in
/// its pane that asked for bracketed paste (an agent's prompt: a line end
/// stays in the text instead of running a line). The one place the CLI
/// types into a pane.
pub(super) fn agent_deliver(to: &[u8]) -> bool {
    if delivery_mode() != "automatic" {
        return false;
    }
    if session_val(to, "sandbox") == b"on" {
        return false;
    }
    let agent = session_val(to, "agent");
    if !deliverable_agent(&agent) {
        return false;
    }
    let t = win(to);
    // its agent exited: the pane is a shell now, where the text would run
    if !atmux_out(&[o("display"), o("-p"), o("-t"), os(&t), o("#{@pulsar-exited}")]).1.is_empty() {
        return false;
    }
    if atmux_out(&[o("display-message"), o("-p"), o("-t"), os(&t), o("#{pane_in_mode} #{bracket_paste_flag}")]).1 != b"0 1" {
        return false;
    }
    let pending = msg_pending(to);
    if pending.is_empty() {
        return false;
    }
    // typed: the mail is taken back first, so a hook can't give it again
    mail_cancel(to);
    let Some(text) = inbox_text(&pending) else { return false };
    let (r, h) = run::fed(text);
    let mut lb = atmux(&[o("load-buffer"), o("-b"), o("pulsar-message"), o("-")]);
    lb.stdin(Stdio::from(r));
    let st = run::status(&mut lb);
    drop(lb);
    let _ = h.join();
    if st != 0 {
        return false;
    }
    if run::status(&mut atmux(&[o("paste-buffer"), o("-p"), o("-d"), o("-b"), o("pulsar-message"), o("-t"), os(&t)])) != 0 {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    run::status(&mut atmux(&[o("send-keys"), o("-t"), os(&t), o("Enter")]));
    let ids: Vec<B> = prog::ids(&pending).into_iter().map(String::into_bytes).collect();
    msg_mark_delivered(to, &ids);
    // it has something to do now: not waiting or idle between turns
    alert(to, None);
    if agent == b"agy" {
        atmux_quiet(&[o("set-option"), o("-u"), o("-t"), os(&t), o("@pulsar-agy-idle")]);
    }
    true
}
