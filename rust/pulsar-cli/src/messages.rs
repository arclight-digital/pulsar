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
//! Every external command runs by the same name, with the same arguments,
//! as the bash ran it: jq with the same programs, word for word, awk, tmux
//! on the agents' server, flock on the same descriptor numbers (bash's
//! `exec {fd}>`, the lowest free from 10, left open for what runs after),
//! od, tr, grep, sed, mkdir, mktemp, mv, rm, cat, wc, tail, date, sleep,
//! basename, dirname, hostname, base64 and ssh. A `<(...)` is a pipe at
//! /dev/fd/63, as bash makes one. set -e's exits are kept where a command
//! fails outside a condition.
//!
//! What other parts of the CLI call in-process (agent_deliver and
//! agent_mail_taken from the bell's hook, agent_announce and mail_clear
//! from agent run) stays the bash's until those parts move. From other
//! groups, what these commands use: sessions.rs's records and tmux server
//! (and alerts.sh's alert_now and screen_key there), alerts.sh's hook_id,
//! sandbox.rs's settings files (setting_resolve; setting_write here),
//! agents.rs's table and where an agent is installed (agent_rows,
//! agent_command, agent_default_name), job.rs's job_get, and machine.sh's
//! `machine exec <name> -- agent stage ...` for a message to another
//! machine (machine_target, machine_ssh_opts, mssh).
//!
//! (Port of cli/lib/messages.sh's commands: agent_read, agent_whoami,
//! agent_send and agent stage, agent_inbox, agent_messages and
//! agent_settings, with what they use.)

use crate::sessions::{alert_now, atmux, atmux_running, session_get, sessions_dir};
use crate::agents::{agent_command, agent_default_name, agent_rows};
use crate::common::{self, die, exit, out};
use crate::run::{self, Input, Output, Stage};
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

// ---------------------------------------------------------------------------
// The jq programs, word for word as the bash hands them to jq
// ---------------------------------------------------------------------------

/// msg_log_json: the log as JSON lines, a damaged line left out
const P_LOG: &str = r#"fromjson? // empty | select(type == "object")"#;
const P_PURGE: &str = r#"fromjson? // empty | select(type == "object") | select(((.id // "") as $i | $i != "" and ($ids | contains(" \($i) "))) | not)"#;
const P_MESSAGES: &str = r#"{messages: $m, message_cap: $c, delivery: $d, announce: $a}"#;
const P_SETTINGS: &str = r#"{default: (if $d == "" then null else $d end), installed: ($i | split(" ") | map(select(. != ""))),
              sandbox: $s, push: $p, messages: $m, message_cap: $c, delivery: $dl, announce: $an}"#;
const P_READ: &str = r#"{name: $n, agent: (if $a == "" then null else $a end), text: $t}"#;
const P_WHOAMI: &str = r#"{name: $n}"#;
const P_REMOTE_LINE: &str = r#"{id: $i, at: $a, from: $f, to: $t, text: $x} + (if $r == "" then {} else {re: $r} end)"#;
const P_RECENT: &str = r#"[.[] | select(.from == $f and .to == $t and .job == null and .at >= $since)] | length"#;
const P_REPLY: &str = r#"any(.[]; .id == $r)"#;
const P_LINE: &str = r#"{id: $i, at: $a, from: $f, to: $t, text: $x} + (if $r == "" then {} else {re: $r} end)
         + (if $j == "" then {} else {job: $j} end)
         + (if $au == "automatic" then {auto: true} else {} end)
         + (if $an == "1" then {announce: true} else {} end)"#;
const P_PENDING: &str = r#"
        ($r | split("\n") | map(select(. != ""))) as $seen
        | select(.id and .to == $n and .auto == true)
        | select(.id as $i | ($seen | index($i)) == null and ($t | contains(" \($i) ") | not))"#;
const P_MAIL: &str = r#"{decision: $d, reason: $r}"#;
const P_ID: &str = ".id";
const P_INBOX_TEXT: &str = r#"map(
        (if .job then "[Pulsar: the job \(.job) has ended"
         elif .announce then "[Pulsar: a session started in this project, \(.from)"
         elif .from == "" or .from == "you" then "[A message via Pulsar, from a sender that gave no name"
         else "[From the agent session \(.from), via Pulsar" end)
        + (if .id then ", id \(.id)" else "" end)
        + (if .re then ", answering \(.re)" else "" end) + "]\n"
        + (.text | gsub("\r\n?"; "\n") | gsub("[\u0000-\u0008\u000b-\u001f\u007f-\u009f]"; "")
           | split("\n") | map(if startswith("[") then " " + . else . end) | join("\n"))) | join("\n\n")"#;
const P_EVERYONE: &str = r#"
            ($r | split("\n") | map(select(. != "")) | map({(.): true}) | add // {}) as $read
            | ($t | split("\n") | map(select(. != "") | split(" ")) | map({(.[0]): ((.[1] // "0") | tonumber? // 0)}) | add // {}) as $del
            | map(select(.id)
                  | . + {read: ((.to | contains("@")) or ($read["\(.to) \(.id)"] // false)),
                         deleted: ($del[.id] // null)})"#;
const P_TO: &str = r#"select(.id == $i) | .to"#;
const P_MARKALL: &str = r#"select(.id and .to == $n) | .id"#;
const P_TAKE: &str = r#"select(.id and .to == $n) | .id as $i | select(($ids | contains(" \($i) ")) and ($t | contains(" \($i) ") | not))"#;
const P_ROWS: &str = r#"
        ($r | split("\n") | map(select(. != ""))) as $seen
        | map(select(.id and (.to == $n or .from == $n) and (.id as $i | $t | contains(" \($i) ") | not))
              | . + {read: (.to != $n or ((.id) as $i | $seen | index($i)) != null)})
        | if $u == 1 then map(select(.read | not)) else . end"#;
const P_UNREAD_IDS: &str = r#".[] | select(.to == $n and (.read | not)) | .id"#;
const P_LIST: &str = r#".[] | "\(if .to == $n then "from \(if .from == "" then "outside a session" else .from end)" else "to \(.to)" end)  \(.at | strftime("%b %d %H:%M"))  \(.id)\(if .re then "  answering \(.re)" else "" end)\(if .read then "" else "  new" end)\n\(.text)\n""#;

const OFF: &str = "messages between sessions are off (Agents > Preferences, or pulsar agent messages on)";
const SEND_USAGE: &str =
    "usage: pulsar agent send <session> [--from <session>] [--reply-to <id>] <text> | --file <path> | --stdin";
const INBOX_USAGE: &str = "usage: pulsar agent inbox [<session>] [--unread] [--keep] [--take <id>... [--paste <into>]] [--mark-read] [--json]
       pulsar agent inbox --everyone --json | --set-read|--set-unread|--delete|--restore <id>... | --empty-trash";

// ---------------------------------------------------------------------------
// set -e, as the bash runs under it
// ---------------------------------------------------------------------------

static ERREXIT: AtomicBool = AtomicBool::new(true);

/// A command that failed where set -e holds ends the run with its status.
fn ee(st: i32) {
    if st != 0 && ERREXIT.load(Ordering::Relaxed) {
        exit(st);
    }
}

/// A function run as a condition (`if f`, `f && ...`, `! f`): set -e holds
/// nowhere inside it.
fn cond<T>(f: impl FnOnce() -> T) -> T {
    let old = ERREXIT.swap(false, Ordering::Relaxed);
    let r = f();
    ERREXIT.store(old, Ordering::Relaxed);
    r
}

// ---------------------------------------------------------------------------
// Running commands: here-strings, `<(...)`, redirections
// ---------------------------------------------------------------------------

fn cmd(prog: &str, args: &[&str]) -> Command {
    let mut c = Command::new(prog);
    c.args(args);
    c
}

/// A thread that writes no SIGPIPE: a reader that quits early is an error
/// here, as it is for bash's own writer, not the end of the program.
fn block_sigpipe() {
    unsafe {
        let mut s: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut s);
        libc::sigaddset(&mut s, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_BLOCK, &s, std::ptr::null_mut());
    }
}

/// `<<<"$x"`: the text and a line end, from a pipe a thread fills.
fn here(text: &str) -> File {
    let mut data = text.as_bytes().to_vec();
    data.push(b'\n');
    feed(data)
}

fn feed(data: Vec<u8>) -> File {
    let (r, mut w) = std::io::pipe().unwrap_or_else(|e| die(&common::strerror(&e)));
    std::thread::spawn(move || {
        block_sigpipe();
        let _ = w.write_all(&data);
    });
    File::from(OwnedFd::from(r))
}

/// `$(cmd <<<"$x")`
fn subst_here(c: &mut Command, text: &str, quiet: bool) -> (i32, String) {
    c.stdin(Stdio::from(here(text)));
    run::subst(c, None, quiet)
}

/// What a `<(...)` runs: a builtin's bytes, or commands one after another
/// with their output in the pipe (their stderr thrown away when `quiet`).
enum Sub {
    Bytes(Vec<u8>),
    Cmds(Vec<Command>, bool, &'static [u8]),
}

/// A `<(...)`: the pipe's read end, which the command it is given to gets
/// as /dev/fd/63, filled from a thread of its own.
struct ProcSub {
    read: OwnedFd,
}

impl ProcSub {
    fn new(sub: Sub) -> ProcSub {
        let (r, w) = std::io::pipe().unwrap_or_else(|e| die(&common::strerror(&e)));
        std::thread::spawn(move || {
            block_sigpipe();
            let mut w = w;
            match sub {
                Sub::Bytes(b) => {
                    let _ = w.write_all(&b);
                }
                Sub::Cmds(cs, quiet, tail) => {
                    for mut c in cs {
                        let Ok(wc) = w.try_clone() else { break };
                        c.stdout(Stdio::from(OwnedFd::from(wc)));
                        if quiet {
                            c.stderr(Stdio::null());
                        }
                        let _ = c.status();
                    }
                    let _ = w.write_all(tail);
                }
            }
        });
        ProcSub { read: OwnedFd::from(r) }
    }

    /// The command gets the pipe at fd 63, and its path as the argument.
    fn give(&self, c: &mut Command) {
        let fd = self.read.as_raw_fd();
        unsafe {
            c.pre_exec(move || {
                if fd == 63 {
                    let fl = libc::fcntl(fd, libc::F_GETFD);
                    libc::fcntl(fd, libc::F_SETFD, fl & !libc::FD_CLOEXEC);
                } else if libc::dup2(fd, 63) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
}

const FD63: &str = "/dev/fd/63";

/// `> path` or `>> path` opened as bash opens it; bash's complaint and None
/// when it can't be.
fn redirect(path: &str, append: bool) -> Option<File> {
    let r = if append {
        std::fs::OpenOptions::new().append(true).create(true).open(path)
    } else {
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path)
    };
    match r {
        Ok(f) => Some(f),
        Err(e) => {
            common::flush();
            eprintln!("pulsar: {path}: {}", common::strerror(&e));
            None
        }
    }
}

/// `printf ... >> path` (or `>`): the status a builtin with that
/// redirection has.
fn write_to(path: &str, data: &[u8], append: bool) -> i32 {
    match redirect(path, append) {
        Some(mut f) => match f.write_all(data) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("pulsar: printf: write error: {}", common::strerror(&e));
                1
            }
        },
        None => 1,
    }
}

/// A command's stdout into a file (`cmd > path`): its status, or 1 when
/// the file couldn't be opened (the command never ran).
fn run_into(c: &mut Command, path: &str, append: bool) -> i32 {
    match redirect(path, append) {
        Some(f) => {
            c.stdout(Stdio::from(f));
            run::status(c)
        }
        None => 1,
    }
}

/// `exec {fd}>path`: the file opened at the lowest free descriptor from
/// 10, left open for every command run after (bash sets no close-on-exec
/// on it). A file that can't be opened ends the run, as it ends bash.
fn exec_open(path: &str) -> RawFd {
    let Some(f) = redirect(path, false) else { exit(1) };
    let fd = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_DUPFD, 10) };
    if fd < 0 {
        eprintln!("pulsar: {path}: {}", common::strerror(&std::io::Error::last_os_error()));
        exit(1);
    }
    fd
}

/// `exec {fd}>&-`
fn exec_close(fd: RawFd) {
    unsafe { libc::close(fd) };
}

/// `flock -w 10 <fd>`
fn flock(fd: RawFd) -> bool {
    run::status(&mut cmd("flock", &["-w", "10", &fd.to_string()])) == 0
}

/// `mkdir -p <dir>`
fn mkdir_p(d: &str) -> i32 {
    run::status(&mut cmd("mkdir", &["-p", d]))
}

/// `mv -f <a> <b>`
fn mv_f(a: &str, b: &str) -> i32 {
    run::status(&mut cmd("mv", &["-f", a, b]))
}

fn date_s() -> (i32, String) {
    run::subst(&mut cmd("date", &["+%s"]), None, false)
}

/// The lines `mapfile -t` makes of some output.
fn mapfile(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let s = s.strip_suffix('\n').unwrap_or(s);
    s.split('\n').map(String::from).collect()
}

// ---------------------------------------------------------------------------
// bash's own tests and arithmetic
// ---------------------------------------------------------------------------

/// `[ a -gt b ]`, `[ a -lt b ]`...
/// `[ "$a" -gt "$b" ]` and the like, as test reads numbers (common's
/// test_int); `quiet`, its complaint for one that isn't goes nowhere.
fn test_int(s: &str, quiet: bool) -> Option<i64> {
    if quiet {
        common::int_value(s.as_bytes())
    } else {
        common::test_int(s)
    }
}

/// `$(( text ))`, the text pasted in or a variable's value: bash's
/// arithmetic on it (crate::arith), its error ending the run.
fn arith(s: &str) -> i64 {
    crate::arith::expr_or_exit(s.as_bytes(), &[]).unwrap_or(0)
}

fn test_cmp(a: &str, b: &str, quiet: bool, f: fn(i64, i64) -> bool) -> bool {
    match (test_int(a, quiet), test_int(b, quiet)) {
        (Some(x), Some(y)) => f(x, y),
        _ => false,
    }
}

extern "C" {
    fn iswspace(wc: u32) -> libc::c_int;
}

/// `[ -n "${text//[[:space:]]/}" ]`: something in it besides blanks, in
/// the locale's own sense of a blank.
fn has_words(s: &str) -> bool {
    s.chars().any(|c| unsafe { iswspace(c as u32) } == 0)
}

/// `[[ "$x" =~ ^m[0-9]+-[0-9a-f]+$ ]]`: a message's id
fn is_id(s: &str) -> bool {
    let Some(r) = s.strip_prefix('m') else { return false };
    let Some((a, b)) = r.split_once('-') else { return false };
    !a.is_empty()
        && a.bytes().all(|c| c.is_ascii_digit())
        && !b.is_empty()
        && b.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Letters, digits, _ and - only (`*[!A-Za-z0-9_-]*` doesn't match).
fn name_chars(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `"$AGENT_SESSIONS"/*<suffix>`: the files there, sorted as bash's glob
/// sorts them; none when nothing matches.
fn glob(dir: &str, suffix: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.') && n.ends_with(suffix))
                .map(|n| format!("{dir}/{n}"))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| crate::disk::collate(a, b));
    v
}

// ---------------------------------------------------------------------------
// Where things are (sessions.sh, sandbox.sh, agents.sh, alerts.sh)
// ---------------------------------------------------------------------------

fn config_home() -> String {
    let c = common::env_str("XDG_CONFIG_HOME");
    if c.is_empty() {
        format!("{}/.config", common::home())
    } else {
        c
    }
}

fn msg_log() -> String {
    format!("{}/messages.log", sessions_dir())
}

fn msg_trash() -> String {
    format!("{}/messages.trash", sessions_dir())
}

/// MSG_TRASH_DAYS: digits, else 30
fn trash_days() -> String {
    let d = common::env_or("PULSAR_MSG_TRASH_DAYS", "30");
    if d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) {
        "30".into()
    } else {
        d
    }
}

const AGENT_ALERTS_REL: &str = ".local/state/pulsar/agent-alerts";

/// `$(session_get <s> <key> || true)`
fn session_val(s: &str, key: &str) -> String {
    session_get(s, key).unwrap_or_default()
}

/// hook_id <session>: the id a Claude session's hooks were started with
fn hook_id(s: &str) -> Option<String> {
    session_get(s, "hook_id").or_else(|| session_get(s, "id"))
}

/// `{ have tmux && atmux_running <s>; }`
fn running(s: &str) -> bool {
    common::have("tmux") && atmux_running(s)
}

/// Whether someone is looking at a session: a client on it (or on a view
/// of it), in a focused terminal.
fn atmux_watched(s: &str) -> bool {
    let (st, _) = run::pipeline(
        vec![
            Stage {
                cmd: atmux(&["list-clients", "-F", "#{?session_grouped,#{session_group},#{session_name}}\t#{client_flags}"]),
                quiet: true,
            },
            Stage::new("awk", &[r"-F\t", "-v", &format!("n={s}"), "$1 == n && $2 ~ /focused/ { f = 1 } END { exit !f }"]),
        ],
        Input::Inherit,
        Output::Inherit,
    );
    st == 0
}

// ---------------------------------------------------------------------------
// The settings (agent.conf)
// ---------------------------------------------------------------------------

/// agent.conf's value for a key: messages, message_cap, delivery, announce
fn agent_conf_get(key: &str) -> Option<String> {
    let conf = crate::sandbox::agent_conf();
    if !common::readable(&conf) {
        return None;
    }
    let (st, v) = run::subst(
        &mut cmd(
            "awk",
            &["-F *= *", "-v", &format!("k={key}"), r#"$1 == k { v = $2 } END { if (v == "") exit 1; print v }"#, &conf],
        ),
        None,
        false,
    );
    if st == 0 {
        Some(v)
    } else {
        None
    }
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
fn delivery_mode() -> &'static str {
    if agent_conf_get("delivery").as_deref() == Some("automatic") {
        "automatic"
    } else {
        "human"
    }
}

/// on or off (the default): a new session tells the others in its project
fn announce_mode() -> &'static str {
    if agent_conf_get("announce").as_deref() == Some("on") {
        "on"
    } else {
        "off"
    }
}

/// setting_write <key> <value> 0 "": the global setting, the others kept
fn setting_write(key: &str, value: &str) {
    let conf = crate::sandbox::agent_conf();
    let (_, d) = run::subst(&mut cmd("dirname", &[&conf]), None, false);
    ee(mkdir_p(&d));
    let (st, tmp) = run::subst(&mut cmd("mktemp", &[]), None, false);
    ee(st);
    let st = match redirect(&tmp, false) {
        None => 1,
        Some(mut f) => {
            if common::readable(&conf) {
                if let Ok(fc) = f.try_clone() {
                    let mut a = cmd("awk", &["-F *= *", "-v", &format!("k={key}"), "$1 != k", &conf]);
                    a.stdout(Stdio::from(fc));
                    run::status(&mut a);
                }
            }
            match f.write_all(format!("{key} = {value}\n").as_bytes()) {
                Ok(()) => 0,
                Err(_) => 1,
            }
        }
    };
    ee(st);
    ee(run::status(&mut cmd("mv", &[&tmp, &conf])));
}

// ---------------------------------------------------------------------------
// The agents (agents.sh): which are installed, and the default
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// The log, the trash, the lock
// ---------------------------------------------------------------------------

/// The message log as JSON lines, one a line, a damaged line left out
fn msg_log_json() -> (i32, String) {
    let log = msg_log();
    if !common::is_file(&log) {
        return (0, String::new());
    }
    run::subst(&mut cmd("jq", &["-c", "-R", P_LOG, &log]), None, false)
}

/// msg_log_json as a pipeline's first stage (none when there's no log)
fn log_stage() -> Option<Stage> {
    let log = msg_log();
    common::is_file(&log).then(|| Stage::new("jq", &["-c", "-R", P_LOG, &log]))
}

/// A pipeline whose first stage is msg_log_json: with no log, the rest
/// read nothing.
fn after_log(rest: Vec<Stage>, output: Output) -> (i32, Vec<u8>) {
    match log_stage() {
        Some(s) => {
            let mut v = vec![s];
            v.extend(rest);
            run::pipeline(v, Input::Inherit, output)
        }
        None => run::pipeline(rest, Input::Bytes(Vec::new()), output),
    }
}

/// kept to the last 10000 messages once it passes 20000
fn msg_log_trim() -> i32 {
    let log = msg_log();
    // [ -f "$MSG_LOG" ] && [ ... ] || return 0: no log to trim is no failure
    if !common::is_file(&log) {
        return 0;
    }
    let n = match common::open_input(&log) {
        Some(f) => {
            let mut c = cmd("wc", &["-l"]);
            c.stdin(Stdio::from(f));
            run::subst(&mut c, None, false).1
        }
        None => String::new(),
    };
    if !test_cmp(&n, "20000", false, |a, b| a > b) {
        return 0;
    }
    let tmp = format!("{log}.tmp");
    let st = run_into(&mut cmd("tail", &["-n", "10000", &log]), &tmp, false);
    if st != 0 {
        return st;
    }
    mv_f(&tmp, &log)
}

/// `$(msg_trashed | tr '\n' ' ')`
fn trashed_spaced() -> (i32, String) {
    let t = msg_trash();
    let tr = Stage::new("tr", &["\\n", " "]);
    let (st, o) = if common::is_file(&t) {
        run::pipeline(vec![Stage::new("awk", &["NF >= 1 { print $1 }", &t]), tr], Input::Inherit, Output::Capture)
    } else {
        run::pipeline(vec![tr], Input::Bytes(Vec::new()), Output::Capture)
    };
    (st, run::subst_text(&o))
}

/// m<time>-<64 random bits>: two messages in the same second never share one
fn msg_new_id(at: &str) -> String {
    let (st, o) = run::pipeline(
        vec![Stage::new("od", &["-An", "-N8", "-tx8", "/dev/urandom"]).quiet(), Stage::new("tr", &["-d", " \\n"])],
        Input::Inherit,
        Output::Capture,
    );
    let mut r = if st == 0 { run::subst_text(&o) } else { String::new() };
    if !(r.len() == 16 && r.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) {
        // $RANDOM four times, as %04x
        let h = common::random_hex(8);
        r = h.as_bytes().chunks(4).map(|c| {
            let v = u16::from_str_radix(std::str::from_utf8(c).unwrap_or("0"), 16).unwrap_or(0) & 0x7fff;
            format!("{v:04x}")
        }).collect();
    }
    format!("m{at}-{r}")
}

/// one rewrite of the log or the trash at a time, and no append during one
fn msg_lock() -> RawFd {
    let d = sessions_dir();
    ee(mkdir_p(&d));
    let fd = exec_open(&format!("{d}/messages.lock"));
    if !flock(fd) {
        die("the message log is busy; try again");
    }
    fd
}

/// Messages deleted before <cut> (now - MSG_TRASH_DAYS days by default)
/// out of the log and the trash.
fn msg_purge(cut: Option<String>) -> i32 {
    let trash = msg_trash();
    if !common::nonempty(&trash) {
        return 0;
    }
    let cut = match cut {
        Some(c) => c,
        None => {
            let d = date_s().1;
            (arith(&d).wrapping_sub(arith(&trash_days()).wrapping_mul(86400))).to_string()
        }
    };
    let (st, old) = run::subst(
        &mut cmd("awk", &["-v", &format!("c={cut}"), "NF >= 2 && $2 < c { print $1 }", &trash]),
        None,
        false,
    );
    ee(st);
    if old.is_empty() {
        return 0;
    }
    let log = msg_log();
    if common::is_file(&log) {
        let (_, ids) = subst_here(&mut cmd("tr", &["\\n", " "]), &old, false);
        let tmp = format!("{log}.tmp");
        if run_into(&mut cmd("jq", &["-c", "-R", "--arg", "ids", &format!(" {ids} "), P_PURGE, &log]), &tmp, false) == 0 {
            ee(mv_f(&tmp, &log));
        }
    }
    let tmp = format!("{trash}.tmp");
    let st = run_into(&mut cmd("awk", &["-v", &format!("c={cut}"), "NF >= 2 && $2 >= c", &trash]), &tmp, false);
    if st != 0 {
        return st;
    }
    mv_f(&tmp, &trash)
}

// ---------------------------------------------------------------------------
// Delivery: mail for the hooks, typing at a prompt
// ---------------------------------------------------------------------------

/// The agents whose turn ends Pulsar can tell
fn deliverable_agent(a: &str) -> bool {
    matches!(a, "claude" | "agy" | "codex" | "opencode")
}

/// A turn's end, with the agent at its own prompt
fn at_prompt(e: &str) -> bool {
    matches!(e, "Stop" | "Waiting")
}

/// Where a session's Stop hook looks for its mail: Claude's in your home,
/// agy's beside the session's record. Never in a sandbox's home.
fn mail_paths(n: &str) -> Option<String> {
    if session_val(n, "sandbox") == "on" {
        return None;
    }
    let agent = session_get(n, "agent")?;
    match agent.as_str() {
        "claude" => {
            let id = hook_id(n).unwrap_or_default();
            if id.is_empty() {
                return None;
            }
            Some(format!("{}/{AGENT_ALERTS_REL}/{id}.mail\n", common::home()))
        }
        "agy" => Some(format!("{}/{n}.mail\n", sessions_dir())),
        _ => None,
    }
}

/// `mapfile -t paths < <(mail_paths <n>)`
fn mail_list(n: &str) -> Vec<String> {
    mapfile(&mail_paths(n).unwrap_or_default())
}

/// Messages as the agent reads them, from `<(printf '%s\n' "$x")`:
/// jq's status and what it printed, captured or to stdout.
fn inbox_text(rows: &str, output: Output) -> (i32, Vec<u8>) {
    let ps = ProcSub::new(Sub::Bytes(format!("{rows}\n").into_bytes()));
    let mut c = cmd("jq", &["-r", "-s", P_INBOX_TEXT, FD63]);
    ps.give(&mut c);
    let r = run::pipeline(vec![Stage { cmd: c, quiet: false }], Input::Inherit, output);
    drop(ps);
    r
}

/// The messages to <n> that go in on their own (sent under Automatic, not
/// read, not deleted), as JSON lines, oldest first.
fn msg_pending(n: &str) -> (i32, String) {
    let log = msg_log();
    if !common::is_file(&log)
        || run::status(&mut cmd("grep", &["-qF", &format!("\"to\":\"{n}\""), &log])) != 0
    {
        return (0, String::new());
    }
    let read = format!("{}/{n}.read", sessions_dir());
    let ps = ProcSub::new(Sub::Cmds(vec![cmd("cat", &[&read])], true, b""));
    let (_, t) = trashed_spaced();
    let mut c = cmd("jq", &["-c", "--arg", "n", n, "--rawfile", "r", FD63, "--arg", "t", &format!(" {t} "), P_PENDING]);
    ps.give(&mut c);
    let (st, o) = after_log(vec![Stage { cmd: c, quiet: false }], Output::Capture);
    drop(ps);
    (st, run::subst_text(&o))
}

/// Those messages to <n> marked read: they reached the agent.
fn msg_mark_delivered(n: &str, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    ee(mkdir_p(&sessions_dir()));
    let fd = msg_lock();
    let data: String = ids.iter().map(|i| format!("{i}\n")).collect();
    ee(write_to(&format!("{}/{n}.read", sessions_dir()), data.as_bytes(), true));
    exec_close(fd);
}

/// Mail taken back before typing: renamed away, so a hook can't take it too.
fn mail_cancel(n: &str) {
    for m in mail_list(n) {
        let c = format!("{m}.cancel");
        if run::status_quiet(&mut cmd("mv", &["-f", &m, &c])) == 0 {
            run::status(&mut cmd("rm", &["-f", &c]));
        }
    }
}

/// Nothing left for a session's hooks to hand over (Human-Driven): its
/// mail and the queue an older Pulsar typed in.
fn mail_clear(n: &str) {
    let d = sessions_dir();
    ee(run::status(&mut cmd("rm", &["-f", &format!("{d}/{n}.inbox"), &format!("{d}/{n}.mail")])));
    let id = hook_id(n).unwrap_or_default();
    if !id.is_empty() {
        ee(run::status(&mut cmd("rm", &["-f", &format!("{}/{AGENT_ALERTS_REL}/{id}.mail", common::home())])));
    }
}

/// What waits for <n>, as the answer its Stop hook gives: line 1 the hook's
/// JSON, line 2 the ids it carries, then the messages. No file when nothing
/// waits or delivery is Human-Driven.
fn agent_mail_render(n: &str) -> i32 {
    let paths = mail_list(n);
    if paths.is_empty() {
        return 0;
    }
    let mut pending = String::new();
    if delivery_mode() == "automatic" {
        let (st, p) = msg_pending(n);
        pending = if st == 0 { p } else { String::new() };
    }
    let (mut json, mut idline, mut text) = (String::new(), String::new(), String::new());
    if !pending.is_empty() {
        let (st, t) = inbox_text(&pending, Output::Capture);
        if st != 0 {
            return 0;
        }
        text = run::subst_text(&t);
        let word = if session_val(n, "agent") != "agy" { "block" } else { "continue" };
        let (st, j) = run::subst(&mut cmd("jq", &["-n", "-c", "--arg", "r", &text, "--arg", "d", word, P_MAIL]), None, false);
        if st != 0 {
            return 0;
        }
        json = j;
        let (st, o) = run::pipeline(
            vec![Stage::new("jq", &["-r", P_ID]), Stage::new("tr", &["\\n", " "])],
            Input::File(here(&pending)),
            Output::Capture,
        );
        ee(st);
        idline = run::subst_text(&o);
    }
    // the loop's status is its last round's: a mail file that couldn't be
    // written (`printf ... > tmp && mv`) is the function's failure
    let mut last = 0;
    for m in paths {
        if !pending.is_empty() {
            let (_, d) = run::subst(&mut cmd("dirname", &[&m]), None, false);
            ee(mkdir_p(&d));
            let tmp = format!("{m}.tmp");
            last = write_to(&tmp, format!("{json}\n{idline}\n{text}\n").as_bytes(), false);
            if last == 0 {
                ee(mv_f(&tmp, &m));
            }
        } else {
            ee(run::status(&mut cmd("rm", &["-f", &m])));
            last = 0;
        }
    }
    last
}

/// Whether Claude's mail waiter took the mail within a few seconds.
fn mail_wait(n: &str) -> bool {
    // left=$(( ${PULSAR_MAIL_WAIT:-3} * 10 )): the text pasted in
    let mut left = arith(&format!("{} * 10", common::env_or("PULSAR_MAIL_WAIT", "3")));
    let paths = mail_list(n);
    loop {
        if !paths.iter().any(|m| common::is_file(m)) {
            return true;
        }
        if left <= 0 {
            return false;
        }
        run::status(&mut cmd("sleep", &["0.1"]));
        left -= 1;
    }
}

/// What waits for <to>, into its prompt as one message, then Enter. Only
/// under Automatic, outside a sandbox, into an agent still running in its
/// pane that asked for bracketed paste. The one place the CLI types into a
/// pane.
fn agent_deliver(to: &str) -> bool {
    if delivery_mode() != "automatic" {
        return false;
    }
    if session_val(to, "sandbox") == "on" {
        return false;
    }
    if !deliverable_agent(&session_val(to, "agent")) {
        return false;
    }
    let t = format!("={to}:");
    // its agent exited: the pane is a shell now, where the text would run
    if !run::subst(&mut atmux(&["display", "-p", "-t", &t, "#{@pulsar-exited}"]), None, true).1.is_empty() {
        return false;
    }
    if run::subst(&mut atmux(&["display-message", "-p", "-t", &t, "#{pane_in_mode} #{bracket_paste_flag}"]), None, true).1
        != "0 1"
    {
        return false;
    }
    let (st, pending) = msg_pending(to);
    if st != 0 || pending.is_empty() {
        return false;
    }
    // typed: the mail is taken back first, so a hook can't give it again
    mail_cancel(to);
    let (st, text) = inbox_text(&pending, Output::Capture);
    if st != 0 {
        return false;
    }
    let text = run::subst_text(&text);
    let mut lb = atmux(&["load-buffer", "-b", "pulsar-message", "-"]);
    lb.stdin(Stdio::from(feed(text.into_bytes())));
    if run::status(&mut lb) != 0 {
        return false;
    }
    if run::status(&mut atmux(&["paste-buffer", "-p", "-d", "-b", "pulsar-message", "-t", &t])) != 0 {
        return false;
    }
    run::status(&mut cmd("sleep", &["0.2"]));
    run::status(&mut atmux(&["send-keys", "-t", &t, "Enter"]));
    let (_, ids) = subst_here(&mut cmd("jq", &["-r", P_ID]), &pending, false);
    msg_mark_delivered(to, &mapfile(&ids));
    // it has something to do now: not waiting any more
    run::status_quiet(&mut atmux(&["set-option", "-u", "-t", &t, "@pulsar-alert"]));
    true
}

/// Automatic delivery of what waits for <to> (agent_send holds its lock):
/// handed to Claude's waiter, typed in at its prompt, or left for the end of
/// its turn. Says what happened to message <id>.
fn msg_deliver_now(to: &str, id: &str) {
    let agent = session_val(to, "agent");
    if session_val(to, "sandbox") == "on" {
        out(&format!(
            "staged for {to} ({id}): it is sandboxed, so its messages wait for you even with Automatic delivery\n"
        ));
        return;
    }
    if !deliverable_agent(&agent) {
        let a = if agent.is_empty() { "an unknown agent" } else { &agent };
        out(&format!("staged for {to} ({id}): it runs {a}, whose turn ends Pulsar can't tell, so it waits for you\n"));
        return;
    }
    if agent == "claude" && cond(|| mail_paths(to).is_some()) {
        // Claude: its mail waiter takes it between turns, nothing typed
        ee(agent_mail_render(to));
        if cond(|| mail_wait(to)) {
            out(&format!("delivered to {to} ({id})\n"));
            return;
        }
    }
    // typed only at a turn's end, at its own prompt, with nobody looking
    if at_prompt(&alert_now(to)) && !atmux_watched(to) && cond(|| agent_deliver(to)) {
        out(&format!("delivered to {to} ({id})\n"));
        return;
    }
    ee(agent_mail_render(to));
    out(&format!("queued for {to} ({id}): it goes in at the end of its turn\n"));
}

// ---------------------------------------------------------------------------
// Another machine (machine.sh): machine exec <name> -- agent stage ...
// ---------------------------------------------------------------------------

/// Where `out=$(cmd_machine exec ... 2>&1)` puts what it prints: one pipe
/// for stdout and stderr, read as it fills.
struct Sink {
    w: std::io::PipeWriter,
    reader: std::thread::JoinHandle<Vec<u8>>,
}

impl Sink {
    fn new() -> Sink {
        let (mut r, w) = std::io::pipe().unwrap_or_else(|e| die(&common::strerror(&e)));
        let reader = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut v);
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
    /// die's words, inside the capture
    fn die(&mut self, msg: &str) -> i32 {
        let c = common::colors();
        let _ = write!(self.w, "{}pulsar:{} {}\n", c.fail, c.reset, msg);
        1
    }
    fn finish(self) -> String {
        drop(self.w);
        run::subst_text(&self.reader.join().unwrap_or_default())
    }
}

/// `$(cmd ...)` inside the capture: its stdout, its stderr into the sink
fn sink_subst(s: &Sink, c: &mut Command, input: Option<&[u8]>) -> (i32, String) {
    c.stderr(s.stdio());
    run::subst(c, input, false)
}

/// `cmd_machine exec <m> -- agent <words>` (machine_target, then mssh with
/// machine_ssh_opts), as it runs in `$(... 2>&1)`: its status and what it
/// printed.
fn machine_exec(m: &str, words: &[String]) -> (i32, String) {
    let mut s = Sink::new();
    let st = machine_exec_in(&mut s, m, words);
    (st, s.finish())
}

fn machine_exec_in(s: &mut Sink, m: &str, words: &[String]) -> i32 {
    let machines = common::env_or("PULSAR_MACHINES", &format!("{}/pulsar/machines", config_home()));
    // machine_target
    let target = if common::readable(&machines) {
        let (st, t) = sink_subst(
            s,
            &mut cmd(
                "awk",
                &[r"-F\t", "-v", &format!("n={m}"), "$1 == n { print $2; f = 1; exit } END { exit !f }", &machines],
            ),
            None,
        );
        (st == 0).then_some(t)
    } else {
        None
    };
    let Some(target) = target else { return s.die(&format!("no machine called {m} (pulsar machine list)")) };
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
    // machine_ssh_opts
    let rt = common::env_str("XDG_RUNTIME_DIR");
    let rt = if rt.is_empty() { format!("/run/user/{}", sink_subst(s, &mut cmd("id", &["-u"]), None).1) } else { rt };
    let d = format!("{rt}/pulsar");
    let mut opts: Vec<String> =
        ["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15"].map(String::from).to_vec();
    let mut mk = cmd("mkdir", &["-p", &d]);
    mk.stderr(Stdio::null());
    unsafe {
        mk.pre_exec(|| {
            libc::umask(0o077);
            Ok(())
        });
    }
    if run::status_quiet(&mut mk) == 0 {
        opts.extend(["-o", "ControlMaster=auto", "-o", &format!("ControlPath={d}/ssh-%C"), "-o", "ControlPersist=yes"].map(String::from));
    } else {
        opts.extend(["-o", "ControlPath=none"].map(String::from));
    }
    // the words as bash's own quoting, as base64, for whatever shell is there
    let mut line: Vec<u8> = Vec::new();
    for w in &line_words {
        line.push(b' ');
        line.extend(crate::quote::printf_q(w.as_bytes()));
    }
    let (_, b64) = sink_subst(s, &mut cmd("base64", &["-w0"]), Some(&line[1.min(line.len())..]));
    let ssh = common::env_or("PULSAR_SSH", "ssh");
    let mut c = Command::new(&ssh);
    c.args(&opts).arg(&target).arg("--").arg(format!("bash -c \"$(printf %s {b64} | base64 -d)\""));
    s.both(&mut c);
    common::flush();
    match c.status() {
        Ok(st) => run::code(st),
        Err(e) => {
            let (msg, st) = run::not_started_words(std::ffi::OsStr::new(&ssh), &e);
            let _ = writeln!(s.w, "pulsar: {ssh}: {msg}");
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
            for r in glob(&sessions_dir(), ".session") {
                if !common::exists(&r) {
                    continue;
                }
                let (_, n) = run::subst(&mut cmd("basename", &[&r, ".session"]), None, false);
                mail_clear(&n);
            }
        }
    }
    let now = agent_conf_get("messages").unwrap_or_else(|| "on".into());
    if json {
        let c = msg_cap();
        let (d, a) = (delivery_mode(), announce_mode());
        exit(run::status(&mut cmd(
            "jq",
            &["-n", "-c", "--arg", "m", &now, "--argjson", "c", &c, "--arg", "d", d, "--arg", "a", a, P_MESSAGES],
        )));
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
    common::need("jq");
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
        exit(run::status(&mut cmd(
            "jq",
            &[
                "-n", "-c", "--arg", "d", &def, "--arg", "i", &inst, "--arg", "s", &sb, "--arg", "p", &push, "--arg", "m",
                &msgs, "--argjson", "c", &cap, "--arg", "dl", dl, "--arg", "an", an, P_SETTINGS,
            ],
        )));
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
    if !test_cmp(&lines, "2000", false, |a, b| a <= b) {
        lines = "2000".into();
    }
    if !running(&n) {
        die(&format!("{n} is not running (pulsar agent sessions)"));
    }
    let (st, text) = run::pipeline(
        vec![
            Stage { cmd: atmux(&["capture-pane", "-p", "-J", "-S", &format!("-{lines}"), "-t", &format!("={n}:")]), quiet: true },
            Stage::new("sed", &["-e", ":a", "-e", r"/^\n*$/{$d;N;ba", "-e", "}"]),
        ],
        Input::Inherit,
        Output::Capture,
    );
    if st != 0 {
        die(&format!("could not read {n}"));
    }
    let text = run::subst_text(&text);
    if json {
        common::need("jq");
        let a = session_val(&n, "agent");
        exit(run::status(&mut cmd("jq", &["-n", "-c", "--arg", "n", &n, "--arg", "a", &a, "--arg", "t", &text, P_READ])));
    }
    out(&format!("{text}\n"));
    exit(0)
}

/// Which session this is: the pane's own record, else the tmux pane whose
/// process this descends from. None where it's in none.
fn whoami_name() -> Option<String> {
    let rec = common::env_str("PULSAR_SESSION_RECORD");
    let mut name = String::new();
    if !rec.is_empty() {
        let (st, b) = run::subst(&mut cmd("basename", &[&rec, ".session"]), None, false);
        ee(st);
        name = b;
    } else if common::have("tmux") {
        let (st, p) = run::pipeline(
            vec![
                Stage { cmd: atmux(&["list-panes", "-a", "-F", "#{pane_pid} #{session_name}"]), quiet: true },
                Stage::new("awk", &["$2 !~ /~/"]),
            ],
            Input::Inherit,
            Output::Capture,
        );
        let panes = if st == 0 { run::subst_text(&p) } else { String::new() };
        let mut pid = unsafe { libc::getppid() }.to_string();
        while !pid.is_empty() && test_cmp(&pid, "1", true, |a, b| a > b) {
            let (st, nm) = subst_here(
                &mut cmd("awk", &["-v", &format!("p={pid}"), "$1 == p { print $2; exit }"]),
                &panes,
                false,
            );
            ee(st);
            name = nm;
            if !name.is_empty() {
                break;
            }
            let (st, pp) = run::subst(&mut cmd("awk", &["/^PPid:/ { print $2 }", &format!("/proc/{pid}/status")]), None, true);
            pid = if st == 0 { pp } else { String::new() };
        }
    }
    (!name.is_empty()).then_some(name)
}

/// pulsar agent whoami [--json]
pub fn agent_whoami(json: bool) -> ! {
    let Some(name) = whoami_name() else { die("not in an agent session") };
    if json {
        exit(run::status(&mut cmd("jq", &["-n", "-c", "--arg", "n", &name, P_WHOAMI])));
    }
    out(&format!("{name}\n"));
    exit(0)
}

/// `$(JSON=0 agent_whoami 2>/dev/null)`: in a subshell, so set -e is off
/// and its die only ends the subshell; what it runs sees JSON=0.
fn whoami_sub() -> Option<String> {
    let old = std::env::var_os("JSON");
    std::env::set_var("JSON", "0");
    let r = cond(whoami_name);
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
        if src == "-" {
            let (st, o) = run::capture(&mut cmd("cat", &[]), None, false);
            if st != 0 {
                die("could not read the text from stdin");
            }
            text = run::subst_text_warn(&o);
        } else {
            if !(common::is_file(&src) && common::readable(&src)) {
                die(&format!("no file to read the text from: {src}"));
            }
            let (st, o) = run::capture(&mut cmd("cat", &["--", &src]), None, false);
            if st != 0 {
                die(&format!("could not read {src}"));
            }
            text = run::subst_text_warn(&o);
        }
    }
    // <session>@<machine>: to a session on another of your machines, through
    // that machine's own `agent stage`; from <you>@<this machine's name>
    if to.contains('@') {
        send_remote(&to, &from, &re, &text);
    }
    if to.is_empty() || to.starts_with('-') || !name_chars(&to) {
        die(SEND_USAGE);
    }
    // from another machine's session it reads <session>@<machine>
    if from.matches('@').count() >= 2 || from.starts_with('@') || from.ends_with('@') {
        die("--from is a session's name");
    }
    if !from.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'@' || b == b'-') {
        die("--from is a session's name");
    }
    if !has_words(&text) {
        die(SEND_USAGE);
    }
    if from == to {
        die("a session can't message itself");
    }
    if !running(&to) {
        die(&format!("{to} is not running (pulsar agent sessions)"));
    }
    if !(job.is_empty() || job.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')) {
        die("--job is a job's name");
    }
    if !name_chars(&job) {
        die("--job is a job's name");
    }
    if !job.is_empty() {
        let jt = crate::job::job_get(&job, "token").unwrap_or_default();
        let ok = !jt.is_empty()
            && common::env_str("PULSAR_JOB_TOKEN") == jt
            && crate::job::job_get(&job, "notify").unwrap_or_default() == to;
        if !ok {
            die("--job is for Pulsar's own notice that a job ended, from that job");
        }
    }
    common::need("jq");
    let d = sessions_dir();
    ee(mkdir_p(&d));
    // one message at a time into a session's queue: the lock goes with
    // this process
    let lockfd = exec_open(&format!("{d}/{to}.lock"));
    if !flock(lockfd) {
        die(&format!("{to}'s messages are busy; try again"));
    }
    let (st, at) = date_s();
    ee(st);
    // the switch and the cap hold for every sender, named or not; Pulsar's
    // own job notices are one per job and only to the session that asked
    if job.is_empty() && agent_conf_get("messages").as_deref() == Some("off") {
        die(OFF);
    }
    let (st, log) = msg_log_json();
    if st != 0 {
        die(&format!("could not read the message log {}", msg_log()));
    }
    if job.is_empty() {
        let cap = msg_cap();
        let since = arith(&format!("{at} - 600")).to_string();
        let (st, recent) = subst_here(
            &mut cmd("jq", &["-s", "--arg", "f", &from, "--arg", "t", &to, "--argjson", "since", &since, P_RECENT]),
            &log,
            false,
        );
        if st != 0 {
            die(&format!("could not read the message log {}", msg_log()));
        }
        if !test_cmp(&recent, &cap, false, |a, b| a < b) {
            let who = if from.is_empty() { "a sender that gave no name" } else { &from };
            die(&format!("{who} has sent {to} {recent} messages in 10 minutes; that's the limit (a loop?)"));
        }
    }
    if !re.is_empty() {
        if !is_id(&re) {
            die("--reply-to is a message's id (pulsar agent inbox)");
        }
        let mut c = cmd("jq", &["-e", "-s", "--arg", "r", &re, P_REPLY]);
        c.stdin(Stdio::from(here(&log))).stdout(Stdio::null());
        if run::status(&mut c) != 0 {
            die(&format!("no message {re} (pulsar agent inbox)"));
        }
    }
    let id = msg_new_id(&at);
    let mode = delivery_mode();
    // auto: sent while delivery was Automatic, so it goes in on its own;
    // announce: never from here (cmd_agent clears it from the environment)
    let (st, line) = run::subst(
        &mut cmd(
            "jq",
            &[
                "-n", "-c", "--arg", "i", &id, "--arg", "f", &from, "--arg", "t", &to, "--arg", "x", &text, "--argjson", "a", &at,
                "--arg", "r", &re, "--arg", "j", &job, "--arg", "au", mode, "--arg", "an", "", P_LINE,
            ],
        ),
        None,
        false,
    );
    ee(st);
    let fd = msg_lock();
    ee(write_to(&msg_log(), format!("{line}\n").as_bytes(), true));
    ee(msg_log_trim());
    exec_close(fd);
    if mode != "automatic" {
        // nothing left where a hook would hand it over
        mail_clear(&to);
        out(&format!(
            "staged for {to} ({id}): it reaches the agent when you paste it in from the Agents app, or tell the agent to read its inbox\n"
        ));
        exit(0);
    }
    msg_deliver_now(&to, &id);
    exit(0)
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
    let (st, h) = run::pipeline(
        vec![
            Stage::new("hostname", &["-s"]).quiet(),
            Stage::new("tr", &["[:upper:]", "[:lower:]"]),
            Stage::new("tr", &["-c", "a-z0-9-\\n", "-"]),
        ],
        Input::Inherit,
        Output::Capture,
    );
    let here_name = if st == 0 { run::subst_text(&h) } else { String::new() };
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
    common::need("jq");
    let (st, at) = date_s();
    ee(st);
    let (st, o) = machine_exec(rm, &fwd);
    if st != 0 {
        if o.contains("unknown agent command: stage") {
            die(&format!(
                "{rm} runs an older Pulsar, which types messages into the agent's prompt; update {rm} to message it"
            ));
        }
        die(if o.is_empty() { format!("could not reach {rm}") } else { o }.as_str());
    }
    // logged here once it's there, under the id it has there, so the Inbox
    // lists it as sent
    let (st, id) = run::pipeline(
        vec![Stage::new("grep", &["-o", "-m", "1", "(m[0-9]*-[0-9a-f]*)"]), Stage::new("tr", &["-d", "()"])],
        Input::File(here(&o)),
        Output::Capture,
    );
    let mut id = if st == 0 { run::subst_text(&id) } else { String::new() };
    if id.is_empty() {
        id = msg_new_id(&at);
    }
    ee(mkdir_p(&sessions_dir()));
    let fd = msg_lock();
    let mut c = cmd(
        "jq",
        &["-n", "-c", "--arg", "i", &id, "--arg", "f", from, "--arg", "t", to, "--arg", "x", text, "--argjson", "a", &at, "--arg", "r", re, P_REMOTE_LINE],
    );
    ee(run_into(&mut c, &msg_log(), true));
    exec_close(fd);
    out(&format!("{o}\n"));
    exit(0)
}

/// inbox_manage <op> <id>...: the Agents app's inbox, across every session.
fn inbox_manage(json: bool, op: &str, ids: &[String]) -> ! {
    let fd = msg_lock();
    ee(msg_purge(None));
    let (st, log) = msg_log_json();
    if st != 0 {
        die(&format!("could not read the message log {}", msg_log()));
    }
    let trash = msg_trash();
    let d = sessions_dir();
    if op == "everyone" {
        exec_close(fd);
        if !json {
            die("--everyone is for the Agents app; add --json");
        }
        let mut reads = String::new();
        for f in glob(&d, ".read") {
            if !common::exists(&f) {
                continue;
            }
            let (_, b) = run::subst(&mut cmd("basename", &[&f, ".read"]), None, false);
            let (st, r) = run::subst(&mut cmd("sed", &[&format!("s|^|{b} |"), &f]), None, false);
            ee(st);
            reads.push_str(&r);
            reads.push('\n');
        }
        let ps = ProcSub::new(Sub::Cmds(vec![cmd("cat", &[&trash])], true, b""));
        let mut c = cmd("jq", &["-c", "-s", "--arg", "r", &reads, "--rawfile", "t", FD63, P_EVERYONE]);
        ps.give(&mut c);
        c.stdin(Stdio::from(here(&log)));
        ee(run::status(&mut c));
        drop(ps);
        exit(0);
    }
    if op == "empty-trash" {
        let (st, o) = if common::is_file(&trash) {
            run::pipeline(
                vec![Stage::new("awk", &["NF >= 1 { print $1 }", &trash]), Stage::new("grep", &["-c", "."])],
                Input::Inherit,
                Output::Capture,
            )
        } else {
            run::pipeline(vec![Stage::new("grep", &["-c", "."])], Input::Bytes(Vec::new()), Output::Capture)
        };
        let _ = st;
        let k = run::subst_text(&o);
        let cut = (arith(&date_s().1).wrapping_add(1)).to_string();
        ee(msg_purge(Some(cut)));
        exec_close(fd);
        out(&format!("deleted {k} message{} for good\n", if k == "1" { "" } else { "s" }));
        exit(0);
    }
    let (st, now) = date_s();
    ee(st);
    for i in ids {
        let (st, o) = run::pipeline(
            vec![Stage::new("jq", &["-r", "--arg", "i", i, P_TO]), Stage::new("head", &["-n", "1"])],
            Input::File(here(&log)),
            Output::Capture,
        );
        ee(st);
        let to = run::subst_text(&o);
        if to.is_empty() {
            exec_close(fd);
            die(&format!("no message {i} (pulsar agent inbox --everyone --json)"));
        }
        match op {
            "delete" => {
                if run::status_quiet(&mut cmd("grep", &["-q", &format!("^{i} "), &trash])) != 0 {
                    ee(write_to(&trash, format!("{i} {now}\n").as_bytes(), true));
                }
            }
            "restore" => {
                if common::is_file(&trash) {
                    let tmp = format!("{trash}.tmp");
                    run_into(&mut cmd("grep", &["-v", &format!("^{i} "), &trash]), &tmp, false);
                    ee(mv_f(&tmp, &trash));
                }
            }
            _ => {
                // a message to another machine's session is read there
                if to.contains('@') || !name_chars(&to) {
                    continue;
                }
                let rf = format!("{d}/{to}.read");
                if op == "set-read" {
                    if run::status_quiet(&mut cmd("grep", &["-qxF", i, &rf])) != 0 {
                        ee(write_to(&rf, format!("{i}\n").as_bytes(), true));
                    }
                } else if common::is_file(&rf) {
                    let tmp = format!("{rf}.tmp");
                    run_into(&mut cmd("grep", &["-vxF", i, &rf]), &tmp, false);
                    ee(mv_f(&tmp, &rf));
                }
            }
        }
    }
    exec_close(fd);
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
            run::subst(&mut atmux(&["display-message", "-p", "-t", &t, "#{pane_in_mode} #{bracket_paste_flag}"]), None, true);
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
        common::need("jq");
        inbox_manage(json, &op, &ids);
    }
    if n.is_empty() {
        n = whoami_sub().unwrap_or_else(|| die("which session? pulsar agent inbox <session>"));
    }
    if !name_chars(&n) {
        die(INBOX_USAGE);
    }
    common::need("jq");
    let fd = msg_lock();
    ee(msg_purge(None));
    exec_close(fd);
    let d = sessions_dir();
    let read = format!("{d}/{n}.read");
    let (st, trash) = trashed_spaced();
    ee(st);
    if markall {
        if !take.is_empty() {
            die("--take or --mark-read, not both");
        }
        let (tr, mut tr_awk) = (msg_trash(), None);
        if common::is_file(&tr) {
            tr_awk = Some(cmd("awk", &["NF >= 1 { print $1 }", &tr]));
        }
        // <(cat "$read" 2>/dev/null; msg_trashed; echo .)
        let mut cs = vec![{
            let mut c = cmd("cat", &[&read]);
            c.stderr(Stdio::null());
            c
        }];
        cs.extend(tr_awk);
        let ps = ProcSub::new(Sub::Cmds(cs, false, b".\n"));
        let mut g = cmd("grep", &["-vxF", "-f", FD63]);
        ps.give(&mut g);
        let (_, o) = after_log(
            vec![Stage::new("jq", &["-r", "--arg", "n", &n, P_MARKALL]), Stage { cmd: g, quiet: false }],
            Output::Capture,
        );
        drop(ps);
        let new = run::subst_text(&o);
        ee(mkdir_p(&d));
        let fd = msg_lock();
        let mut k = "0".to_string();
        if !new.is_empty() {
            ee(write_to(&read, format!("{new}\n").as_bytes(), true));
            let (st, c) = subst_here(&mut cmd("grep", &["-c", "."]), &new, false);
            ee(st);
            k = c;
        }
        exec_close(fd);
        out(&format!("marked {k} message{} to {n} read\n", if k == "1" { "" } else { "s" }));
        exit(0);
    }
    if !paste.is_empty() && take.is_empty() {
        die("--paste goes with --take");
    }
    if !take.is_empty() {
        let mut c = cmd("awk", &["!seen[$0]++"]);
        c.stdin(Stdio::from(feed(take.iter().map(|t| format!("{t}\n")).collect::<String>().into_bytes())));
        take = mapfile(&run::subst(&mut c, None, false).1);
        if !paste.is_empty() {
            inbox_paste_ready(&paste);
        }
        let want = format!(" {} ", take.join(" "));
        let (st, got) = after_log(
            vec![Stage::new("jq", &["-c", "--arg", "n", &n, "--arg", "ids", &want, "--arg", "t", &format!(" {trash} "), P_TAKE])],
            Output::Capture,
        );
        if st != 0 {
            die(&format!("could not read the message log {}", msg_log()));
        }
        let got = run::subst_text(&got);
        let (_, k) = subst_here(&mut cmd("grep", &["-c", "."]), &got, false);
        if !test_cmp(&k, &take.len().to_string(), false, |a, b| a == b) {
            die(&format!("not every one of {} is a message to {n} (pulsar agent inbox {n})", take.join(" ")));
        }
        ee(mkdir_p(&d));
        if inbox_text(&got, Output::Inherit).0 != 0 {
            die("could not read the messages");
        }
        let fd = msg_lock();
        ee(write_to(&read, take.iter().map(|t| format!("{t}\n")).collect::<String>().as_bytes(), true));
        exec_close(fd);
        exit(0);
    }
    // reading another session's inbox doesn't mark its messages read
    let me = whoami_sub().unwrap_or_default();
    if !(n == me || me.is_empty()) {
        keep = true;
    }
    let ps = ProcSub::new(Sub::Cmds(vec![cmd("cat", &[&read])], true, b""));
    let mut c = cmd(
        "jq",
        &[
            "-c", "-s", "--arg", "n", &n, "--rawfile", "r", FD63, "--argjson", "u", if unread { "1" } else { "0" }, "--arg", "t",
            &format!(" {trash} "), P_ROWS,
        ],
    );
    ps.give(&mut c);
    let (st, o) = after_log(vec![Stage { cmd: c, quiet: false }], Output::Capture);
    drop(ps);
    let rows = if st == 0 { run::subst_text(&o) } else { "[]".to_string() };
    if !keep {
        ee(mkdir_p(&d));
        let fd = msg_lock();
        let mut c = cmd("jq", &["-r", "--arg", "n", &n, P_UNREAD_IDS]);
        c.stdin(Stdio::from(here(&rows)));
        ee(run_into(&mut c, &read, true));
        exec_close(fd);
    }
    if json {
        out(&format!("{rows}\n"));
        exit(0);
    }
    let (_, len) = subst_here(&mut cmd("jq", &["length"]), &rows, false);
    if !test_cmp(&len, "0", false, |a, b| a > b) {
        out(&format!("no messages{} for {n}\n", if unread { " unread" } else { "" }));
        exit(0);
    }
    let mut c = cmd("jq", &["-r", "--arg", "n", &n, P_LIST]);
    c.stdin(Stdio::from(here(&rows)));
    exit(run::status(&mut c))
}
