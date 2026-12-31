//! The window's rules, over plain data: what Agents, Inbox, Launcher,
//! StatusBar and the rows decide between widgets. Each returns
//! what to do (a command to run, a toast to show) and the window does it.

use pulsar_gui::json::{D, J};
use crate::logic;
use pulsar_gui::json::{self, Dict, Value};
use pulsar_gui::{pulsar, text, remember_machines, session_title, when};
use std::collections::{BTreeSet, HashSet};

// ------------------------------------------------- listing and connecting --
/// What the poll asks the window to do
#[derive(Debug, Clone, PartialEq)]
pub enum Eff {
    /// pulsar agent sessions --json, its answer to listed()
    ListSessions,
    /// pulsar machine ... sessions --json, its answer to remote_listed()
    Machines(Vec<String>),
    /// the Try Again toast of a machine that refused the key
    KeyToast(String),
    /// that toast, dismissed
    Dismiss(String),
    /// refresh() once the main loop is idle
    IdleRefresh,
    /// the state's machines_seen, written
    Remember(Dict),
    /// the list again, from the last local answer
    Apply,
}

/// The one session listing at a time, and the other machines' polls. A new
/// connection can put an SSH agent's prompt on screen (1Password's), so
/// there is one place that makes one, this poll, and only while the user is
/// at this window. Everything else is pulsar machine --no-connect. A key
/// that was refused isn't asked for again until Try Again: the prompt takes
/// the focus and gives it back, so coming to the front mustn't clear that.
#[derive(Debug, Default)]
pub struct Poll {
    pub listing: bool,
    pub list_again: bool,
    pub ticks: i64,
    /// pulsar machine list
    pub machines: Vec<String>,
    /// pulsar machine sessions --json
    pub remote: Option<Value>,
    /// machines that refused the key: not asked again until Try Again
    pub held: BTreeSet<String>,
    /// the machines poll under way: "connect" or "open"
    pub remote_busy: Option<&'static str>,
    /// the screen is
    pub locked: bool,
    /// machines with a Try Again toast up
    pub key_toasts: BTreeSet<String>,
}

impl Poll {
    pub fn may_connect(&self, front: bool) -> bool {
        front && !self.locked
    }

    /// One listing at a time: a slow one (many sessions, a long transcript
    /// to read) overlapped the next, and an older answer applied after a
    /// newer one flipped states back. Other machines every few polls, in
    /// the background; slower, and a gone machine costs its timeout.
    pub fn refresh(&mut self, front: bool) -> Vec<Eff> {
        let mut out = Vec::new();
        if self.listing {
            self.list_again = true;
        } else {
            self.listing = true;
            out.push(Eff::ListSessions);
        }
        self.ticks += 1;
        if !self.machines.is_empty() && self.ticks % 3 == 1 && self.remote_busy.is_none() {
            out.push(self.ask_machines(front));
        }
        out
    }

    pub fn ask_machines(&mut self, front: bool) -> Eff {
        let argv = if self.may_connect(front) {
            self.remote_busy = Some("connect");
            let mut a = vec![pulsar(), "machine".into(), "sessions".into(), "--json".into()];
            for m in &self.held {
                a.push("--hold".into());
                a.push(m.clone());
            }
            a
        } else {
            self.remote_busy = Some("open");
            vec![pulsar(), "machine".into(), "--no-connect".into(), "sessions".into(), "--json".into()]
        };
        Eff::Machines(argv)
    }

    /// The listing answered: whether to list again (a poll came meanwhile)
    pub fn listed(&mut self) -> bool {
        self.listing = false;
        std::mem::take(&mut self.list_again)
    }

    /// The user is at the window: what's closed connects now, not at the next poll.
    pub fn reconnect(&mut self, front: bool) -> Vec<Eff> {
        if !self.may_connect(front) || self.machines.is_empty() {
            return vec![];
        }
        let empty = Vec::new();
        let rows = self.remote.as_ref().and_then(|r| r.get("machines")).and_then(Value::as_array).unwrap_or(&empty);
        let any_closed = rows.iter().any(|r| r.get("ok").and_then(Value::as_bool) != Some(true) && !self.held.contains(r.get_str("name").unwrap_or_default()));
        if self.remote.is_none() || any_closed {
            self.ticks = 0;
            return self.refresh(front);
        }
        vec![]
    }

    pub fn set_locked(&mut self, locked: bool, front: bool) -> Vec<Eff> {
        self.locked = locked;
        if !locked {
            return self.reconnect(front);
        }
        vec![]
    }

    /// Whether a machine that refused the key gets a Try Again toast: one
    /// with sessions kept has its page, with Try Again; one with none, this
    pub fn key_toast(&mut self, m: &str, state: &Dict) -> bool {
        let kept = state.get("machines_seen").and_then(|s| s.get(m)).and_then(|v| v.get("sessions")).and_then(Value::as_array).is_some_and(|l| !l.is_empty());
        if kept || self.key_toasts.contains(m) {
            return false;
        }
        self.key_toasts.insert(m.to_string());
        true
    }

    /// The machines poll answered
    pub fn remote_listed(&mut self, ok: bool, out: &str, front: bool, state: &Dict, now: i64) -> Vec<Eff> {
        let asked = self.remote_busy.take();
        let mut effs = Vec::new();
        let Some(mut d @ Value::Object(_)) = (if ok { json::from_str::<Value>(out).ok() } else { None }) else { return effs };
        let mut closed = false;
        let last = self.remote.clone().unwrap_or(Value::Object(Dict::new()));
        let empty = Vec::new();
        let last_machines = last.get("machines").and_then(Value::as_array).unwrap_or(&empty).clone();
        let n = d.get("machines").and_then(Value::as_array).map_or(0, Vec::len);
        for i in 0..n {
            let r = d.get("machines").unwrap().as_array().unwrap()[i].clone();
            let m = r.get("name").cloned();
            let mut r = r;
            if r.get_str("why") == Some("full") && last_machines.iter().any(|x| x.get("name") == m.as_ref() && x.get("ok").and_then(Value::as_bool) == Some(true)) {
                // connected, with every channel in use (this app's own
                // terminals hold them): as it last answered, not offline
                r.set("ok", Value::Bool(true));
                let carried: Vec<Value> = last
                    .get("sessions")
                    .and_then(Value::as_array)
                    .unwrap_or(&empty)
                    .iter()
                    .filter(|s| s.get("machine") == m.as_ref())
                    .cloned()
                    .collect();
                let dd = d.as_object_mut().unwrap();
                if let Value::Array(l) = dd.entry("sessions").or_insert(Value::Array(vec![])) {
                    l.extend(carried);
                }
            }
            let name = m.as_ref().and_then(Value::as_str).unwrap_or_default().to_string();
            if r.get("ok").and_then(Value::as_bool) == Some(true) {
                self.held.remove(&name);
                if self.key_toasts.contains(&name) {
                    effs.push(Eff::Dismiss(name.clone()));
                }
            } else if r.get_str("why") == Some("refused") {
                self.held.insert(name.clone());
                if self.key_toast(&name, state) {
                    effs.push(Eff::KeyToast(name.clone()));
                }
            } else if self.held.contains(&name) {
                r.set("why", Value::from("refused")); // not asked, for that
            } else if r.get_str("why") == Some("closed") {
                closed = true;
            }
            if let Some(Value::Array(ms)) = d.as_object_mut().unwrap().get_mut("machines") {
                ms[i] = r;
            }
        }
        self.remote = Some(d.clone());
        // the window came to the front, or Try Again, while this was out
        if asked == Some("open") && closed && self.may_connect(front) {
            self.ticks = 0;
            effs.push(Eff::IdleRefresh);
        }
        // what each machine had when it last answered, for when it doesn't
        let seen = remember_machines(state.get("machines_seen"), Some(&d), now);
        let old = state.get("machines_seen").and_then(Value::as_object).cloned().unwrap_or_default();
        // written when what a machine has changes, and its time every few
        // minutes (that's all "seen 2 h ago" needs), not on every poll
        let changed = seen.iter().any(|(m, v)| {
            let o = old.get(m);
            v.get("sessions") != o.and_then(|o| o.get("sessions"))
                || v.get("at").and_then(Value::as_f64).unwrap_or(0.0) - o.and_then(|o| o.get("at")).and_then(Value::as_f64).unwrap_or(0.0) >= 300.0
        });
        if changed {
            effs.push(Eff::Remember(seen));
        }
        effs.push(Eff::Apply);
        effs
    }

    /// Try Again: not while one is being asked (a second click would be a
    /// second prompt)
    pub fn retry(&mut self, machine: Option<&str>) {
        if self.remote_busy != Some("connect") {
            if let Some(m) = machine {
                self.held.remove(m);
            }
            self.ticks = 0;
        }
    }

    /// Another machine's session's terminal ended: perhaps its connection
    /// did; the next listing asks the machines too
    pub fn remote_exited(&mut self) {
        self.ticks = 0;
    }

    /// pulsar machine list --json answered
    pub fn machines_listed(&mut self, ok: bool, out: &str) -> bool {
        let found = if ok { json::from_str::<Value>(out).ok() } else { None };
        self.machines = match found {
            Some(Value::Array(l)) => l.iter().map(|m| m.get_str("name").unwrap_or_default().to_string()).collect(),
            _ => vec![],
        };
        if !self.machines.is_empty() {
            self.ticks = 0;
            return true;
        }
        false
    }
}

/// The Try Again toast's title, as markup
pub fn key_toast_title(m: &str) -> String {
    glib::markup_escape_text(&format!("{m} didn't get your SSH key")).into()
}

/// The page for a session on a machine that isn't answering: (title, description)
pub fn offline_page(s: &Value, now: i64) -> (String, Option<String>) {
    let m = s.get_str("machine").unwrap_or_default().to_string();
    if s.get_str("offline") == Some("checking") {
        return (format!("Checking {m}"), None);
    }
    let w = when(s.get("seen_at"), now);
    let (mut title, mut why) = (format!("{m} isn't answering"), "It may be asleep, off, or on another network.".to_string());
    match s.get_str("offline") {
        Some("refused") => {
            title = format!("{m} didn't get your SSH key");
            why = "The request was canceled, timed out or wasn't accepted. Pulsar won't ask again until you click Try Again.".into();
        }
        Some("full") => {
            title = format!("The connection to {m} is full");
            why = "Close a terminal or shell that's open on it.".into();
        }
        Some("closed") => {
            title = format!("Not connected to {m}");
            why = "It connects when this window is in front.".into();
        }
        Some("failed") => {
            title = format!("{m} couldn't list its sessions");
            // the page's description is markup, and this is that machine's text
            why = match s.get_str_t("offline_error") {
                Some(e) => format!("It answered with an error: {}", glib::markup_escape_text(e)),
                None => "It answered, but not with a list of sessions. Its Pulsar may need an update.".into(),
            };
        }
        _ => {}
    }
    (title, Some(w.map(|w| format!("Last seen {w}. ")).unwrap_or_default() + &why))
}

// ------------------------------------------------------------------- wheel --
/// What a terminal's wheel asks for
#[derive(Debug, Clone, PartialEq)]
pub enum WheelEff {
    /// tmux display -c <tty> -p #{pane_id}, its answer to pane_found()
    AskPane(Vec<String>),
    /// tmux display -p -t <pane> "...", its answer to wheel_go()
    AskWheel { pane: String, argv: Vec<String> },
    /// tmux <cmd>, not waited for
    Spawn(Vec<String>),
}

/// A terminal's wheel, kept with it: the tmux pane it shows (asked off the
/// main loop: the window must never wait on tmux, which after a resume can
/// be slow to answer; a wait here froze the whole app, 2026-11-29), the
/// lines the wheel has added up to, and whether it is scrolled back.
#[derive(Debug, Default, Clone)]
pub struct Wheel {
    pub pane: Option<String>,
    pub pane_asking: bool,
    pub pane_tried: f64,
    pub wheel: i64,
    pub wheel_busy: bool,
    pub scrolled: bool,
}

fn tmux(args: &[&str]) -> Vec<String> {
    let mut a = vec!["tmux".to_string(), "-L".into(), pulsar_gui::TMUX_SOCKET.clone()];
    a.extend(args.iter().map(|s| s.to_string()));
    a
}

impl Wheel {
    /// The pane, or None until tmux has answered; a failed lookup (the
    /// client not attached yet) is tried again, but not on every event.
    pub fn pane(&mut self, now: f64, tty: impl FnOnce() -> Option<String>, effs: &mut Vec<WheelEff>) -> Option<String> {
        if self.pane.is_some() {
            return self.pane.clone();
        }
        if self.pane_asking || now - self.pane_tried < 2.0 {
            return None;
        }
        let tty = tty()?;
        self.pane_tried = now;
        self.pane_asking = true;
        effs.push(WheelEff::AskPane(tmux(&["display", "-c", &tty, "-p", "#{pane_id}"])));
        None
    }

    pub fn pane_found(&mut self, ok: bool, out: &str) -> Vec<WheelEff> {
        self.pane_asking = false;
        let pane = if ok { (out).trim() } else { "" };
        self.pane = pane.starts_with('%').then(|| pane.to_string());
        match self.pane.clone() {
            None => {
                self.wheel = 0;
                vec![]
            }
            Some(p) if self.wheel != 0 && !self.wheel_busy => vec![self.ask(&p)],
            _ => vec![],
        }
    }

    /// The wheel over a local session's terminal: a touchpad sends dozens
    /// of these a second; they add up here, and one question to tmux at a
    /// time, off the main loop, spends them. While the pane is still being
    /// looked up they wait for it. (handled, what to run)
    pub fn scroll(&mut self, dy: f64, now: f64, tty: impl FnOnce() -> Option<String>) -> (bool, Vec<WheelEff>) {
        let mut effs = Vec::new();
        let pane = self.pane(now, tty, &mut effs);
        if dy == 0.0 || !(pane.is_some() || self.pane_asking) {
            return (false, effs);
        }
        self.wheel += (if dy < 0.0 { -1 } else { 1 }) * ((dy.abs() * 3.0).round_ties_even() as i64).max(1);
        if let Some(p) = pane {
            if !self.wheel_busy {
                effs.push(self.ask(&p));
            }
        }
        (true, effs)
    }

    fn ask(&mut self, pane: &str) -> WheelEff {
        self.wheel_busy = true;
        WheelEff::AskWheel {
            pane: pane.to_string(),
            argv: tmux(&["display", "-p", "-t", pane, "#{pane_in_mode} #{mouse_any_flag} #{mouse_sgr_flag} #{alternate_on}"]),
        }
    }

    pub fn go(&mut self, ok: bool, out: &str, pane: &str, cell: (i64, i64)) -> Vec<WheelEff> {
        self.wheel_busy = false;
        let lines = std::mem::take(&mut self.wheel);
        let words = if ok { (out).split_whitespace().collect::<Vec<_>>() } else { vec![] };
        if words.len() != 4 {
            return vec![];
        }
        if lines == 0 {
            return vec![];
        }
        let (mode, mouse, sgr, alt) = (words[0], words[1], words[2], words[3]);
        let mut effs = Vec::new();
        if let Some(cmd) = logic::wheel_command(pane, lines < 0, lines.abs(), mode == "1", mouse == "1" && sgr == "1", alt == "1", cell) {
            if mode == "1" || (lines < 0 && cmd[0] == "copy-mode") {
                self.scrolled = true;
            }
            let mut a = tmux(&[]);
            a.extend(cmd);
            effs.push(WheelEff::Spawn(a));
        } else if mode == "0" && lines > 0 {
            self.scrolled = false;
        }
        if self.wheel != 0 {
            effs.push(self.ask(pane));
        }
        effs
    }
}

// --------------------------------------------------------------- terminals --
/// The environment a session's terminal starts with. PULSAR_AGENT_VIEW:
/// attach through the app's own view of the session (agent attach: no
/// tmux keys, menus or status line here; a terminal attached elsewhere
/// keeps them). wheel_keys: the wheel as keys typed into the view, when
/// that machine's CLI takes them (its sessions say so): then its mouse is
/// off there, as here. Never to an older one, where they would be typed to
/// the agent. Another machine's view is tagged, so this app can mark it
/// hidden there.
pub fn spawn_env(tag: Option<&str>, wheel_keys: bool) -> Vec<String> {
    let mut env = vec!["TMUX=".to_string(), "TERM_PROGRAM=pulsar-agents".into(), "PULSAR_AGENT_VIEW=1".into()];
    if wheel_keys {
        env.push("PULSAR_AGENT_VIEW_WHEEL=keys".into());
    }
    if let Some(t) = tag {
        env.push(format!("PULSAR_AGENT_VIEW_TAG={t}"));
    }
    env
}

/// A terminal as the size rule sees it
#[derive(Debug, Clone)]
pub struct TermSize {
    pub machine: Option<String>,
    pub shown: bool,
    pub dead: bool,
    pub tag: Option<String>,
    pub sized: bool,
    /// what its machine was last told ("shown" until told otherwise)
    pub view_sent: String,
    pub tty: Option<String>,
}

/// Only the terminal on screen counts toward its window's size: the hidden
/// ones keep the size they last had, and a window follows the client typed
/// in last (agent sizes), so they're marked ignore-size. On another
/// machine, its CLI marks them, found by the view's tag, and only when that
/// changes (each is a call over ssh). The commands to start, not waited for.
pub fn sizes(terms: &mut [TermSize]) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for t in terms.iter_mut() {
        if t.dead {
            continue;
        }
        if let Some(m) = &t.machine {
            let want = if t.shown { "shown" } else { "hidden" };
            if let Some(tag) = &t.tag {
                if t.sized && t.view_sent != want {
                    t.view_sent = want.into();
                    out.push(vec![
                        pulsar(),
                        "machine".into(),
                        "--no-connect".into(),
                        "exec".into(),
                        m.clone(),
                        "--".into(),
                        "agent".into(),
                        "sizes".into(),
                        "--view".into(),
                        tag.clone(),
                        want.into(),
                    ]);
                }
            }
            continue;
        }
        let Some(tty) = &t.tty else { continue };
        let flag = if t.shown { "!ignore-size" } else { "ignore-size" };
        out.push(tmux(&["refresh-client", "-t", tty, "-f", flag]));
    }
    out
}

/// A shell for the panel: (argv, folder) — a login shell in the session's
/// folder, or on its machine, there.
pub fn shell_argv(s: &Value) -> (Vec<String>, String) {
    if let Some(m) = s.get_str_t("machine") {
        let mut argv = vec![pulsar(), "machine".into(), "--no-connect".into(), "shell".into(), m.into()];
        if let Some(d) = s.get_str_t("dir") {
            argv.push("--dir".into());
            argv.push(d.into());
        }
        return (argv, text::home_dir());
    }
    let shell = match std::env::var("SHELL") {
        Ok(s) if !s.is_empty() => s,
        _ => "/bin/bash".into(),
    };
    let cwd = match s.get_str_t("dir") {
        Some(d) if std::path::Path::new(d).is_dir() => d.to_string(),
        _ => text::home_dir(),
    };
    (vec![shell, "-l".into()], cwd)
}

/// A shell's environment: not inside the agents' tmux, and not taken for
/// an agent's pane
pub const SHELL_ENV: [&str; 4] = ["TMUX=", "PULSAR_TTY=", "PULSAR_SESSION_RECORD=", "PULSAR_PANE_ARGV="];

/// What still runs in a shell tab, by name where it can be told, or ""
/// when the shell sits at its prompt. Here: the terminal's foreground
/// process group is a command's, not the shell's. On another machine (the
/// local process is ssh), or wherever the shell reports its commands: one
/// started with no prompt since.
pub fn shell_busy(dead: bool, child_pid: i32, pty_fd: Option<i32>, running: bool) -> String {
    if dead {
        return String::new();
    }
    let pg = pty_fd.map(|fd| unsafe { libc::tcgetpgrp(fd) }).filter(|p| *p > 0).unwrap_or(0);
    if child_pid > 0 && pg > 0 && pg != child_pid {
        let words: Vec<String> = match std::fs::File::open(format!("/proc/{pg}/cmdline")) {
            Ok(f) => {
                let mut b = Vec::new();
                let _ = std::io::Read::read_to_end(&mut std::io::Read::take(f, 4096), &mut b);
                b.split(|c| *c == 0).filter(|w| !w.is_empty()).map(|w| String::from_utf8_lossy(w).into_owned()).collect()
            }
            Err(_) => vec![],
        };
        let name = words.join(" ");
        if (&name).chars().count() > 60 {
            return format!("{}…", text::first_chars(&name, 57));
        }
        return if name.is_empty() { "a command".into() } else { name };
    }
    if running {
        "a command".into()
    } else {
        String::new()
    }
}

/// The close dialog's text for a shell running `what`
pub fn shell_close_body(what: &str) -> String {
    if what == "a command" {
        "A command is still running in this shell. Closing the tab stops it.".into()
    } else {
        format!("\u{201c}{what}\u{201d} is still running in this shell. Closing the tab stops it.")
    }
}

/// A closed tab's shell, hung up: ended, not left running (Vte.Pty.close()
/// is a no-op now, so a closed tab's shell, a remote one's ssh too, lived
/// on). The shell leads its own session; SIGHUP is what a terminal closing
/// sends it.
pub fn shell_end(child_pid: i32) {
    if child_pid > 0 {
        unsafe {
            libc::killpg(child_pid, libc::SIGHUP);
        }
    }
}

// -------------------------------------------------------------- the sidebar --
/// A session row's marks for its state: (your-turn, tile needs, sub needs,
/// tile working, offline, dot unseen, dot waiting, dot shown, corner dot
/// shown, stopped)
#[derive(Debug, Clone, PartialEq)]
pub struct RowMarks {
    pub your_turn: bool,
    pub needs: bool,
    pub working: bool,
    pub offline: bool,
    pub unseen: bool,
    pub waiting: bool,
    pub dot: bool,
    pub cdot: bool,
    pub stopped: bool,
}

/// Messages staged for a session want you too: the neutral dot, as an
/// unseen change has (the status line says which). Stopped: the icon and
/// title step back; the status line stays readable.
pub fn row_marks(s: &Value, unseen: bool, compact: bool) -> RowMarks {
    let st = s.get_str("state");
    let waiting = st == Some("waiting");
    let staged = s.get("staged").and_then(Value::as_f64).unwrap_or(0.0) > 0.0;
    let unseen = unseen || staged;
    RowMarks {
        your_turn: waiting,
        needs: waiting,
        working: st == Some("running"),
        offline: s.get_str_t("offline").is_some(),
        unseen: unseen && !waiting,
        waiting,
        dot: (unseen || waiting) && !compact,
        cdot: (unseen || waiting) && compact,
        stopped: st == Some("ended") && !unseen,
    }
}

/// A folded group's dot: (shown, "waiting", "unseen") — the accent only
/// when a session in it waits for you; an unseen change or a staged
/// message, the neutral one.
pub fn group_dot(waiting: bool, other: bool, collapsed: bool) -> (bool, bool, bool) {
    ((waiting || other) && collapsed, waiting, other && !waiting)
}

/// The sessions waiting for you, or with messages to pass on, in the
/// sidebar's order, folded groups included.
pub fn needing(groups: &[(String, Vec<&Value>)], kind: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (_, ss) in groups {
        for s in ss {
            if s.get("archived").is_some_and(Value::is_number) || s.get_str("state") == Some("offline") {
                continue;
            }
            let staged = s.get("staged").and_then(Value::as_i64).is_some_and(|k| k > 0);
            if (kind == "waiting" && s.get_str("state") == Some("waiting")) || (kind == "messages" && staged) {
                out.push(s.get_str("name").unwrap_or_default().to_string());
            }
        }
    }
    out
}

/// Filter project groups by search query (title, name, project, agent,
/// machine) and/or waiting-only state. Empty groups are dropped.
pub fn filter_groups(groups: Vec<(String, Vec<Value>)>, query: &str, waiting_only: bool) -> Vec<(String, Vec<Value>)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() && !waiting_only {
        return groups;
    }
    let mut out = Vec::new();
    for (p, ss) in groups {
        let p_low = p.to_lowercase();
        let kept: Vec<Value> = ss
            .into_iter()
            .filter(|s| {
                if waiting_only && s.get_str("state") != Some("waiting") {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let title = session_title(s).to_lowercase();
                let name = s.get_str("name").unwrap_or_default().to_lowercase();
                let agent = s.get_str("agent").unwrap_or_default().to_lowercase();
                let short = logic::short_agent(s.get_str("agent")).to_lowercase();
                let full_agent = pulsar_gui::agent_name(s.get_str("agent").unwrap_or_default()).unwrap_or_default().to_lowercase();
                let machine = s.get_str("machine").unwrap_or_default().to_lowercase();
                title.contains(&q)
                    || name.contains(&q)
                    || p_low.contains(&q)
                    || agent.contains(&q)
                    || short.contains(&q)
                    || full_agent.contains(&q)
                    || machine.contains(&q)
            })
            .collect();
        if !kept.is_empty() {
            out.push((p, kept));
        }
    }
    out
}

/// The archived sessions' button's words: (compact tooltip / label)
pub fn archived_label(n: usize) -> String {
    format!("Archived · {n}")
}

/// The Inbox button's tooltip for k messages waiting
pub fn inbox_tooltip(k: i64) -> String {
    if k != 0 {
        format!("Inbox · {k} waiting (Ctrl+Shift+I)")
    } else {
        "Inbox (Ctrl+Shift+I)".into()
    }
}

// --------------------------------------------------------------- launcher --
/// A new session's name and title: the Name typed (its words), else the
/// prompt's first words, else the folder's; never a session's name, nor a
/// branch or worktree the repository has.
pub fn launch_name(given_raw: &str, prompt: &str, taken: &HashSet<String>, folder: &str) -> (String, Option<String>) {
    let given = text::squeeze(given_raw);
    let mut name = pulsar_gui::slug_name(&given, taken, 6);
    if name.is_empty() {
        name = pulsar_gui::slug_name(prompt, taken, 4);
    }
    if name.is_empty() {
        name = pulsar_gui::session_name_for(Some(folder), taken);
    }
    let title = if !given.is_empty() { given } else { pulsar_gui::title_from_prompt(prompt, 48) };
    (name, (!title.is_empty()).then_some(title))
}

/// The project's remembered choices: {"agent", "worktree", "sandbox"}
pub fn choices(agent: Option<&str>, worktree: bool, sandbox: Option<bool>) -> Value {
    pulsar_gui::json::json!({
        "agent": agent.map(Value::from).unwrap_or(Value::Null),
        "worktree": worktree,
        "sandbox": sandbox.map(Value::Bool).unwrap_or(Value::Null),
    })
}

/// The folders the launcher offers: the ones you chose before, then the
/// projects of the sessions most recently at work; each a folder that is
/// still there, once
pub fn recent(state: &Dict, sessions: &Dict) -> Vec<String> {
    let mut ss: Vec<&Value> = sessions.iter().map(|(_, s)| s).collect();
    let at = |s: &Value| ["last_active", "started"].iter().find_map(|k| s.get(*k).and_then(Value::as_f64).filter(|t| *t != 0.0)).unwrap_or(0.0);
    ss.sort_by(|a, b| at(b).partial_cmp(&at(a)).unwrap_or(std::cmp::Ordering::Equal));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let saved: Vec<String> = state.get("recent").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
    for p in saved.into_iter().chain(ss.iter().map(|s| pulsar_gui::session_project(s))) {
        if !p.is_empty() && !seen.contains(&p) && std::path::Path::new(&p).is_dir() {
            seen.insert(p.clone());
            out.push(p);
        }
    }
    out
}

/// The three sessions most recently at work, for the launcher's cards
pub fn card_sessions<'a>(sessions: &'a Dict) -> Vec<&'a Value> {
    let mut ss: Vec<&Value> = sessions.iter().map(|(_, s)| s).filter(|s| !s.get("archived").is_some_and(Value::is_number)).collect();
    let rank = |s: &Value| match s.get_str("state") {
        Some("waiting") => 0,
        Some("running") => 1,
        _ => 2,
    };
    let at = |s: &Value| ["last_active", "started"].iter().find_map(|k| s.get(*k).and_then(Value::as_f64).filter(|t| *t != 0.0)).unwrap_or(0.0);
    ss.sort_by(|a, b| rank(a).cmp(&rank(b)).then(at(b).partial_cmp(&at(a)).unwrap_or(std::cmp::Ordering::Equal)));
    ss.truncate(3);
    ss
}

// ------------------------------------------------------------- status bar --
/// Which optional segments show: as many as the bar holds, the most needed
/// first (the last of `segs`); each whole or not at all, never "…".
/// segs: (wanted, natural width) in the order they give way.
pub fn fit(room: i32, used: i32, segs: &[(bool, i32)]) -> Vec<bool> {
    let mut show = vec![false; segs.len()];
    let mut used = used;
    for (i, (want, n)) in segs.iter().enumerate().rev() {
        if *want && used + n <= room {
            show[i] = true;
            used += n;
        }
    }
    show
}

/// The segments that give way when the bar is full, the first to go
/// first: the scratch folder (unless the disk is low), the branch, the
/// mode, the account, the ports; a scratch folder on a low disk last.
pub fn optional_order(low: bool) -> Vec<&'static str> {
    let mut v = if low { vec![] } else { vec!["scratch"] };
    v.extend(["branch", "mode", "account", "ports"]);
    if low {
        v.push("scratch");
    }
    v
}

/// The state line of the status bar: the short one, without its messages
/// part, when messages wait (the button says it)
pub fn status_state(s: &Value, now: i64) -> String {
    if s.get("staged").and_then(Value::as_f64).is_some_and(|n| n > 0.0) {
        pulsar_gui::session_status(s, now, true).split(" · ").next().unwrap_or("").to_string()
    } else {
        pulsar_gui::session_status(s, now, false)
    }
}

/// "3 messages to pass on", or "queued" when they go in on their own
pub fn msgs_label(s: &Value) -> String {
    let k = s.get("staged").and_then(Value::as_i64).unwrap_or(0);
    if k != 0 {
        let what = if pulsar_gui::all_queued(s) { "queued" } else { "to pass on" };
        format!("{k} message{} {what}", if k != 1 { "s" } else { "" })
    } else {
        String::new()
    }
}

/// The scratch segment's tooltip
pub fn scratch_tip(used: f64, free: Option<f64>, need: Option<f64>) -> Option<String> {
    let mut tip = Vec::new();
    if used != 0.0 {
        tip.push(format!("This session's scratch folder holds {}.", pulsar_gui::human_bytes(Some(&Value::from(used)))));
    }
    if let Some(f) = free {
        let fv = Value::from(f);
        tip.push(format!(
            "{} free on the disk agents write to{}.",
            pulsar_gui::human_bytes(Some(&fv)),
            if need.is_some_and(|n| n != 0.0 && f < n) { ", less than suspend needs" } else { "" }
        ));
    }
    if tip.is_empty() {
        None
    } else {
        tip.push("Click for what's taking space.".into());
        Some(tip.join(" "))
    }
}

// ------------------------------------------------------------------ inbox --
/// The Inbox's views
pub const VIEWS: [(&str, &str); 3] = [("waiting", "Waiting"), ("all", "All"), ("trash", "Trash")];
pub const PAGE: usize = 20;

/// Every session's messages in one place, a small mail inbox: Waiting
/// (staged, grouped by the session each is for), All (by day), Trash
/// (deleted, kept 30 days). Messages live on the machine their session
/// runs on.
#[derive(Debug)]
pub struct InboxModel {
    /// every message, with "machine", "key" and "from_key" added
    pub rows: Vec<Value>,
    pub view: &'static str,
    /// a session's key: its messages alone
    pub only: Option<String>,
    pub query: String,
    pub ticked: BTreeSet<String>,
    /// the id shown whole
    pub opened: Option<String>,
    pub earlier: usize,
    /// the answers of the reload under way: (its number, [(machine, answer)])
    pub parts: (u64, Vec<(Option<String>, Option<Vec<Value>>)>),
}

impl Default for InboxModel {
    fn default() -> Self {
        InboxModel {
            rows: vec![],
            view: "waiting",
            only: None,
            query: String::new(),
            ticked: BTreeSet::new(),
            opened: None,
            earlier: PAGE,
            parts: (0, vec![]),
        }
    }
}

/// A job's notice (pulsar job done) in its parts: how it ended
/// ("finished", "failed (exit 3)"), its last lines, and the command that
/// shows the rest.
pub fn job_parts(r: &Value) -> (String, String, String) {
    static HOW: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^The job \S+ (finished|failed \(exit \d+\))").unwrap());
    static MORE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^\((pulsar job log \S+) for more\)$").unwrap());
    let text = r.get_str("text").unwrap_or_default().to_string();
    let mut lines: Vec<&str> = text.split('\n').collect();
    let (mut how, mut more) = ("ended".to_string(), String::new());
    if let Some(c) = HOW.captures(lines.first().copied().unwrap_or("")) {
        how = c[1].to_string();
        lines.remove(0);
    }
    if let Some(last) = lines.last() {
        let l = (last).trim();
        if MORE.is_match(l) {
            more = l[1..l.len() - " for more)".len()].to_string();
            lines.pop();
        }
    }
    (how, lines.join("\n").trim_matches('\n').to_string(), more)
}

impl InboxModel {
    /// A reload starts: a fresh set of answers each time (one from an
    /// earlier reload that comes in late has nowhere to go)
    pub fn begin(&mut self, machines: &[String]) -> u64 {
        let gen = self.parts.0 + 1;
        let mut p = vec![(None, None)];
        for m in machines {
            p.push((Some(m.clone()), None));
        }
        self.parts = (gen, p);
        gen
    }

    /// A machine's answer (None: this one's): true once all have answered
    /// and the rows are new. Another machine with an older Pulsar has no
    /// --everyone: none from it.
    pub fn got(&mut self, ok: bool, out: &str, machine: Option<&str>, gen: u64) -> bool {
        if gen != self.parts.0 {
            return false;
        }
        let rows = if ok { json::from_str::<Value>(out).ok() } else { None };
        let Some(slot) = self.parts.1.iter_mut().find(|(m, _)| m.as_deref() == machine) else { return false };
        slot.1 = Some(match rows {
            Some(Value::Array(l)) => l,
            _ => vec![],
        });
        if self.parts.1.iter().any(|(_, v)| v.is_none()) {
            return false;
        }
        let mut found = Vec::new();
        for (m, rs) in &self.parts.1 {
            for r in rs.as_ref().unwrap() {
                if r.as_object().is_none() || r.get_str_t("id").is_none() {
                    continue;
                }
                let mut r = r.clone();
                r.set("machine", m.clone().map(Value::String).unwrap_or(Value::Null));
                // the names the app knows them by: <name>@<machine> there
                let to = r.get_str("to").unwrap_or("");
                let key = match m {
                    Some(m) if !to.contains('@') => Value::String(format!("{to}@{m}")),
                    _ => r.get("to").cloned().unwrap_or(Value::Null),
                };
                let from = r.get("from").cloned();
                let from_key = match (m, &from) {
                    (Some(m), Some(Value::String(f))) if !f.is_empty() && !f.contains('@') => Value::String(format!("{f}@{m}")),
                    _ => from.unwrap_or(Value::Null),
                };
                r.set("key", key);
                r.set("from_key", from_key);
                found.push(r);
            }
        }
        let at = |r: &Value| r.get("at").and_then(Value::as_f64).unwrap_or(0.0);
        found.sort_by(|a, b| at(b).partial_cmp(&at(a)).unwrap_or(std::cmp::Ordering::Equal));
        self.rows = found;
        let ids: HashSet<String> = self.rows.iter().map(|r| r.get_str("id").unwrap_or_default().to_string()).collect();
        self.ticked.retain(|i| ids.contains(i));
        true
    }

    pub fn waiting(&self) -> Vec<&Value> {
        self.rows.iter().filter(|r| r.get("read").and_then(Value::as_bool) != Some(true) && !r.get("deleted").and_then(Value::as_f64).is_some_and(|at| at > 0.0)).collect()
    }

    pub fn title_of(sessions: &Dict, key: Option<&str>) -> String {
        if let Some(s) = key.and_then(|k| sessions.get(k)) {
            return session_title(s);
        }
        match key {
            Some(k) if !k.is_empty() => k.to_string(),
            _ => "outside a session".into(),
        }
    }

    pub fn from_title(sessions: &Dict, r: &Value) -> String {
        if let Some(j) = r.get_str_t("job") {
            return format!("Job {j} {}", job_parts(r).0);
        }
        if r.get_str_t("from").is_some() {
            Self::title_of(sessions, r.get("from_key").and_then(Value::as_str))
        } else {
            "Unnamed sender".into()
        }
    }

    pub fn shown(&self, sessions: &Dict) -> Vec<Value> {
        let q = self.query.to_lowercase();
        let mut out: Vec<Value> = Vec::new();
        for r in &self.rows {
            let deleted = r.get("deleted").and_then(Value::as_f64).is_some_and(|at| at > 0.0);
            if (self.view == "trash") != deleted {
                continue;
            }
            if self.view == "waiting" && r.get("read").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            if let Some(o) = &self.only {
                if r.get_str("key") != Some(o) && r.get_str("from_key") != Some(o) {
                    continue;
                }
            }
            if !q.is_empty() {
                let hay = [
                    r.get_str("text").unwrap_or_default().to_string(),
                    Self::from_title(sessions, r),
                    Self::title_of(sessions, r.get("key").and_then(Value::as_str)),
                ]
                .join(" ")
                .to_lowercase();
                if !hay.contains(&q) {
                    continue;
                }
            }
            out.push(r.clone());
        }
        if self.view == "trash" {
            let del = |r: &Value| r.get("deleted").and_then(Value::as_f64).unwrap_or(0.0);
            out.sort_by(|a, b| del(b).partial_cmp(&del(a)).unwrap_or(std::cmp::Ordering::Equal));
        }
        out
    }

    /// The session filter's choices: the sessions in the messages, by title
    pub fn only_keys(&self, sessions: &Dict) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for r in &self.rows {
            for k in [r.get_str("key"), r.get_str("from_key")].into_iter().flatten() {
                if !k.is_empty() && sessions.contains(k) && !keys.iter().any(|x| x == k) {
                    keys.push(k.to_string());
                }
            }
        }
        keys.sort_by_key(|k| Self::title_of(sessions, Some(k)).to_lowercase());
        keys
    }

    /// (Waiting's label, Trash's label, the summary)
    pub fn counts(&self) -> (String, String, String, usize) {
        let waiting = self.waiting();
        let n_wait = waiting.len();
        let n_trash = self.rows.iter().filter(|r| r.get("deleted").and_then(Value::as_f64).is_some_and(|at| at > 0.0)).count();
        let n_for = waiting.iter().map(|r| r.get("key").map(|k| k.to_string())).collect::<HashSet<_>>().len();
        let w = if n_wait != 0 { format!("Waiting  {n_wait}") } else { "Waiting".into() };
        let t = if n_trash != 0 { format!("Trash  {n_trash}") } else { "Trash".into() };
        let summary = if n_wait != 0 {
            format!("{n_wait} message{} waiting for you{}", if n_wait != 1 { "s" } else { "" }, if n_for > 1 { format!(", for {n_for} sessions") } else { String::new() })
        } else {
            "Nothing waiting for you".into()
        };
        (w, t, summary, n_wait)
    }

    /// Waiting's groups: by the session each is for, in the messages' order
    pub fn waiting_groups(rows: &[Value]) -> Vec<(Option<String>, Vec<Value>)> {
        let mut groups: Vec<(Option<String>, Vec<Value>)> = Vec::new();
        for r in rows {
            let k = r.get("key").and_then(Value::as_str).map(String::from);
            match groups.iter_mut().find(|(x, _)| *x == k) {
                Some(g) => g.1.push(r.clone()),
                None => groups.push((k, vec![r.clone()])),
            }
        }
        groups
    }

    /// All's bands: Today, Yesterday, Earlier, from local midnight day0
    pub fn bands(rows: &[Value], day0: i64) -> Vec<(&'static str, Vec<Value>)> {
        let at = |r: &Value| r.get("at").and_then(Value::as_f64).unwrap_or(0.0);
        let d0 = day0 as f64;
        vec![
            ("Today", rows.iter().filter(|r| at(r) >= d0).cloned().collect()),
            ("Yesterday", rows.iter().filter(|r| d0 - 86400.0 <= at(r) && at(r) < d0).cloned().collect()),
            ("Earlier", rows.iter().filter(|r| at(r) < d0 - 86400.0).cloned().collect()),
        ]
    }

    /// The ticked messages of a group, or all of it when none is ticked.
    pub fn group_ids(&self, group: &[Value]) -> Vec<String> {
        let ticked: Vec<String> = group.iter().map(|r| r.get_str("id").unwrap_or_default().to_string()).filter(|i| self.ticked.contains(i)).collect();
        if ticked.is_empty() {
            group.iter().map(|r| r.get_str("id").unwrap_or_default().to_string()).collect()
        } else {
            ticked
        }
    }

    /// The ticked rows that are on screen, in the list's order
    pub fn ticked_rows(&self, on_screen: &[String]) -> Vec<Value> {
        self.rows
            .iter()
            .filter(|r| {
                let i = r.get_str("id").unwrap_or_default().to_string();
                self.ticked.contains(&i) && on_screen.contains(&i)
            })
            .cloned()
            .collect()
    }

    /// --set-read, --set-unread, --delete or --restore for rows, grouped by
    /// the machine they live on, in the order the machines come
    pub fn by_machine(rows: &[Value]) -> Vec<(Option<String>, Vec<String>)> {
        let mut by: Vec<(Option<String>, Vec<String>)> = Vec::new();
        for r in rows {
            let m = r.get("machine").and_then(Value::as_str).map(String::from);
            let id = r.get_str("id").unwrap_or_default().to_string();
            match by.iter_mut().find(|(x, _)| *x == m) {
                Some(g) => g.1.push(id),
                None => by.push((m, vec![id])),
            }
        }
        by
    }
}

/// "4 min" over "ago"; a day or a date alone.
pub fn when_pair(ts: Option<&Value>, now: i64) -> (String, String) {
    let w = when(ts, now).unwrap_or_default();
    match w.strip_suffix(" ago") {
        Some(x) => (x.to_string(), "ago".into()),
        None => (w, String::new()),
    }
}

/// pulsar agent inbox <args> where the messages are: here, or the machine
/// a remote session's messages live on.
pub fn inbox_cmd(machine: Option<&str>, args: &[String]) -> Vec<String> {
    let mut a = match machine {
        Some(m) => vec![pulsar(), "machine".into(), "--no-connect".into(), "exec".into(), m.into(), "--".into(), "agent".into(), "inbox".into()],
        None => vec![pulsar(), "agent".into(), "inbox".into()],
    };
    a.extend(args.iter().cloned());
    a
}

/// (the session's own name, the machine its messages live on) for a
/// message's recipient as the app names it: <name>@<machine> for one on
/// another machine (a name here never has an @), so this holds for a
/// session the app no longer lists too.
pub fn message_home(key: &str) -> (String, Option<String>) {
    match key.rsplit_once('@') {
        Some((n, m)) => (n.into(), Some(m.into())),
        None => (key.into(), None),
    }
}

/// agent undo for one file, back as it was where the Changes tab
/// compares from (scope: its diff arguments)
pub fn revert_args(name: &str, path: &str, scope: &[String]) -> Vec<String> {
    let mut a = vec!["undo".to_string(), name.into(), "--file".into(), path.into()];
    a.extend(scope.iter().cloned());
    a.push("--yes".into());
    a
}

pub fn take_argv(key: &str, ids: &[String], extra: &[String]) -> Vec<String> {
    let (name, machine) = message_home(key);
    let mut args = vec![name];
    for i in ids {
        args.push("--take".into());
        args.push(i.clone());
    }
    args.extend(extra.iter().cloned());
    inbox_cmd(machine.as_deref(), &args)
}

/// Local midnight of the day `now` is in
pub fn local_midnight(now: i64) -> i64 {
    glib::DateTime::from_unix_local(now)
        .and_then(|t| glib::DateTime::from_local(t.year(), t.month(), t.day_of_month(), 0, 0, 0.0))
        .map_or(now, |t| t.to_unix())
}

// ------------------------------------------------------------ preferences --
/// What Preferences shows from `pulsar --json agent settings`
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub agents: Vec<String>,
    pub agent: Option<usize>,
    pub sandbox: bool,
    pub push: usize,
    pub messages: bool,
    pub cap: i64,
    pub delivery: usize,
    pub announce: bool,
}

pub fn settings_loaded(ok: bool, out: &str) -> Option<Settings> {
    let d = if ok { json::from_str::<Value>(out).ok() } else { None };
    let d = d.filter(|d| d.as_object().is_some())?;
    let agents: Vec<String> = d
        .get("installed")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let def = d.get_str("default");
    let cap = match d.get("message_cap").and_then(Value::as_i64) {
        Some(c) if (1..=60).contains(&c) => c,
        _ => 10,
    };
    Some(Settings {
        agent: def.and_then(|a| agents.iter().position(|x| x == a)),
        agents,
        sandbox: d.get_str("sandbox") == Some("on"),
        push: logic::PUSH_CHOICES.iter().position(|(k, _)| Some(*k) == d.get_str("push")).unwrap_or(0),
        messages: d.get_str("messages") != Some("off"),
        cap,
        delivery: logic::DELIVERY_CHOICES.iter().position(|(k, _, _)| Some(*k) == d.get_str("delivery")).unwrap_or(0),
        announce: d.get_str("announce") == Some("on"),
    })
}
