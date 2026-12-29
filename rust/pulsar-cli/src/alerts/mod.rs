//! pulsar agent notify <session>: what tmux's alert-bell hook runs on the
//! host when an agent's session rings its bell. "Your agent is waiting": a
//! desktop notification when an agent in a session you are not looking at
//! needs you, with a button that opens it (the Agents app, else a
//! terminal).
//!
//! The bell is the one signal that reaches the host's tmux from wherever
//! the agent runs. Claude's hooks (agent run gives them to it) leave what
//! Claude said in ~/.local/state/pulsar/agent-alerts/<conversation>.json
//! (the sandbox's home, when sandboxed), so the notification can say why;
//! agy's and Codex's turn-end hooks leave <session>.turn beside the
//! session's record. A turn's end also snapshots the session's files for
//! agent diff --last-turn, in the background, and under Automatic delivery
//! what waits for the agent goes in (messages).
//!
//! What it uses of other groups is private here, with paths as bytes (a
//! home need not be UTF-8): the sessions' records and their tmux server,
//! the sandbox's homes, agent.conf, the agents' names, and messages'
//! delivery and mail (mail.rs).

mod follow;
mod mail;

pub use follow::{agent_follow, agent_settle};

use crate::common::{self, die};
// a command's output with the newlines at its end off; the second says so
// when a NUL was dropped from it
use crate::run::{self, trimmed_bytes, trimmed_bytes_warn};
use std::ffi::{CString, OsStr};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};

type B = Vec<u8>;

/// Where Claude's hooks leave their note and its mail, under a home.
const ALERTS_REL: &[u8] = b".local/state/pulsar/agent-alerts";

const USAGE: &str = "usage: pulsar agent notify <session> (tmux runs this)";

/// The agents: name, command, how it installs, package, how it takes a
/// prompt, and what it is called.
const AGENTS_TABLE: &str = r###"claude	claude	npm	@anthropic-ai/claude-code	arg	Claude Code (Anthropic)
codex	codex	npm	@openai/codex	arg	Codex CLI (OpenAI)
agy	agy	download	antigravity.google	i	Antigravity CLI (Google)
opencode	opencode	npm	@opencode/cli	prompt	opencode (open source, any provider)"###;

const AGENTS_RETIRED: &str = r###"gemini	gemini	npm	@google/gemini-cli	i	Gemini CLI (Google)
aider	aider	uv	aider-chat	read	aider (open source, any provider)"###;

/// What the transient unit runs: the notification, its buttons, and what a
/// click opens. $1 title, $2 body, $3 this CLI, $4 the agent, $5 the
/// session, $6 the file keeping the notification's id, $7 the Agents app
/// (if installed), $8 1 when the app can take it.
const SCRIPT: &str = r###"rid=$(cat "$6" 2>/dev/null)
tok=$(mktemp) || exit 0
term=""
[ "$8" != 1 ] || term="--action=terminal=Open in Terminal"
notify-send --app-name=Pulsar --icon=digital.arclight.Pulsar.Agents --print-id ${rid:+--replace-id="$rid"} \
    --action=attach=Open ${term:+"$term"} --activation-token-fd=3 -- "$1" "$2" 3>"$tok" | {
    read -r id && printf "%s\n" "$id" > "$6"
    read -r a
    # the token is written once notify-send is done: read it after its end
    cat > /dev/null
    t=$(cat "$tok"); rm -f "$tok"
    case "$a" in attach|terminal) ;; *) exit 0 ;; esac
    rm -f "$6"
    if [ "$a" = attach ]; then
        # the agents app running now, wherever it was started from; else
        # the installed one; else a terminal after all
        case "$t" in *[\"\\]*) t="" ;; esac
        if gdbus call --session --dest digital.arclight.Pulsar.Agents --object-path /digital/arclight/Pulsar/Agents \
            --method org.gtk.Actions.Activate open-session "[<\"$5\">]" "{\"activation-token\": <\"$t\">}" \
            >/dev/null 2>&1; then
            exit 0
        fi
        [ -z "$7" ] || XDG_ACTIVATION_TOKEN=$t exec "$7" "$5"
    fi
    # -s, a Ptyxis of its own: the first Ptyxis of a login restores the last
    # session, and the agent window came up behind a restored shell tab
    XDG_ACTIVATION_TOKEN=$t exec ptyxis -s --new-window -- "$3" agent run "$4" --tmux "$5"
}"###;

// ---------------------------------------------------------------------------
// Bytes, the environment, files
// ---------------------------------------------------------------------------

fn os(b: &[u8]) -> &OsStr {
    OsStr::from_bytes(b)
}

fn o<S: AsRef<OsStr> + ?Sized>(s: &S) -> &OsStr {
    s.as_ref()
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn join(parts: &[&[u8]]) -> B {
    parts.concat()
}

/// A variable's value as bytes; empty when it isn't set
fn env_b(name: &str) -> B {
    std::env::var_os(name).map(|v| v.into_vec()).unwrap_or_default()
}

/// A variable's value as bytes, or the default when it has none
fn env_or_b(name: &str, default: &[u8]) -> B {
    let v = env_b(name);
    if v.is_empty() {
        default.to_vec()
    } else {
        v
    }
}

fn path(b: &[u8]) -> &Path {
    Path::new(os(b))
}

/// A regular file, or a link to one
fn is_file(b: &[u8]) -> bool {
    !b.is_empty() && std::fs::metadata(path(b)).map_or(false, |m| m.is_file())
}

/// A symbolic link
fn is_link(b: &[u8]) -> bool {
    !b.is_empty() && std::fs::symlink_metadata(path(b)).map_or(false, |m| m.file_type().is_symlink())
}

fn access(b: &[u8], mode: i32) -> bool {
    let Ok(c) = CString::new(b) else { return false };
    !b.is_empty() && unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), mode, libc::AT_EACCESS) == 0 }
}

/// This user can read it
fn readable(b: &[u8]) -> bool {
    access(b, libc::R_OK)
}

/// Seconds since 1970.
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// When a file last changed (a link's own time, not its target's), in
/// seconds since 1970; 0 when it can't be told.
fn mtime(f: &[u8]) -> i64 {
    std::fs::symlink_metadata(path(f)).map_or(0, |m| m.mtime())
}

/// The path with ~ for your home at its start
fn tilde(p: &[u8]) -> B {
    let h = env_b("HOME");
    match p.strip_prefix(h.as_slice()) {
        Some(rest) => join(&[b"~", rest]),
        None => p.to_vec(),
    }
}

/// A file removed; one that isn't there is no failure.
fn gone(p: &[u8]) -> std::io::Result<()> {
    match std::fs::remove_file(path(p)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A failure the run goes on after: one line saying what and why.
fn warn(r: std::io::Result<()>, what: &[u8]) {
    if let Err(e) = r {
        common::flush();
        eprintln!("pulsar: {}: {e}", lossy(what));
    }
}

// ---------------------------------------------------------------------------
// Locks, and work done quietly or in the background
// ---------------------------------------------------------------------------

/// A lock's file opened for writing (created or truncated) at the first
/// free descriptor from 10, where it stays open for the commands run after
/// (flock is handed it by number). The reason when it can't be.
fn open_fd(p: &[u8]) -> Result<i32, std::io::Error> {
    let c = CString::new(p).map_err(|_| std::io::Error::from_raw_os_error(libc::ENOENT))?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC, 0o666) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let n = unsafe { libc::fcntl(fd, libc::F_DUPFD, 10) };
    let e = std::io::Error::last_os_error();
    unsafe { libc::close(fd) };
    if n < 0 {
        return Err(e);
    }
    Ok(n)
}

/// f with this program's stdout and stderr on /dev/null: the real ones
/// are kept aside (at descriptors from 10) for the call.
fn quietly<T>(f: impl FnOnce() -> T) -> T {
    common::flush();
    let null = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
    let s1 = unsafe { libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 10) };
    unsafe { libc::dup2(null, 1) };
    let s2 = unsafe { libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 10) };
    unsafe {
        libc::dup2(1, 2);
        libc::close(null);
    }
    let r = f();
    common::flush();
    unsafe {
        if s1 >= 0 {
            libc::dup2(s1, 1);
            libc::close(s1);
        } else {
            libc::close(1);
        }
        if s2 >= 0 {
            libc::dup2(s2, 2);
            libc::close(s2);
        } else {
            libc::close(2);
        }
    }
    r
}

/// f in a process of its own that this one doesn't wait for: without the
/// session's lock, its output nowhere, its input /dev/null, and SIGINT and
/// SIGQUIT ignored.
fn background(lockfd: i32, f: impl FnOnce()) {
    common::flush();
    let pid = unsafe { libc::fork() };
    if pid != 0 {
        return;
    }
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
        libc::dup2(null, 0);
        libc::dup2(null, 1);
        libc::dup2(1, 2);
        if null > 2 {
            libc::close(null);
        }
        libc::close(lockfd);
    }
    f();
    common::flush();
    unsafe { libc::_exit(0) }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// Where every session's record, lock and turn mark are
fn agent_sessions() -> B {
    let st = env_b("XDG_STATE_HOME");
    let st = if st.is_empty() { join(&[&env_b("HOME"), b"/.local/state"]) } else { st };
    env_or_b("PULSAR_AGENT_SESSIONS", &join(&[&st, b"/pulsar/agents"]))
}

/// The sandbox's homes, one per agent
fn sandbox_homes() -> B {
    let d = env_b("XDG_DATA_HOME");
    let d = if d.is_empty() { join(&[&env_b("HOME"), b"/.local/share"]) } else { d };
    env_or_b("PULSAR_SANDBOX_HOMES", &join(&[&d, b"/pulsar/sandbox"]))
}

/// agent.conf (messages, delivery, announce)
fn agent_conf() -> B {
    let d = env_b("XDG_CONFIG_HOME");
    let d = if d.is_empty() { join(&[&env_b("HOME"), b"/.config"]) } else { d };
    env_or_b("PULSAR_AGENT_CONF", &join(&[&d, b"/pulsar/agent.conf"]))
}

/// The Agents app: Open in a notification goes to the session there
fn agents_app() -> B {
    env_or_b("PULSAR_AGENTS_APP", b"/usr/libexec/pulsar/pulsar-agents")
}

// ---------------------------------------------------------------------------
// Sessions: their records and their tmux server
// ---------------------------------------------------------------------------

/// One key of a session's record (`key=value` a line).
fn session_get(s: &[u8], key: &str) -> Option<B> {
    let f = join(&[&agent_sessions(), b"/", s, b".session"]);
    if !readable(&f) {
        return None;
    }
    let data = std::fs::read(path(&f)).ok()?;
    let data: B = data.into_iter().filter(|&b| b != 0).collect();
    for l in data.split_inclusive(|&b| b == b'\n') {
        let Some(l) = l.strip_suffix(b"\n") else { break };
        let (k, mut v) = match l.iter().position(|&b| b == b'=') {
            Some(i) => (&l[..i], &l[i + 1..]),
            None => (l, &l[l.len()..]),
        };
        // the value is the rest of the line, less one = at its end when it
        // holds no other ("b=" is b, "d==" stays)
        if let Some(t) = v.strip_suffix(b"=") {
            if !t.contains(&b'=') {
                v = t;
            }
        }
        if k == key.as_bytes() {
            return Some(v.to_vec());
        }
    }
    None
}

/// A key of a session's record; empty when it has none
fn session_val(s: &[u8], key: &str) -> B {
    session_get(s, key).unwrap_or_default()
}

/// The id a Claude session's hooks were started with,
/// which names its alert and mail files: its id, unless Claude carried on
/// in another transcript since, when the id it had.
fn hook_id(s: &[u8]) -> Option<B> {
    session_get(s, "hook_id").or_else(|| session_get(s, "id"))
}

/// A Claude Code conversation id (UUID: lowercase hex digits and hyphens).
fn valid_claude_id(id: &[u8]) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with(b"-")
        && id.iter().all(|&b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

/// Updates a Claude session's recorded conversation id when Claude starts
/// or switches to a new conversation inside the running session (/clear,
/// /resume, /compact). Keeps the original id in hook_id so the running
/// process's hooks keep finding their alert and mail files, and clears
/// follow_seen, in one atomic rewrite that preserves the record's mtime.
fn record_claude_id(s: &[u8], new_id: &[u8]) {
    if !valid_claude_id(new_id) {
        return;
    }
    let cur = session_val(s, "id");
    if cur == new_id {
        return;
    }
    let dir = agent_sessions();
    let rec = join(&[&dir, b"/", s, b".session"]);
    let Ok(old) = std::fs::read(path(&rec)) else { return };
    let keep_hook = session_get(s, "hook_id").is_none() && !cur.is_empty();
    let mut text = Vec::with_capacity(old.len() + 96);
    for l in old.split_inclusive(|&c| c == b'\n') {
        let body = l.strip_suffix(b"\n").unwrap_or(l);
        if body.starts_with(b"id=") || body.starts_with(b"follow_seen=") || (keep_hook && body.starts_with(b"hook_id=")) {
            continue;
        }
        text.extend_from_slice(body);
        text.push(b'\n');
    }
    if keep_hook {
        text.extend_from_slice(b"hook_id=");
        text.extend_from_slice(&cur);
        text.push(b'\n');
    }
    text.extend_from_slice(b"id=");
    text.extend_from_slice(new_id);
    text.push(b'\n');
    let prefix = format!(".{}.", lossy(s));
    let Ok(mut tf) = tempfile::Builder::new().prefix(&prefix).suffix("").rand_bytes(6).tempfile_in(path(&dir)) else {
        return;
    };
    let wrote = (|| -> std::io::Result<()> {
        tf.write_all(&text)?;
        tf.as_file().sync_all()?;
        let m = std::fs::metadata(path(&rec))?;
        let ts = [
            libc::timespec { tv_sec: m.atime() as libc::time_t, tv_nsec: m.atime_nsec() as _ },
            libc::timespec { tv_sec: m.mtime() as libc::time_t, tv_nsec: m.mtime_nsec() as _ },
        ];
        let c_tmp = CString::new(tf.path().as_os_str().as_bytes())
            .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
        if unsafe { libc::utimensat(libc::AT_FDCWD, c_tmp.as_ptr(), ts.as_ptr(), 0) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    })();
    if wrote.is_ok() {
        let _ = tf.persist(path(&rec));
    }
}

/// tmux, on the agents' server; the config only matters when this starts it
fn atmux(args: &[&OsStr]) -> Command {
    let sock = common::env_or("PULSAR_AGENT_TMUX_SOCKET", "pulsar-agents");
    let conf = env_or_b("PULSAR_AGENT_TMUX_CONF", b"/usr/share/pulsar/agents-tmux.conf");
    let mut c = Command::new("tmux");
    c.arg("-L").arg(sock);
    if readable(&conf) {
        c.arg("-f").arg(os(&conf));
    }
    c.args(args);
    c
}

/// `=<session>:`, the target of a session's window
fn win(s: &[u8]) -> B {
    join(&[b"=", s, b":"])
}

/// tmux on the agents' server, what it complains of dropped: its status
fn atmux_quiet(args: &[&OsStr]) -> i32 {
    run::status_quiet(&mut atmux(args))
}

/// The same: its status and what it printed
fn atmux_out(args: &[&OsStr]) -> (i32, B) {
    let (st, o) = run::capture(&mut atmux(args), None, true);
    (st, trimmed_bytes(&o))
}

/// Whether the session runs there
fn atmux_running(s: &[u8]) -> bool {
    atmux_quiet(&[o("has-session"), o("-t"), os(&join(&[b"=", s]))]) == 0
}

/// A session's "waiting" (@pulsar-alert) as it is from now on, or none:
/// its agent works. @pulsar-since is when that changed.
fn alert(s: &[u8], word: Option<&[u8]>) {
    let w = win(s);
    let was = atmux_out(&[o("show-options"), o("-v"), o("-t"), os(&w), o("@pulsar-alert")]);
    let was = if was.0 == 0 { was.1 } else { B::new() };
    if was != word.unwrap_or(b"") {
        atmux_quiet(&[o("set-option"), o("-t"), os(&w), o("@pulsar-since"), o(&now().to_string())]);
    }
    match word {
        Some(a) => atmux_quiet(&[o("set-option"), o("-t"), os(&w), o("@pulsar-alert"), os(a)]),
        None => atmux_quiet(&[o("set-option"), o("-u"), o("-t"), os(&w), o("@pulsar-alert")]),
    };
}

/// Keeps the cursor's column at an empty prompt (@pulsar-prompt): where it
/// stands as the session comes to its prompt for the first time, or
/// further left if a draft typed ahead was there then. Column 0 is a prompt
/// not drawn yet: every agent's has a mark before it.
fn prompt_column(s: &[u8], first: bool) {
    let f = "#{cursor_flag} #{cursor_x} #{@pulsar-prompt}";
    let (_, v) = atmux_out(&[o("display-message"), o("-p"), o("-t"), os(&win(s)), o(f)]);
    let v = lossy(&v);
    let mut v = v.split(' ');
    let (shown, x, kept) = (v.next(), v.next().and_then(common::int), v.next().and_then(common::int));
    let Some(x) = x.filter(|&x| shown == Some("1") && x > 0) else { return };
    if first || kept.is_none_or(|k| x < k) {
        atmux_quiet(&[o("set-option"), o("-t"), os(&win(s)), o("@pulsar-prompt"), o(&x.to_string())]);
    }
}

/// Whether someone is looking at a session: a client on it (or on a view
/// of it), in a focused terminal.
fn atmux_watched(s: &[u8]) -> bool {
    let (st, clients) = atmux_out(&[
        o("list-clients"),
        o("-F"),
        o("#{?session_grouped,#{session_group},#{session_name}}\t#{client_flags}"),
    ]);
    st == 0
        && clients.split(|&b| b == b'\n').any(|l| {
            let mut f = l.split(|&b| b == b'\t');
            f.next() == Some(s) && f.next().is_some_and(|flags| flags.windows(7).any(|w| w == b"focused"))
        })
}

/// A session's size, and a hash of what's on its screen
fn screen_key(s: &[u8]) -> Option<B> {
    let t = win(s);
    let (st, size) = atmux_out(&[o("display"), o("-p"), o("-t"), os(&t), o("#{pane_width}x#{pane_height}")]);
    if st != 0 || size.is_empty() {
        return None;
    }
    // the first 16 digits of the screen's MD5
    let (_, screen) = run::capture(&mut atmux(&[o("capture-pane"), o("-p"), o("-t"), os(&t)]), None, true);
    let sum: String = <md5::Md5 as md5::Digest>::digest(&screen).iter().take(8).map(|b| format!("{b:02x}")).collect();
    Some(join(&[&size, b":", sum.as_bytes()]))
}

// ---------------------------------------------------------------------------
// The rest of what notify reads
// ---------------------------------------------------------------------------

/// What a known agent is called: the last column of its row.
fn agent_desc(agent: &[u8]) -> Option<B> {
    AGENTS_TABLE.lines().chain(AGENTS_RETIRED.lines()).find_map(|l| {
        let mut f = l.split('\t');
        (f.next().map(str::as_bytes) == Some(agent)).then(|| f.nth(4).unwrap_or("").as_bytes().to_vec())
    })
}

/// A regular file's contents, at most `max` bytes of them, read for at
/// most 2 s; None for a link, a FIFO or a device (opened once and checked
/// as opened: pulsar_core::safe_fs).
fn file_text(f: &[u8], max: u64) -> Option<B> {
    let f = f.to_vec();
    let (tx, rx) = std::sync::mpsc::channel();
    // a read that hangs (a stalled FUSE file) is left behind in its thread
    std::thread::spawn(move || {
        let _ = tx.send(pulsar_core::safe_fs::read_regular(os(&f), Some(max)));
    });
    let data = rx.recv_timeout(std::time::Duration::from_secs(2)).ok()?.ok()?;
    Some(trimmed_bytes_warn(&data))
}

/// A key of the JSON a hook left, when it has a value, as text: 0 and the
/// value, or 5 for text that is no JSON and for a value with no keys. A
/// NUL in the value is dropped, and said.
fn json_field(key: &str, js: &[u8]) -> (i32, B) {
    let mut st = 0;
    let mut out = B::new();
    match crate::jv::values(js) {
        None => st = 5,
        Some(vals) => {
            for v in &vals {
                match crate::jv::key(v, key) {
                    Some(x) if crate::jv::truthy(x) => {
                        out.extend_from_slice(crate::jv::raw(x).as_bytes());
                        out.push(b'\n');
                    }
                    Some(_) => {}
                    None => st = 5,
                }
            }
        }
    }
    (st, trimmed_bytes_warn(&out))
}

/// Whether this agy session clears its own
/// "waiting" when a turn starts (agy_turn_hook's PreInvocation): not in a
/// sandbox, and started after a hooks.json with it was written (agy reads
/// the file when it starts). One started before keeps the screen check.
fn agy_start_hook(s: &[u8]) -> bool {
    let f = join(&[&env_b("HOME"), b"/.gemini/config/hooks.json"]);
    if session_val(s, "sandbox") == b"on" {
        return false;
    }
    if !is_file(&f) {
        return false;
    }
    // the file is JSON, and the first PreInvocation hook under "pulsar" in
    // its last value has a command
    let has = std::fs::read(os(&f)).ok().and_then(|b| crate::jv::values(&b)).and_then(|vals| {
        let mut last = false;
        for v in &vals {
            let c = crate::jv::path(v, &["pulsar", "PreInvocation"]).and_then(|a| crate::jv::at(a, 0)).and_then(|h| crate::jv::key(h, "command"))?;
            if c.is_string() {
                last = true;
            }
        }
        Some(last)
    });
    if has != Some(true) {
        return false;
    }
    let (st, made) = atmux_out(&[o("display"), o("-p"), o("-t"), os(&win(s)), o("#{session_created}")]);
    if st != 0 {
        return false;
    }
    if made.is_empty() {
        return false;
    }
    let changed = match std::fs::symlink_metadata(path(&f)) {
        Ok(m) => m.mtime(),
        Err(e) => {
            warn(Err(e), &f);
            return false;
        }
    };
    common::int_or_say(&lossy(&made)).is_some_and(|made| changed <= made)
}

// ---------------------------------------------------------------------------
// agent notify
// ---------------------------------------------------------------------------

/// agent notify <session>: tmux's alert-bell hook runs this, on the host.
/// With --status <word> <message>, agent follow does: what an agy or Codex
/// session says it's doing, which then decides alone when it waits; its
/// bells only mark a turn's files and the mail a hook took.
pub fn agent_notify(args: &[String]) -> ! {
    let tname = args.first().map(String::as_str).unwrap_or("");
    if tname.is_empty() || !tname.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        die(USAGE);
    }
    let t = tname.as_bytes();
    let status = match args.get(1..).unwrap_or(&[]) {
        [flag, word, msg] if flag == "--status" => Some((word.as_str(), msg.as_str())),
        _ => None,
    };
    if status.is_some_and(|(w, _)| !matches!(w, "starting" | "idle" | "working" | "blocked" | "done")) {
        die(USAGE);
    }
    if !common::have("tmux") || !atmux_running(t) {
        common::exit(0);
    }
    let sessions = agent_sessions();
    // the record's time is when it was last active (agent sessions --json);
    // with no record there is none to set
    let record = join(&[&sessions, b"/", t, b".session"]);
    let at = std::time::SystemTime::now();
    let touched = std::fs::OpenOptions::new()
        .write(true)
        .open(path(&record))
        .and_then(|f| f.set_times(std::fs::FileTimes::new().set_accessed(at).set_modified(at)));
    match touched {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => die(&format!("{}: {e}", lossy(&record))),
        _ => {}
    }
    // one thing at a time on the session's queue: sends run alongside this
    // (the folder may not exist yet when the record was made by hand)
    common::or_die(std::fs::create_dir_all(path(&sessions)), &lossy(&sessions));
    let lock = join(&[&sessions, b"/", t, b".lock"]);
    let lockfd = common::or_die(open_fd(&lock), &lossy(&lock));
    if run::status(Command::new("flock").args(["-w", "10", &lockfd.to_string()])) != 0 {
        common::exit(0);
    }
    // A Stop hook (or Claude's waiter) took its mail and keeps it going: what
    // went is read, and it isn't waiting for anyone. Under Human-Driven
    // there's no mail for them to take, and none is left lying.
    if mail::delivery_mode() != "automatic" {
        mail::mail_clear(t);
    } else if status.is_none() && mail::agent_mail_taken(t) {
        common::exit(0);
    }
    // looking at it already (a client on it, in a focused terminal): it still
    // waits for you, but needs no desktop notification, and nothing is typed
    // in under your fingers
    let watched = atmux_watched(t);
    let agent = session_val(t, "agent");
    let dir = session_val(t, "dir");
    let id = hook_id(t).unwrap_or_default();
    let mut event: B = B::new();
    let mut msg: B = B::new();
    let mut turned = false;
    let mut aside = false;
    // an older Pulsar's session, or Claude: its bells say when it waits
    let followed = status.is_some() || !crate::sessions::status_now(tname).is_empty();
    if let Some((word, asks)) = status {
        atmux_quiet(&[o("set-option"), o("-t"), os(&win(t)), o("@pulsar-status"), o(word)]);
        atmux_quiet(&[o("set-option"), o("-u"), o("-t"), os(&win(t)), o("@pulsar-alert-screen")]);
        match word {
            "starting" => common::exit(0),
            "working" => {
                alert(t, None);
                common::exit(0);
            }
            "blocked" => {
                event = b"Notification".to_vec();
                msg = asks.as_bytes().to_vec();
            }
            _ => {
                event = b"Waiting".to_vec();
                prompt_column(t, word == "idle");
            }
        }
    }
    if agent == b"claude" && !id.is_empty() {
        // where this session's own hook writes: your home, or (sandboxed) the
        // sandbox's, which every sandboxed session shares and can write, so
        // it's never read for a session that isn't sandboxed
        let c = if session_val(t, "sandbox") == b"on" {
            join(&[&sandbox_homes(), b"/claude/", ALERTS_REL, b"/", &id, b".json"])
        } else {
            join(&[&env_b("HOME"), b"/", ALERTS_REL, b"/", &id, b".json"])
        };
        let f = if !is_file(&c) || is_link(&c) { B::new() } else { c };
        // read once: the file can change (or vanish, or turn into a FIFO)
        // between reads
        let mt = mtime(&f);
        let js = if !f.is_empty() && now() - mt <= 30 { file_text(&f, 65536) } else { None };
        if let Some(js) = js {
            let (st, e) = json_field("hook_event_name", &js);
            event = if st == 0 { e } else { B::new() };
            let (sst, sid) = json_field("session_id", &js);
            if sst == 0 {
                record_claude_id(t, &sid);
            }
            if !event.is_empty() {
                // its hooks run, so they say when it asks something: a still
                // screen is its prompt from now on (sessions.rs, agent_quiet)
                atmux_quiet(&[o("set-option"), o("-t"), os(&win(t)), o("@pulsar-hooked"), o("1")]);
            }
            // where its cursor stands when no dialog is open
            prompt_column(t, false);
            if event == b"SessionStart" && matches!(json_field("source", &js).1.as_slice(), b"startup" | b"resume" | b"clear") {
                // at its prompt, and nothing to tell you: a first message of
                // yours comes with a UserPromptSubmit of its own
                alert(t, Some(b"Stop"));
                common::exit(0);
            }
            if event == b"UserPromptSubmit" || event == b"PostToolUse" || event == b"SessionStart" {
                // a turn started, went on after a permission answer, or went
                // on after compacting its conversation
                // (another tool's end, while the question is still up, isn't the answer)
                if event != b"PostToolUse" || !crate::sessions::dialog_up(tname).unwrap_or(false) {
                    alert(t, None);
                }
                common::exit(0);
            }
            if event == b"PermissionRequest" {
                // It asks, unless something else answers for you (auto mode, a
                // hook of yours): so once the question is on its screen. The
                // desktop notice waits for Claude's own Notification.
                background(lockfd, || {
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    if crate::sessions::dialog_up(tname).unwrap_or(true) {
                        alert(t, Some(b"Notification"));
                    }
                });
                common::exit(0);
            }
            if event == b"Interrupt" {
                // you stopped it, so there's nothing to tell you, and nothing
                // is typed in: you may be about to say why
                alert(t, Some(b"Stop"));
                background(lockfd, || crate::undo::undo_snapshot_turn(t));
                common::exit(0);
            }
            // still at its prompt, a while after its turn: Stop said so.
            // Automatic delivery types in what waits, unless you're looking
            // at it (and may be typing).
            let kind = json_field("notification_type", &js).1;
            if kind == b"idle_prompt" {
                if !watched && !crate::sessions::dialog_up(tname).unwrap_or(false) {
                    quietly(|| mail::agent_deliver(t));
                }
                common::exit(0);
            }
            match kind.as_slice() {
                b"" | b"permission_prompt" | b"elicitation_dialog" | b"elicitation_url_dialog" => {}
                // something it did, with no question in it
                b"auth_success" | b"elicitation_complete" | b"elicitation_response" | b"agent_completed" => common::exit(0),
                // worth a notice, but it doesn't wait on this
                _ => aside = true,
            }
            let text: &str = if event == b"StopFailure" { "last_assistant_message" } else { "message" };
            let (st, m) = json_field(text, &js);
            msg = if st == 0 { m } else { B::new() };
        }
    }
    // agy's and Codex's bell is Pulsar's own turn-end hook (agy_turn_hook,
    // codex_turn_notify): the agent is waiting
    if event.is_empty() && matches!(agent.as_slice(), b"agy" | b"codex" | b"opencode") {
        let mark = join(&[&sessions, b"/", t, b".turn"]);
        let mmt = mtime(&mark);
        if is_file(&mark) && !is_link(&mark) && now() - mmt <= 30 {
            event = b"Waiting".to_vec();
            turned = true;
            common::or_die(gone(&mark), &lossy(&mark));
        } else if session_val(t, "sandbox") == b"on" {
            // can't be told apart from inside a sandbox; it takes no messages
            event = b"Waiting".to_vec();
        }
    }
    // a turn's real end (Claude's Stop, or Pulsar's own turn-end mark; not
    // a sandbox's bare bell): the files as it left them, for agent diff
    // --last-turn. In the background: a big checkout takes git a moment.
    if event == b"Stop" || event == b"StopFailure" {
        turned = true;
    }
    if turned {
        background(lockfd, || crate::undo::undo_snapshot_turn(t));
    }
    if followed && status.is_none() {
        common::exit(0);
    }
    // Automatic delivery: what waits goes in at a turn's end, with the agent
    // at its own prompt and nobody looking (agent_deliver checks the rest).
    // Never on a Notification (a permission question) or a bare bell.
    // Claude's Stop says it's there, but not whether a draft of yours is too.
    let free = || match agent.as_slice() {
        b"claude" => crate::sessions::dialog_up(tname) != Some(true),
        _ => !followed || crate::sessions::prompt_now(tname) == crate::sessions::Prompt::Free,
    };
    if !watched && mail::at_prompt(&event) && free() && quietly(|| mail::agent_deliver(t)) {
        common::exit(0);
    }
    // named as the sidebar names it: its title, if it has one
    let label = session_val(t, "title");
    let label = if label.is_empty() { t.to_vec() } else { label };
    let mut who = b"The agent".to_vec();
    if !agent.is_empty() {
        if let Some(d) = agent_desc(&agent) {
            // what it's called, less its maker in brackets
            who = match d.windows(2).position(|w| w == b" (") {
                Some(i) => d[..i].to_vec(),
                None => d,
            };
        }
    }
    // The title says what happened; the body only adds to it: what Claude
    // asked, when it asks, and the folder.
    let mut body = B::new();
    let title = match event.as_slice() {
        b"Stop" => join(&[&label, b": ", &who, b" is done"]),
        b"Notification" => {
            body = msg.clone();
            let says: &[u8] = if aside { b" has news" } else { b" needs you" };
            join(&[&label, b": ", &who, says])
        }
        b"StopFailure" => {
            body = msg.clone();
            join(&[&label, b": ", &who, b" stopped on an error"])
        }
        b"Waiting" => join(&[&label, b": ", &who, b" is waiting for you"]),
        _ => join(&[&label, b": ", &who, b" wants your attention"]),
    };
    if !dir.is_empty() {
        if !body.is_empty() {
            body.push(b'\n');
        }
        body.extend_from_slice(&join(&[b"In ", &tilde(&dir)]));
    }
    let bell: &[u8] = match event.as_slice() {
        b"" => b"bell",
        b"StopFailure" => b"Stop",
        e => e,
    };
    if !aside {
        alert(t, Some(bell));
    }
    if agent == b"agy" {
        atmux_quiet(&[o("set-option"), o("-u"), o("-t"), os(&win(t)), o("@pulsar-agy-idle")]);
    }
    // Codex says nothing when a turn starts (nor agy in a sandbox, which has
    // no tmux for its PreInvocation hook), so their "waiting" holds while the
    // screen stays the one the turn ended on (alert_now): taken a second on,
    // once the agent has drawn it, and without the session's lock. agy
    // outside one clears it itself (agy_turn_hook): until then it waits.
    if !followed && event == b"Waiting" && (agent != b"agy" || !agy_start_hook(t)) {
        background(lockfd, || {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let (_, a) = atmux_out(&[o("show-options"), o("-v"), o("-t"), os(&win(t)), o("@pulsar-alert")]);
            if a != b"Waiting" {
                common::exit(0);
            }
            if let Some(k) = screen_key(t) {
                common::exit_unless_ok(run::status(&mut atmux(&[
                    o("set-option"),
                    o("-t"),
                    os(&win(t)),
                    o("@pulsar-alert-screen"),
                    os(&k),
                ])));
            }
        });
    } else {
        atmux_quiet(&[o("set-option"), o("-u"), o("-t"), os(&win(t)), o("@pulsar-alert-screen")]);
    }
    // (one that just started has nothing to tell you)
    if watched || status.is_some_and(|(w, _)| w == "idle") {
        common::exit(0);
    }

    if !common::have("notify-send") {
        common::exit(0);
    }
    if env_b("XDG_RUNTIME_DIR").is_empty() {
        let (_, uid) = run::text(Command::new("id").arg("-u"), None, false);
        std::env::set_var("XDG_RUNTIME_DIR", format!("/run/user/{uid}"));
    }
    if !common::have("systemd-run") || agent.is_empty() {
        // -- : a session's title is the first words of a prompt, which can start with "-"
        run::status(Command::new("notify-send").args([
            o("--app-name=Pulsar"),
            o("--icon=digital.arclight.Pulsar.Agents"),
            o("--"),
            os(&title),
            os(&body),
        ]));
        common::exit(0);
    }
    // One notification per session at a time. The newer alert's unit takes
    // over from the last one's, and its notification REPLACES the last one
    // (--replace-id, the id kept in idf): stopping the old unit alone left
    // its notification on screen with nothing behind its button, and Claude
    // rings on every Stop and question, so the one people clicked was
    // usually such a dead one. The click's activation token goes to the
    // terminal, so its window comes to the front as it does from Pulsar
    // Settings, instead of opening behind or as "is ready".
    let unit = format!("pulsar-agent-{tname}");
    let idf = join(&[&env_b("XDG_RUNTIME_DIR"), b"/pulsar-agent-", t, b".notification"]);
    // this program by its real path, for the unit to run
    let own = crate::front::self_path();
    let me = common::or_die(std::fs::canonicalize(&own), &own.to_string_lossy()).into_os_string().into_encoded_bytes();
    let app_path = agents_app();
    let app = if access(&app_path, libc::X_OK) { app_path } else { B::new() };
    // the agents app can take it: installed, or running from anywhere (a
    // copy started by hand answers on the session bus as well). Then Open
    // goes there, and the notification offers a terminal as well.
    let reach = if !app.is_empty() {
        true
    } else if common::have("gdbus") {
        let (st, said) = run::capture(
            Command::new("gdbus").args([
                "call",
                "--session",
                "--dest",
                "org.freedesktop.DBus",
                "--object-path",
                "/org/freedesktop/DBus",
                "--method",
                "org.freedesktop.DBus.NameHasOwner",
                "digital.arclight.Pulsar.Agents",
            ]),
            None,
            true,
        );
        st == 0 && String::from_utf8_lossy(&said).contains("true")
    } else {
        false
    };
    run::status_quiet(Command::new("systemctl").args(["--user", "stop", &format!("{unit}.service")]));
    run::status_quiet(Command::new("systemd-run").args([
        o("--user"),
        o("--collect"),
        o("--quiet"),
        o(&format!("--unit={unit}")),
        o("--"),
        o("sh"),
        o("-c"),
        o(SCRIPT),
        o("sh"),
        os(&title),
        os(&body),
        os(&me),
        os(&agent),
        o(tname),
        os(&idf),
        os(&app),
        o(if reach { "1" } else { "0" }),
    ]));
    common::exit(0)
}
