//! pulsar-mcp -- this machine's facts as MCP tools, for any agent that speaks MCP.
//!
//! `pulsar mcp` runs this: an MCP server over stdio (JSON-RPC 2.0, one
//! message per line). Every tool is a thin call to the pulsar CLI's own
//! --json output, so an agent gets the same answers a person gets, as data,
//! instead of parsing text or guessing.
//!
//! It also lets an agent see the user's other agent sessions, read one,
//! send one a message, and run a long command as a job (pulsar agent read,
//! send, job): each write is a tool the agent's own permission prompt asks
//! about.
//!
//! What it does NOT offer, on purpose: anything that needs root. update,
//! rollback, checkpoint, guard and pin stay commands the user runs. An agent
//! that could call them could undo the checks meant to hold it. The one
//! thing it changes is the desktop theme, which is the user's own, applied
//! through the same engine as `pulsar theme set`, and taken back by `pulsar
//! theme revert`.
//!
//! JSON is serde_json's, and errors are said in std's words.

pub mod session;

use serde_json::{json, Map, Value};
use session::session_name;
use std::ffi::OsString;
use std::io::{BufRead, Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The tools: name, description, inputSchema and whether it only reads.
const TOOLS: &str = include_str!("tools.json");

/// How long the CLI gets for one tool call.
const TIMEOUT: Duration = Duration::from_secs(300);

/// An error reply: its JSON-RPC code and message.
enum RpcError {
    NotFound(String),
    BadParams(String),
}

/// A tool's answer: its text, and whether it is an error.
type Answer = (String, bool);

fn refuse(text: &str) -> Answer {
    (text.to_string(), true)
}

fn lower_digit(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

/// [a-z0-9][a-z0-9-]*
fn machine_name(v: &str) -> bool {
    v.starts_with(lower_digit) && v.chars().all(|c| lower_digit(c) || c == '-')
}

/// [a-z][a-z0-9-]*
fn agent_name(v: &str) -> bool {
    v.starts_with(|c: char| c.is_ascii_lowercase()) && v.chars().all(|c| lower_digit(c) || c == '-')
}

/// [A-Za-z0-9_-]+@[a-z0-9][a-z0-9-]*: a session on another machine
fn remote_session(v: &str) -> bool {
    let Some((local, machine)) = v.split_once('@') else { return false };
    !local.is_empty() && local.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && machine_name(machine)
}

/// m[0-9]+-[0-9a-f]+: a message id
fn message_id(v: &str) -> bool {
    let Some((n, hex)) = v.strip_prefix('m').and_then(|r| r.split_once('-')) else { return false };
    !n.is_empty()
        && n.chars().all(|c| c.is_ascii_digit())
        && !hex.is_empty()
        && hex.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// The CLI run with `args`: its stdout, or its stderr when that is empty,
/// trimmed; an error when its exit status isn't one of `ok_codes`, when it
/// can't start, or when it is still running after `timeout` (it is killed).
pub fn run(cli: &OsString, args: &[String], ok_codes: &[i32], env: Option<(&str, &str)>, timeout: Duration) -> Answer {
    let mut cmd = Command::new(cli);
    cmd.args(args).env("NO_COLOR", "1").stdin(Stdio::inherit()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some((k, v)) = env {
        cmd.env(k, v);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (format!("could not run pulsar: {}: {e}", cli.to_string_lossy()), true),
    };
    let mut pipes = [
        std::fs::File::from(std::os::fd::OwnedFd::from(child.stdout.take().unwrap())),
        std::fs::File::from(std::os::fd::OwnedFd::from(child.stderr.take().unwrap())),
    ];
    let deadline = Instant::now() + timeout;
    let mut out = [Vec::new(), Vec::new()];
    let mut open = [true, true];
    // both pipes read as they fill, so a CLI that writes a lot to one never
    // blocks, and something it left running that holds a pipe can't hold this
    while open.contains(&true) && Instant::now() < deadline {
        let mut fds: Vec<libc::pollfd> =
            (0..2).filter(|&i| open[i]).map(|i| libc::pollfd { fd: pipes[i].as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
        let ms = deadline.saturating_duration_since(Instant::now()).as_millis().clamp(1, 1000) as i32;
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) } <= 0 {
            continue;
        }
        for p in fds.iter().filter(|p| p.revents != 0) {
            let i = if p.fd == pipes[0].as_raw_fd() { 0 } else { 1 };
            let mut buf = [0u8; 32768];
            match pipes[i].read(&mut buf) {
                Ok(0) | Err(_) => open[i] = false,
                Ok(n) => out[i].extend_from_slice(&buf[..n]),
            }
        }
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => break None,
        }
    };
    drop(pipes);
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return (format!("could not run pulsar: no answer after {} seconds", timeout.as_secs()), true);
    };
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    let stdout = text(&out[0]);
    let answer = if stdout.is_empty() { text(&out[1]) } else { stdout };
    (answer, !status.code().is_some_and(|c| ok_codes.contains(&c)))
}

/// Server state: the CLI, the guide, the release, and who it serves once known.
pub struct Server {
    cli: OsString,
    guide: OsString,
    version: String,
    tools: Vec<Value>,
    me: Option<String>,
    rec: Option<String>,
}

fn strs(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// A string argument, or "" when it is missing or isn't one.
fn text<'a>(a: &'a Map<String, Value>, key: &str) -> &'a str {
    a.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `command`: a non-empty list of strings, or None.
fn command(a: &Map<String, Value>) -> Option<Vec<String>> {
    let c = a.get("command")?.as_array()?;
    let words: Option<Vec<String>> = c.iter().map(|v| v.as_str().map(str::to_string)).collect();
    words.filter(|w| !w.is_empty())
}

/// `lines`: a whole number, or `default` when it isn't given.
fn lines(a: &Map<String, Value>, default: u64) -> Option<String> {
    match a.get("lines") {
        None | Some(Value::Null) => Some(default.to_string()),
        Some(v) => v.as_u64().map(|n| n.to_string()),
    }
}

impl Server {
    fn run(&self, args: Vec<String>, ok_codes: &[i32]) -> Answer {
        run(&self.cli, &args, ok_codes, None, TIMEOUT)
    }

    /// The agent session this server's agent runs in, or None.
    fn whoami(&mut self) -> Option<String> {
        if self.me.is_some() {
            return self.me.clone();
        }
        let named = |(text, err): &Answer| (!err).then(|| session_name(text)).flatten().map(str::to_string);
        let mut me = named(&self.run(strs(&["agent", "whoami"]), &[0]));
        if me.is_none() {
            let rec = session::caller_record()?;
            me = named(&run(&self.cli, &strs(&["agent", "whoami"]), &[0], Some(("PULSAR_SESSION_RECORD", &rec)), TIMEOUT));
            if me.is_some() {
                self.rec = Some(rec);
            }
        }
        self.me = me;
        self.me.clone()
    }

    /// The answer of a tool that acts as the calling session, when whoami()
    /// can't tell which that is.
    fn no_session(what: &str) -> Answer {
        (
            format!(
                "{what}: this server couldn't tell which agent session it serves. Agents started \
                 with pulsar agent run --tmux, or from the Agents app, are in one; if this agent \
                 was, its session's name didn't reach the server, which is a Pulsar bug"
            ),
            true,
        )
    }

    fn call(&mut self, name: &str, a: &Map<String, Value>) -> Answer {
        let notify = a.get("notify_me").and_then(Value::as_bool).unwrap_or(true);
        match name {
            "doctor" => {
                let mut args = strs(&["--json", "doctor"]);
                if !text(a, "check").is_empty() {
                    args.push(text(a, "check").to_string());
                }
                self.run(args, &[0, 1])
            }
            "status" => self.run(strs(&["--json", "status"]), &[0]),
            "manifest" => self.run(strs(&["--json", "manifest"]), &[0]),
            "report" => {
                let mut args = strs(&["report"]);
                if !text(a, "crash").is_empty() {
                    args.extend(strs(&["--crash", text(a, "crash")]));
                }
                match a.get("lines") {
                    None | Some(Value::Null) => {}
                    Some(_) => match lines(a, 0) {
                        Some(n) => args.extend(["--lines".to_string(), n]),
                        None => return refuse("lines is a whole number"),
                    },
                }
                self.run(args, &[0])
            }
            "crashes" => self.run(strs(&["--json", "doctor", "crashes"]), &[0, 1]),
            "update_check" => self.run(strs(&["--json", "update", "--check"]), &[0, 10]),
            "agent_status" => {
                let mut parts = Map::new();
                for (key, args) in [("agent", &["--json", "agent"][..]), ("guard", &["--json", "agent", "guard"][..]), ("pin", &["--json", "pin"][..])] {
                    let (text, err) = self.run(strs(args), &[0]);
                    let part = match serde_json::from_str::<Value>(&text) {
                        Ok(v) if !err => v,
                        _ => json!({"error": text}),
                    };
                    parts.insert(key.to_string(), part);
                }
                (Value::Object(parts).to_string(), false)
            }
            "sessions" => {
                let (text, err) = self.run(strs(&["--json", "agent", "sessions"]), &[0]);
                let rows = match serde_json::from_str::<Vec<Map<String, Value>>>(&text) {
                    Ok(rows) if !err => rows,
                    _ => return (text, true),
                };
                let keep = ["name", "agent", "title", "state", "waiting_for", "dir", "project", "worktree_of", "sandbox", "archived"];
                let archived = |r: &Map<String, Value>| !matches!(r.get("archived"), None | Some(Value::Null) | Some(Value::Bool(false)));
                let sessions: Vec<Value> = rows
                    .iter()
                    .filter(|r| !archived(r))
                    .map(|r| Value::Object(keep.iter().map(|k| (k.to_string(), r.get(*k).cloned().unwrap_or(Value::Null))).collect()))
                    .collect();
                (json!({"you": self.whoami(), "sessions": sessions}).to_string(), false)
            }
            "session_read" => {
                let Some(n) = session_name(text(a, "name")) else {
                    return refuse("session_read needs a session's name (see sessions)");
                };
                let Some(l) = lines(a, 80) else { return refuse("lines is a whole number") };
                self.run(strs(&["--json", "agent", "read", n, "--lines", &l]), &[0])
            }
            "session_message" => {
                let raw = text(a, "name");
                // <session>@<machine>: a session on another of the user's machines
                let n = if remote_session(raw) { Some(raw) } else { session_name(raw) };
                let body = text(a, "text");
                let Some(n) = n.filter(|_| !body.trim().is_empty()) else {
                    return refuse("session_message needs a session's name and some text");
                };
                let Some(me) = self.whoami() else {
                    // every message says which session sent it; one that can't is refused
                    return Self::no_session("not sent, since every message names the session it's from");
                };
                let re = text(a, "reply_to");
                if !re.is_empty() && !message_id(re) {
                    return refuse("reply_to is a message id from inbox");
                }
                let mut args = strs(&["agent", "send", n, "--from", &me]);
                if !re.is_empty() {
                    args.extend(strs(&["--reply-to", re]));
                }
                args.extend(strs(&["--", body]));
                self.run(args, &[0])
            }
            "inbox" => {
                let Some(me) = self.whoami() else { return Self::no_session("no inbox to read") };
                let mut args = strs(&["--json", "agent", "inbox", &me]);
                if a.get("unread").and_then(Value::as_bool) == Some(true) {
                    args.push("--unread".into());
                }
                self.run(args, &[0])
            }
            "job_start" => {
                let Some(cmd) = command(a) else { return refuse("job_start needs command: a list of strings") };
                let mut args = strs(&["job", "run"]);
                for (key, flag) in [("name", "--name"), ("dir", "--dir")] {
                    if !text(a, key).is_empty() {
                        args.extend(strs(&[flag, text(a, key)]));
                    }
                }
                if let Some(me) = self.whoami().filter(|_| notify) {
                    args.extend(strs(&["--notify", &me]));
                }
                args.push("--".into());
                args.extend(cmd);
                self.run(args, &[0])
            }
            "machines" => self.run(strs(&["--json", "machine", "check"]), &[0]),
            "machine_job" | "machine_run" | "machine_fetch" => {
                let m = text(a, "machine");
                if !machine_name(m) {
                    return (format!("{name} needs a machine's name (see machines)"), true);
                }
                let d = text(a, "dir");
                if d.starts_with('-') {
                    return refuse("dir is a folder");
                }
                let opt_dir = if d.is_empty() { vec![] } else { strs(&["--dir", d]) };
                let opt_name = match a.get("name") {
                    None | Some(Value::Null) => vec![],
                    Some(v) => match v.as_str().and_then(session_name) {
                        Some(n) => strs(&["--name", n]),
                        None => return refuse("name is letters, digits, - and _"),
                    },
                };
                if name == "machine_job" {
                    let Some(cmd) = command(a) else { return refuse("machine_job needs command: a list of strings") };
                    let mut args = strs(&["machine", "job", m]);
                    args.extend(opt_name);
                    args.extend(opt_dir);
                    if let Some(me) = self.whoami().filter(|_| notify) {
                        args.extend(strs(&["--notify", &me]));
                    }
                    args.push("--".into());
                    args.extend(cmd);
                    return self.run(args, &[0]);
                }
                if name == "machine_run" {
                    let (agent, prompt) = (text(a, "agent"), text(a, "prompt"));
                    if !agent_name(agent) || prompt.trim().is_empty() {
                        return refuse("machine_run needs an agent's name and a prompt");
                    }
                    // an agent asked, so the prompt is staged there whatever this
                    // server knows of its session, and the sandbox is only ever
                    // asked for, never turned off
                    self.whoami();
                    let mut args = strs(&["machine", "run", m, agent]);
                    args.extend(opt_name);
                    args.extend(opt_dir);
                    if a.get("sandbox") == Some(&Value::Bool(true)) {
                        args.push("--sandbox".into());
                    }
                    args.extend(strs(&["--stage", "--prompt", prompt]));
                    let rec = self.rec.clone().filter(|r| !r.is_empty());
                    return run(&self.cli, &args, &[0], rec.as_deref().map(|r| ("PULSAR_SESSION_RECORD", r)), TIMEOUT);
                }
                let Some(sess) = session_name(text(a, "session")) else {
                    return refuse("machine_fetch needs a session's name (see sessions)");
                };
                let mut args = strs(&["machine", "fetch", m, sess]);
                args.extend(opt_dir);
                self.run(args, &[0])
            }
            "jobs" => self.run(strs(&["--json", "job", "list"]), &[0]),
            "job_log" => {
                let Some(n) = session_name(text(a, "name")) else { return refuse("job_log needs a job's name (see jobs)") };
                let Some(l) = lines(a, 50) else { return refuse("lines is a whole number") };
                self.run(strs(&["job", "log", n, "--lines", &l]), &[0])
            }
            "job_stop" => {
                let Some(n) = session_name(text(a, "name")) else { return refuse("job_stop needs a job's name (see jobs)") };
                self.run(strs(&["job", "stop", n]), &[0])
            }
            "theme_list" => self.run(strs(&["theme", "list"]), &[0]),
            "theme_current" => self.run(strs(&["theme", "current"]), &[0]),
            "theme_set" => {
                let theme = text(a, "theme");
                if theme.is_empty() || theme.starts_with('-') {
                    return refuse("theme_set needs a theme slug (see theme_list)");
                }
                let mut args = strs(&["theme", "set", theme, "--no-restart"]);
                if matches!(text(a, "variant"), "dark" | "light") {
                    args.extend(strs(&["--variant", text(a, "variant")]));
                }
                self.run(args, &[0])
            }
            _ => (format!("unknown tool: {name}"), true),
        }
    }

    fn tool_list(&self) -> Vec<Value> {
        self.tools
            .iter()
            .map(|t| {
                let ro = t["readOnly"] == Value::Bool(true);
                json!({
                    "name": t["name"],
                    "description": t["description"],
                    "inputSchema": t["inputSchema"],
                    "annotations": {"readOnlyHint": ro, "destructiveHint": false, "idempotentHint": ro, "openWorldHint": false},
                })
            })
            .collect()
    }

    /// One message's answer: None for a notification.
    fn handle(&mut self, msg: &Map<String, Value>) -> Result<Option<Value>, RpcError> {
        let empty = Map::new();
        let params = match msg.get("params") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(o)) => o,
            Some(_) => return Err(RpcError::BadParams("params must be an object".into())),
        };
        if matches!(msg.get("id"), None | Some(Value::Null)) {
            return Ok(None); // a notification (initialized, cancelled): nothing to say
        }
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        Ok(Some(match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
                let version = if PROTOCOLS.contains(&asked) { asked } else { PROTOCOLS[0] };
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}, "resources": {}},
                    "serverInfo": {"name": "pulsar", "version": self.version},
                    "instructions": "Facts about this Pulsar machine (image-based Fedora Silverblue). Read the guide \
                                     resource first. Nothing here needs or grants root.",
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({"tools": self.tool_list()}),
            "tools/call" => {
                let args = match params.get("arguments") {
                    None | Some(Value::Null) => Some(&empty),
                    Some(Value::Object(o)) => Some(o),
                    Some(_) => None,
                };
                let (Some(name), Some(args)) = (params.get("name").and_then(Value::as_str), args) else {
                    return Err(RpcError::BadParams("tools/call takes a name and an arguments object".into()));
                };
                let (text, err) = self.call(name, args);
                json!({"content": [{"type": "text", "text": text}], "isError": err})
            }
            "resources/list" => json!({"resources": [{
                "uri": "pulsar://guide",
                "name": "AGENTS.md",
                "description": "How this machine works, and what to ask the user before touching",
                "mimeType": "text/markdown",
            }]}),
            "resources/read" => {
                let uri = params.get("uri").cloned().unwrap_or(Value::Null);
                if uri != "pulsar://guide" {
                    return Err(RpcError::BadParams(format!("no resource {uri}")));
                }
                let text = std::fs::read_to_string(&self.guide)
                    .map_err(|e| RpcError::BadParams(format!("no guide in this image: {}: {e}", self.guide.to_string_lossy())))?;
                json!({"contents": [{"uri": "pulsar://guide", "mimeType": "text/markdown", "text": text}]})
            }
            other => return Err(RpcError::NotFound(other.to_string())),
        }))
    }
}

/// The release the image carries, or "dev" (a checkout has none installed).
fn release() -> String {
    let path = std::env::var_os("PULSAR_RELEASE_FILE").unwrap_or_else(|| "/usr/share/pulsar/release".into());
    let text = std::fs::read_to_string(path).unwrap_or_default();
    if text.trim().is_empty() { "dev".into() } else { text.trim().to_string() }
}

/// The reply for one line of input, or None for none.
fn reply_to(server: &mut Server, line: &str) -> Option<Value> {
    let error = |id: Value, code: i64, message: String| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}});
    let msg = match serde_json::from_str::<Value>(line) {
        Ok(Value::Object(o)) => o,
        // a batch or a bare value: answered, never a crash that takes
        // every tool away for the rest of the session
        Ok(_) => return Some(error(Value::Null, -32600, "invalid request: one JSON object per line".into())),
        Err(_) => return Some(error(Value::Null, -32700, "parse error".into())),
    };
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    Some(match server.handle(&msg) {
        Ok(None) => return None,
        Ok(Some(result)) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(RpcError::NotFound(m)) => error(id, -32601, format!("method not found: {m}")),
        Err(RpcError::BadParams(m)) => error(id, -32602, m),
    })
}

/// The server: a reply line for each line of JSON-RPC on stdin, until it ends.
pub fn main() -> std::process::ExitCode {
    use std::io::IsTerminal;
    let cli = std::env::var_os("PULSAR_CLI").unwrap_or_else(|| "/usr/bin/pulsar".into());
    let guide = std::env::var_os("PULSAR_AGENTS_MD").unwrap_or_else(|| "/usr/share/pulsar/AGENTS.md".into());
    let tools: Vec<Value> = serde_json::from_str(TOOLS).expect("tools.json is a list");
    let mut server = Server { cli, guide, version: release(), tools, me: None, rec: None };
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        // a person ran it: say what it is waiting for (stderr, never the protocol stream)
        eprintln!(
            "pulsar mcp: an MCP server waiting for JSON-RPC on stdin. Agents start it \
             automatically (`pulsar agent add` registers it). Press Ctrl-D or Ctrl-C to quit."
        );
    }
    let mut input = stdin.lock();
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match input.read_until(b'\n', &mut raw) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("pulsar mcp: stdin: {e}");
                return std::process::ExitCode::FAILURE;
            }
        }
        let line = String::from_utf8_lossy(&raw);
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = reply_to(&mut server, line.trim()) {
            let mut out = std::io::stdout().lock();
            if let Err(e) = writeln!(out, "{reply}").and_then(|_| out.flush()) {
                eprintln!("pulsar mcp: stdout: {e}");
                return std::process::ExitCode::FAILURE;
            }
        }
    }
    std::process::ExitCode::SUCCESS
}
