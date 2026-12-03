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
//! (Port of cli/lib/alerts.sh's agent notify, with what it uses from other
//! parts, privately here: sessions.sh's AGENT_SESSIONS, session_get, atmux,
//! atmux_running and atmux_watched; sandbox.sh's SANDBOX_HOMES and
//! AGENT_CONF; agents.sh's agent_row and its tables; common.sh's file_text;
//! messages.sh's delivery and mail (mail.rs); undo.sh's undo_snapshot_turn
//! with git.sh's ugit (turn.rs). No pulsar command exposes those, so the
//! bash can't be asked for them. alerts.sh's agent_alert_settings,
//! agent_quiet and alert_now stay bash's: only agent run, agent sessions,
//! agent send and agent undo call them, in-process.)

mod mail;
mod turn;

use crate::common::{self, die};
use crate::run::{self, Input, Output, Stage};
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::JoinHandle;

type B = Vec<u8>;

/// Where Claude's hooks leave their note and its mail, under a home.
const ALERTS_REL: &[u8] = b".local/state/pulsar/agent-alerts";

const USAGE: &str = "usage: pulsar agent notify <session> (tmux runs this)";

/// agents.sh's rows: name, command, how it installs, package, how it
/// takes a prompt, and what it is called.
const AGENTS_TABLE: &str = r###"claude	claude	npm	@anthropic-ai/claude-code	arg	Claude Code (Anthropic)
codex	codex	npm	@openai/codex	arg	Codex CLI (OpenAI)
agy	agy	download	antigravity.google	i	Antigravity CLI (Google)
opencode	opencode	npm	@opencode/cli	prompt	opencode (open source, any provider)"###;

const AGENTS_RETIRED: &str = r###"gemini	gemini	npm	@google/gemini-cli	i	Gemini CLI (Google)
aider	aider	uv	aider-chat	read	aider (open source, any provider)"###;

const WATCHED_AWK: &str = r###"$1 == n && $2 ~ /focused/ { f = 1 } END { exit !f }"###;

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
// Bytes, the environment and bash's own tests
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

fn cat(parts: &[&[u8]]) -> B {
    parts.concat()
}

/// `${NAME:-}` as bytes
fn env_b(name: &str) -> B {
    std::env::var_os(name).map(|v| v.into_vec()).unwrap_or_default()
}

/// `${NAME:-default}` as bytes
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

/// `[ -f path ]`
fn is_file(b: &[u8]) -> bool {
    !b.is_empty() && std::fs::metadata(path(b)).map_or(false, |m| m.is_file())
}

/// `[ -d path ]`
fn is_dir(b: &[u8]) -> bool {
    !b.is_empty() && std::fs::metadata(path(b)).map_or(false, |m| m.is_dir())
}

/// `[ -L path ]`
fn is_link(b: &[u8]) -> bool {
    !b.is_empty() && std::fs::symlink_metadata(path(b)).map_or(false, |m| m.file_type().is_symlink())
}

fn access(b: &[u8], mode: i32) -> bool {
    let Ok(c) = CString::new(b) else { return false };
    !b.is_empty() && unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), mode, libc::AT_EACCESS) == 0 }
}

/// `[ -r path ]`
fn readable(b: &[u8]) -> bool {
    access(b, libc::R_OK)
}

/// What `$(...)` keeps of output: NUL bytes dropped, trailing newlines gone.
fn subst_b(o: &[u8]) -> B {
    let mut v: B = o.iter().copied().filter(|&b| b != 0).collect();
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// The same, with bash's warning when it dropped a NUL byte.
fn subst_warn(o: &[u8]) -> B {
    if o.contains(&0) {
        common::flush();
        eprintln!("pulsar: warning: command substitution: ignored null byte in input");
    }
    subst_b(o)
}

/// A number as bash's test reads one (`[ a -le b ]`): blanks around it, a
/// sign, decimal digits, within 64 bits. None, with test's complaint, when
/// it isn't one: the test then fails.
fn test_int(s: &str) -> Option<i64> {
    let t = s.trim_matches(|c| c == ' ' || c == '\t' || c == '\n');
    let d = t.strip_prefix(['+', '-']).unwrap_or(t);
    let v = if !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()) { t.parse::<i64>().ok() } else { None };
    if v.is_none() {
        common::flush();
        eprintln!("pulsar: [: {s}: integer expected");
    }
    v
}

/// `[ a -le b ]`
fn test_le(a: &str, b: &str) -> bool {
    match (test_int(a), test_int(b)) {
        (Some(x), Some(y)) => x <= y,
        _ => false,
    }
}

/// A number in `$(( ))`, as the files' times and date print them.
fn num(b: &[u8]) -> i64 {
    lossy(b).trim().parse().unwrap_or(0)
}

/// `$(date +%s)`
fn now() -> i64 {
    num(&run::subst(Command::new("date").arg("+%s"), None, false).1.into_bytes())
}

/// `$(stat -c %Y -- <file> 2>/dev/null) || <x>=0`
fn mtime(f: &[u8]) -> i64 {
    let (st, o) = run::capture(Command::new("stat").args(["-c", "%Y", "--"]).arg(os(f)), None, true);
    if st != 0 {
        return 0;
    }
    num(&subst_b(&o))
}

/// `${p/#"$HOME"/\~}`
fn tilde(p: &[u8]) -> B {
    let h = env_b("HOME");
    match p.strip_prefix(h.as_slice()) {
        Some(rest) => cat(&[b"~", rest]),
        None => p.to_vec(),
    }
}

/// `mapfile -t`: each line, the last one too when it has no newline
fn mapfile(o: &[u8]) -> Vec<B> {
    if o.is_empty() {
        return Vec::new();
    }
    let t = o.strip_suffix(b"\n").unwrap_or(o);
    t.split(|&b| b == b'\n').map(|l| l.to_vec()).collect()
}

/// rm -f, the command
fn rm_f(paths: &[&[u8]]) -> i32 {
    let mut c = Command::new("rm");
    c.arg("-f");
    for p in paths {
        c.arg(os(p));
    }
    run::status(&mut c)
}

/// mkdir -p, the command
fn mkdir_p(p: &[u8]) -> i32 {
    run::status(Command::new("mkdir").arg("-p").arg(os(p)))
}

// ---------------------------------------------------------------------------
// What bash does for a command: here-strings, process substitution,
// redirections, file descriptors and background subshells
// ---------------------------------------------------------------------------

/// A pipe whose read end is returned, written with `data` from a thread of
/// its own (so a full pipe never blocks this one), then closed. A reader
/// that goes early ends the writing, not this program: SIGPIPE is blocked
/// in that thread, as bash's own writer is a process apart.
fn feed(data: B) -> (OwnedFd, JoinHandle<()>) {
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        eprintln!("pulsar: pipe error: {}", common::strerror(&std::io::Error::last_os_error()));
        common::exit(1);
    }
    let r = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let mut w = unsafe { File::from_raw_fd(fds[1]) };
    let h = std::thread::spawn(move || {
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGPIPE);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        }
        let _ = w.write_all(&data);
    });
    (r, h)
}

/// `cmd <<<"$s"`: the command given s and a newline on its stdin; its
/// status and what it printed. `quiet`: its stderr to /dev/null.
fn here(mut c: Command, s: &[u8], quiet: bool) -> (i32, B) {
    let (r, h) = feed(cat(&[s, b"\n"]));
    c.stdin(Stdio::from(r));
    let res = run::capture(&mut c, None, quiet);
    drop(c);
    let _ = h.join();
    res
}

/// `cmd <(...)`: the command finds `fd` as /dev/fd/63, the name it's given,
/// as bash hands a process substitution over.
fn at_fd63(c: &mut Command, fd: &OwnedFd) {
    let raw = fd.as_raw_fd();
    unsafe {
        c.pre_exec(move || {
            if raw == 63 {
                let fl = libc::fcntl(63, libc::F_GETFD);
                if fl < 0 || libc::fcntl(63, libc::F_SETFD, fl & !libc::FD_CLOEXEC) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            } else if libc::dup2(raw, 63) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// `exec {var}>"<file>"`: the file opened for writing, created or
/// truncated, at the first free descriptor from 10, left open across exec
/// (what's run is handed it by number). The reason when it can't be.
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

/// `flock -w 10 <fd>`: its status
fn flock(fd: i32) -> i32 {
    run::status(Command::new("flock").args(["-w", "10", &fd.to_string()]))
}

/// `f >/dev/null 2>&1` for one of bash's functions: stdout and stderr
/// moved aside (to descriptors from 10, as bash keeps them) for the call.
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

/// `( exec {lockfd}>&-; ... ) >/dev/null 2>&1 &`: f in a process of its
/// own that this one doesn't wait for, without the session's lock, its
/// output nowhere, its input /dev/null and SIGINT and SIGQUIT ignored (a
/// background job of a shell without job control).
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

/// A function's status under errexit: a failure ends the run with it.
fn errexit(st: i32) {
    common::errexit(st)
}

// ---------------------------------------------------------------------------
// Paths (sessions.sh, sandbox.sh, alerts.sh)
// ---------------------------------------------------------------------------

/// AGENT_SESSIONS: every session's record, lock and turn mark
fn agent_sessions() -> B {
    let st = env_b("XDG_STATE_HOME");
    let st = if st.is_empty() { cat(&[&env_b("HOME"), b"/.local/state"]) } else { st };
    env_or_b("PULSAR_AGENT_SESSIONS", &cat(&[&st, b"/pulsar/agents"]))
}

/// SANDBOX_HOMES: the sandbox's homes, one per agent
fn sandbox_homes() -> B {
    let d = env_b("XDG_DATA_HOME");
    let d = if d.is_empty() { cat(&[&env_b("HOME"), b"/.local/share"]) } else { d };
    env_or_b("PULSAR_SANDBOX_HOMES", &cat(&[&d, b"/pulsar/sandbox"]))
}

/// AGENT_CONF: agent.conf (messages, delivery, announce)
fn agent_conf() -> B {
    let d = env_b("XDG_CONFIG_HOME");
    let d = if d.is_empty() { cat(&[&env_b("HOME"), b"/.config"]) } else { d };
    env_or_b("PULSAR_AGENT_CONF", &cat(&[&d, b"/pulsar/agent.conf"]))
}

/// AGENTS_APP: Open in a notification goes to the session there
fn agents_app() -> B {
    env_or_b("PULSAR_AGENTS_APP", b"/usr/libexec/pulsar/pulsar-agents")
}

// ---------------------------------------------------------------------------
// Sessions: their records and their tmux server (sessions.sh)
// ---------------------------------------------------------------------------

/// session_get <session> <key>: one key of its record, as
/// `while IFS='=' read -r k v` reads it.
fn session_get(s: &[u8], key: &str) -> Option<B> {
    let f = cat(&[&agent_sessions(), b"/", s, b".session"]);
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
        // read's last name takes the rest of the line, less a trailing "="
        // when what's left is one field ("b=" is b, "d==" stays)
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

/// `$(session_get <s> <key> || true)`
fn session_val(s: &[u8], key: &str) -> B {
    session_get(s, key).unwrap_or_default()
}

/// hook_id <session>: the id a Claude session's hooks were started with,
/// which names its alert and mail files: its id, unless Claude carried on
/// in another transcript since, when the id it had.
fn hook_id(s: &[u8]) -> Option<B> {
    session_get(s, "hook_id").or_else(|| session_get(s, "id"))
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
    cat(&[b"=", s, b":"])
}

/// `atmux <args> 2>/dev/null`: its status
fn atmux_quiet(args: &[&OsStr]) -> i32 {
    run::status_quiet(&mut atmux(args))
}

/// `$(atmux <args> 2>/dev/null)`: its status and output
fn atmux_out(args: &[&OsStr]) -> (i32, B) {
    let (st, o) = run::capture(&mut atmux(args), None, true);
    (st, subst_b(&o))
}

/// `atmux has-session -t "=<s>" 2>/dev/null`
fn atmux_running(s: &[u8]) -> bool {
    atmux_quiet(&[o("has-session"), o("-t"), os(&cat(&[b"=", s]))]) == 0
}

/// Whether someone is looking at a session: a client on it (or on a view
/// of it), in a focused terminal.
fn atmux_watched(s: &[u8]) -> bool {
    let mut n = OsString::from("n=");
    n.push(os(s));
    let (st, _) = run::pipeline(
        vec![
            Stage {
                cmd: atmux(&[
                    o("list-clients"),
                    o("-F"),
                    o("#{?session_grouped,#{session_group},#{session_name}}\t#{client_flags}"),
                ]),
                quiet: true,
            },
            Stage {
                cmd: {
                    let mut c = Command::new("awk");
                    c.args([o("-F\\t"), o("-v"), &n, o(WATCHED_AWK)]);
                    c
                },
                quiet: false,
            },
        ],
        Input::Inherit,
        Output::Inherit,
    );
    st == 0
}

/// screen_key <session>: its size, and a hash of what's on it
fn screen_key(s: &[u8]) -> Option<B> {
    let t = win(s);
    let (st, size) = atmux_out(&[o("display"), o("-p"), o("-t"), os(&t), o("#{pane_width}x#{pane_height}")]);
    if st != 0 || size.is_empty() {
        return None;
    }
    let (_, h) = run::pipeline(
        vec![
            Stage { cmd: atmux(&[o("capture-pane"), o("-p"), o("-t"), os(&t)]), quiet: true },
            Stage::new("md5sum", &[]),
            Stage::new("cut", &["-c1-16"]),
        ],
        Input::Inherit,
        Output::Capture,
    );
    Some(cat(&[&size, b":", &subst_b(&h)]))
}

// ---------------------------------------------------------------------------
// The rest of what notify reads
// ---------------------------------------------------------------------------

/// Tabs at the start gone, as read's IFS of whitespace drops them.
fn trim_tabs(mut x: &[u8]) -> &[u8] {
    while x.first() == Some(&b'\t') {
        x = &x[1..];
    }
    x
}

/// agent_row <name>: what the agent is called (A_DESC), for a known one.
fn agent_desc(agent: &[u8]) -> Option<B> {
    let mut n = OsString::from("n=");
    n.push(os(agent));
    let (r, h) = feed(format!("{AGENTS_TABLE}\n{AGENTS_RETIRED}\n").into_bytes());
    let mut c = Command::new("awk");
    c.args([o("-F\\t"), o("-v"), &n, o("$1 == n")]).stdin(Stdio::from(r));
    let (_, line) = run::capture(&mut c, None, false);
    drop(c);
    let _ = h.join();
    let line = subst_b(&line);
    if line.is_empty() {
        return None;
    }
    // IFS=$'\t' read -r A_NAME A_BIN A_METHOD A_PKG A_PROMPT A_DESC: the
    // first line, split at tabs (runs of them one, at either end none),
    // the last name taking what's left
    let mut l: &[u8] = line.split(|&b| b == b'\n').next().unwrap_or(&[]);
    for _ in 0..5 {
        l = trim_tabs(l);
        match l.iter().position(|&b| b == b'\t') {
            Some(i) => l = &l[i..],
            None => l = &[],
        }
    }
    let mut d = trim_tabs(l);
    while d.last() == Some(&b'\t') {
        d = &d[..d.len() - 1];
    }
    Some(d.to_vec())
}

/// The bash CLI's parts, where it finds them: beside it (a checkout), else
/// the image's.
fn pulsar_lib() -> OsString {
    let sh = crate::front::bash_cli();
    if let Ok(real) = std::fs::canonicalize(&sh) {
        if let Some(d) = real.parent() {
            let l = d.join("lib");
            if l.is_dir() {
                return l.into_os_string();
            }
        }
    }
    "/usr/lib/pulsar/cli".into()
}

/// `python3 -I "${PULSAR_LIB}/safe_fs.py" <args>`, after `timeout <t>`
/// when there is one
fn safe_fs(timeout: Option<&str>, args: &[&OsStr]) -> Command {
    let mut lib = pulsar_lib();
    lib.push("/safe_fs.py");
    let mut c;
    match timeout {
        Some(t) => {
            c = Command::new("timeout");
            c.args([t, "python3"]);
        }
        None => c = Command::new("python3"),
    }
    c.arg("-I").arg(lib).args(args);
    c
}

/// file_text <file> <max>: a regular file's contents, read for at most 2 s;
/// None for a link, a FIFO or a device (opened once and checked as opened).
fn file_text(f: &[u8], max: &str) -> Option<B> {
    let mut c = safe_fs(Some("2"), &[o("cat"), o("--max"), o(max), o("--"), os(f)]);
    let (st, out) = run::capture(&mut c, None, true);
    let t = subst_warn(&out);
    if st != 0 {
        return None;
    }
    Some(t)
}

/// `$(jq -r <prog> <<<"$js" 2>/dev/null)`: its status and output
fn jq_here(prog: &str, js: &[u8]) -> (i32, B) {
    let mut c = Command::new("jq");
    c.args(["-r", prog]);
    let (st, out) = here(c, js, true);
    (st, subst_b(&out))
}

/// agy_start_hook <session>: whether this agy session clears its own
/// "waiting" when a turn starts (agy_turn_hook's PreInvocation): not in a
/// sandbox, and started after a hooks.json with it was written (agy reads
/// the file when it starts). One started before keeps the screen check.
fn agy_start_hook(s: &[u8]) -> bool {
    let f = cat(&[&env_b("HOME"), b"/.gemini/config/hooks.json"]);
    if session_val(s, "sandbox") == b"on" {
        return false;
    }
    if !(is_file(&f) && common::have("jq")) {
        return false;
    }
    let mut c = Command::new("jq");
    c.args([o("-e"), o(".pulsar.PreInvocation[0].command // empty | strings"), os(&f)]);
    if run::status_quiet(common::silent(&mut c)) != 0 {
        return false;
    }
    let (st, made) = atmux_out(&[o("display"), o("-p"), o("-t"), os(&win(s)), o("#{session_created}")]);
    if st != 0 {
        return false;
    }
    if made.is_empty() {
        return false;
    }
    let (_, m) = run::subst(Command::new("stat").args([o("-c"), o("%Y"), os(&f)]), None, false);
    test_le(&m, &lossy(&made))
}

// ---------------------------------------------------------------------------
// agent notify
// ---------------------------------------------------------------------------

/// agent notify <session>: tmux's alert-bell hook runs this, on the host.
pub fn agent_notify(args: &[String]) -> ! {
    let tname = args.first().map(String::as_str).unwrap_or("");
    if tname.is_empty() || !tname.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        die(USAGE);
    }
    let t = tname.as_bytes();
    if !common::have("tmux") || !atmux_running(t) {
        common::exit(0);
    }
    let sessions = agent_sessions();
    // the record's time is when it was last active (agent sessions --json)
    errexit(run::status(Command::new("touch").arg("-c").arg(os(&cat(&[&sessions, b"/", t, b".session"])))));
    // one thing at a time on the session's queue: sends run alongside this
    // (the folder may not exist yet when the record was made by hand)
    errexit(mkdir_p(&sessions));
    let lock = cat(&[&sessions, b"/", t, b".lock"]);
    let lockfd = match open_fd(&lock) {
        Ok(fd) => fd,
        Err(e) => {
            common::flush();
            eprintln!("pulsar: {}: {}", lossy(&lock), common::strerror(&e));
            common::exit(1)
        }
    };
    if flock(lockfd) != 0 {
        common::exit(0);
    }
    // A Stop hook (or Claude's waiter) took its mail and keeps it going: what
    // went is read, and it isn't waiting for anyone. Under Human-Driven
    // there's no mail for them to take, and none is left lying.
    if mail::delivery_mode() == "automatic" {
        if mail::agent_mail_taken(t) {
            common::exit(0);
        }
    } else {
        mail::mail_clear(t);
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
    if agent == b"claude" && !id.is_empty() && common::have("jq") {
        // where this session's own hook writes: your home, or (sandboxed) the
        // sandbox's, which every sandboxed session shares and can write, so
        // it's never read for a session that isn't sandboxed
        let c = if session_val(t, "sandbox") == b"on" {
            cat(&[&sandbox_homes(), b"/claude/", ALERTS_REL, b"/", &id, b".json"])
        } else {
            cat(&[&env_b("HOME"), b"/", ALERTS_REL, b"/", &id, b".json"])
        };
        let f = if !is_file(&c) || is_link(&c) { B::new() } else { c };
        // read once: the file can change (or vanish, or turn into a FIFO)
        // between reads
        let mt = mtime(&f);
        let js = if !f.is_empty() && now() - mt <= 30 { file_text(&f, "65536") } else { None };
        if let Some(js) = js {
            let (st, e) = jq_here(".hook_event_name // empty", &js);
            event = if st == 0 { e } else { B::new() };
            if event == b"UserPromptSubmit" || event == b"PostToolUse" {
                // a turn started (or went on after a permission answer)
                atmux_quiet(&[o("set-option"), o("-u"), o("-t"), os(&win(t)), o("@pulsar-alert")]);
                common::exit(0);
            }
            // still at its prompt, a while after its turn: Stop said so.
            // Automatic delivery types in what waits, unless you're looking
            // at it (and may be typing).
            if jq_here(".notification_type // empty", &js).1 == b"idle_prompt" {
                if !watched {
                    quietly(|| mail::agent_deliver(t));
                }
                common::exit(0);
            }
            let (st, m) = jq_here(".message // empty", &js);
            msg = if st == 0 { m } else { B::new() };
        }
    }
    // agy's and Codex's bell is Pulsar's own turn-end hook (agy_turn_hook,
    // codex_turn_notify): the agent is waiting
    if event.is_empty() && matches!(agent.as_slice(), b"agy" | b"codex" | b"opencode") {
        let mark = cat(&[&sessions, b"/", t, b".turn"]);
        let mmt = mtime(&mark);
        if is_file(&mark) && !is_link(&mark) && now() - mmt <= 30 {
            event = b"Waiting".to_vec();
            turned = true;
            errexit(rm_f(&[&mark]));
        } else if session_val(t, "sandbox") == b"on" {
            // can't be told apart from inside a sandbox; it takes no messages
            event = b"Waiting".to_vec();
        }
    }
    // a turn's real end (Claude's Stop, or Pulsar's own turn-end mark; not
    // a sandbox's bare bell): the files as it left them, for agent diff
    // --last-turn. In the background: a big checkout takes git a moment.
    if event == b"Stop" {
        turned = true;
    }
    if turned {
        background(lockfd, || turn::undo_snapshot_turn(t));
    }
    // Automatic delivery: what waits goes in at a turn's end, with the agent
    // at its own prompt and nobody looking (agent_deliver checks the rest).
    // Never on a Notification (a permission question) or a bare bell.
    if !watched && mail::at_prompt(&event) && quietly(|| mail::agent_deliver(t)) {
        common::exit(0);
    }
    // named as the sidebar names it: its title, if it has one
    let label = session_val(t, "title");
    let label = if label.is_empty() { t.to_vec() } else { label };
    let mut who = b"The agent".to_vec();
    if !agent.is_empty() {
        if let Some(d) = agent_desc(&agent) {
            // ${A_DESC%% (*}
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
        b"Stop" => cat(&[&label, b": ", &who, b" is done"]),
        b"Notification" => {
            body = msg.clone();
            cat(&[&label, b": ", &who, b" needs you"])
        }
        b"Waiting" => cat(&[&label, b": ", &who, b" is waiting for you"]),
        _ => cat(&[&label, b": ", &who, b" wants your attention"]),
    };
    if !dir.is_empty() {
        if !body.is_empty() {
            body.push(b'\n');
        }
        body.extend_from_slice(&cat(&[b"In ", &tilde(&dir)]));
    }
    let bell: &[u8] = if event.is_empty() { b"bell" } else { &event };
    atmux_quiet(&[o("set-option"), o("-t"), os(&win(t)), o("@pulsar-alert"), os(bell)]);
    // Codex says nothing when a turn starts (nor agy in a sandbox, which has
    // no tmux for its PreInvocation hook), so their "waiting" holds while the
    // screen stays the one the turn ended on (alert_now): taken a second on,
    // once the agent has drawn it, and without the session's lock. agy
    // outside one clears it itself (agy_turn_hook): until then it waits.
    if event == b"Waiting" && (agent != b"agy" || !agy_start_hook(t)) {
        background(lockfd, || {
            errexit(run::status(Command::new("sleep").arg("1")));
            let (_, a) = atmux_out(&[o("show-options"), o("-v"), o("-t"), os(&win(t)), o("@pulsar-alert")]);
            if a != b"Waiting" {
                common::exit(0);
            }
            if let Some(k) = screen_key(t) {
                errexit(run::status(&mut atmux(&[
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
    if watched {
        common::exit(0);
    }

    if !common::have("notify-send") {
        common::exit(0);
    }
    if env_b("XDG_RUNTIME_DIR").is_empty() {
        let (_, uid) = run::subst(Command::new("id").arg("-u"), None, false);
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
    let idf = cat(&[&env_b("XDG_RUNTIME_DIR"), b"/pulsar-agent-", t, b".notification"]);
    let (st, me) = run::capture(Command::new("realpath").arg(crate::front::self_path()), None, false);
    errexit(st);
    let me = subst_b(&me);
    let app_path = agents_app();
    let app = if access(&app_path, libc::X_OK) { app_path } else { B::new() };
    // the agents app can take it: installed, or running from anywhere (a
    // copy started by hand answers on the session bus as well). Then Open
    // goes there, and the notification offers a terminal as well.
    let reach = if !app.is_empty() {
        true
    } else if common::have("gdbus") {
        let (st, _) = run::pipeline(
            vec![
                Stage::new(
                    "gdbus",
                    &[
                        "call",
                        "--session",
                        "--dest",
                        "org.freedesktop.DBus",
                        "--object-path",
                        "/org/freedesktop/DBus",
                        "--method",
                        "org.freedesktop.DBus.NameHasOwner",
                        "digital.arclight.Pulsar.Agents",
                    ],
                )
                .quiet(),
                Stage::new("grep", &["-q", "true"]),
            ],
            Input::Inherit,
            Output::Inherit,
        );
        st == 0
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
