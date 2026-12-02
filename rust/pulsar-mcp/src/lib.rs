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
//! What a client reads is byte for byte what the Python original wrote, so
//! the JSON, the coercions of odd argument values and the error texts are
//! Python's own (json.rs, pystr.rs, run.rs).
//! (Port of scripts/pulsar-mcp; same tools, same protocol, same replies.)

pub mod json;
pub mod pystr;
pub mod run;
pub mod session;
pub mod unicode;

use json::{or, py_int, py_str, s, truthy, Obj, ParseError, Value};
use pystr::PyStr;
use session::session_name;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::FromRawFd;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The tools, as the original's TOOLS list: name, description, inputSchema
/// and whether it only reads.
const TOOLS: &str = include_str!("tools.json");

/// An error reply: its JSON-RPC code and message.
enum RpcError {
    /// NotImplementedError: an unknown method
    NotFound(PyStr),
    /// LookupError: bad params
    Lookup(PyStr),
    /// any other exception: "internal error: ..."
    Internal(PyStr),
}

impl From<PyStr> for RpcError {
    fn from(e: PyStr) -> RpcError {
        RpcError::Internal(e)
    }
}

type Answer = Result<(PyStr, bool), PyStr>;

fn answer(text: &str, err: bool) -> Answer {
    Ok((PyStr::from(text), err))
}

fn strs(args: &[&str]) -> Vec<Value> {
    args.iter().map(|a| s(a)).collect()
}

fn fullmatch(v: &PyStr, first: impl Fn(u32) -> bool, rest: impl Fn(u32) -> bool) -> bool {
    !v.is_empty() && first(v.0[0]) && v.0[1..].iter().all(|&c| rest(c))
}

fn lower_digit(c: u32) -> bool {
    (b'a' as u32..=b'z' as u32).contains(&c) || (b'0' as u32..=b'9' as u32).contains(&c)
}

/// [a-z0-9][a-z0-9-]*
fn machine_name(v: &PyStr) -> bool {
    fullmatch(v, lower_digit, |c| lower_digit(c) || c == '-' as u32)
}

/// [a-z][a-z0-9-]*
fn agent_name(v: &PyStr) -> bool {
    fullmatch(v, |c| (b'a' as u32..=b'z' as u32).contains(&c), |c| lower_digit(c) || c == '-' as u32)
}

/// [A-Za-z0-9_-]+@[a-z0-9][a-z0-9-]*: a session on another machine
fn remote_session(v: &PyStr) -> bool {
    let Some(at) = v.0.iter().position(|&c| c == '@' as u32) else { return false };
    let local = &v.0[..at];
    let word = |c: u32| c < 0x80 && ((c as u8).is_ascii_alphanumeric() || c == '_' as u32 || c == '-' as u32);
    !local.is_empty() && local.iter().all(|&c| word(c)) && machine_name(&PyStr(v.0[at + 1..].to_vec()))
}

/// m[0-9]+-[0-9a-f]+: a message id
fn message_id(v: &PyStr) -> bool {
    let t = &v.0;
    if t.first() != Some(&('m' as u32)) {
        return false;
    }
    let digit = |c: u32| (b'0' as u32..=b'9' as u32).contains(&c);
    let hex = |c: u32| digit(c) || (b'a' as u32..=b'f' as u32).contains(&c);
    let Some(dash) = t.iter().position(|&c| c == '-' as u32) else { return false };
    dash > 1 && t[1..dash].iter().all(|&c| digit(c)) && t.len() > dash + 1 && t[dash + 1..].iter().all(|&c| hex(c))
}

/// Server state: the CLI, the guide, the release, and who it serves once known.
pub struct Server {
    cli: OsString,
    guide: OsString,
    version: PyStr,
    tools: Vec<Value>,
    me: Option<PyStr>,
    rec: Option<PyStr>,
}

impl Server {
    fn run(&self, args: Vec<Value>, ok_codes: &[i32]) -> Answer {
        run::run(&self.cli, &args, ok_codes, None)
    }

    /// The agent session this server's agent runs in, or None.
    fn whoami(&mut self) -> Result<Option<PyStr>, PyStr> {
        if self.me.is_some() {
            return Ok(self.me.clone());
        }
        let (mut text, mut err) = self.run(strs(&["agent", "whoami"]), &[0])?;
        if err || session_name(&text.strip()).is_none() {
            let Some(rec) = session::caller_record() else { return Ok(None) };
            (text, err) = run::run(&self.cli, &strs(&["agent", "whoami"]), &[0], Some(("PULSAR_SESSION_RECORD", &rec)))?;
            if !err && session_name(&text.strip()).is_some() {
                self.rec = Some(rec);
            }
        }
        if !err && session_name(&text.strip()).is_some() {
            self.me = Some(text.strip());
        }
        Ok(self.me.clone())
    }

    /// The answer of a tool that acts as the calling session, when whoami()
    /// can't tell which that is.
    fn no_session(what: &str) -> Answer {
        answer(
            &format!(
                "{what}: this server couldn't tell which agent session it serves. Agents started \
                 with pulsar agent run --tmux, or from the Agents app, are in one; if this agent \
                 was, its session's name didn't reach the server, which is a Pulsar bug"
            ),
            true,
        )
    }

    fn call(&mut self, name: &PyStr, a: &Obj) -> Answer {
        let empty = s("");
        let name_is = |n: &str| name.is(n);
        if name_is("doctor") {
            let mut args = strs(&["--json", "doctor"]);
            if a.get("check").is_some_and(truthy) {
                args.push(a.get("check").unwrap().clone());
            }
            return self.run(args, &[0, 1]);
        }
        if name_is("status") {
            return self.run(strs(&["--json", "status"]), &[0]);
        }
        if name_is("manifest") {
            return self.run(strs(&["--json", "manifest"]), &[0]);
        }
        if name_is("report") {
            let mut args = strs(&["report"]);
            if let Some(c) = a.get("crash").filter(|v| truthy(v)) {
                args.extend([s("--crash"), Value::Str(py_str(c))]);
            }
            if let Some(l) = a.get("lines").filter(|v| truthy(v)) {
                args.extend([s("--lines"), s(&py_int(l)?)]);
            }
            return self.run(args, &[0]);
        }
        if name_is("crashes") {
            return self.run(strs(&["--json", "doctor", "crashes"]), &[0, 1]);
        }
        if name_is("update_check") {
            return self.run(strs(&["--json", "update", "--check"]), &[0, 10]);
        }
        if name_is("agent_status") {
            let mut parts = Obj::new();
            for (key, args) in [("agent", &["--json", "agent"][..]), ("guard", &["--json", "agent", "guard"][..]), ("pin", &["--json", "pin"][..])] {
                let (text, err) = self.run(strs(args), &[0])?;
                let part = if err {
                    Value::Object(Obj::of(vec![("error", Value::Str(text))]))
                } else {
                    match json::parse(&text) {
                        Ok(v) => v,
                        Err(ParseError::Invalid) => Value::Object(Obj::of(vec![("error", Value::Str(text))])),
                        Err(ParseError::TooDeep(kind)) => return Err(too_deep(kind)),
                    }
                };
                parts.set(key, part);
            }
            return Ok((PyStr::from(json::dumps(&Value::Object(parts))), false));
        }
        if name_is("sessions") {
            let (text, err) = self.run(strs(&["--json", "agent", "sessions"]), &[0])?;
            if err {
                return Ok((text, true));
            }
            let rows = match json::parse(&text) {
                Ok(v) => v,
                Err(ParseError::Invalid) => return Ok((text, true)),
                Err(ParseError::TooDeep(kind)) => return Err(too_deep(kind)),
            };
            let me = self.whoami()?;
            let keep = ["name", "agent", "title", "state", "waiting_for", "dir", "project", "worktree_of", "sandbox", "archived"];
            // iterating as Python does: a list's items, a dict's keys, a str's characters
            let items: Vec<Value> = match rows {
                Value::Array(v) => v,
                Value::Object(o) => o.0.into_iter().map(|(k, _)| Value::Str(k)).collect(),
                Value::Str(t) => t.0.into_iter().map(|c| Value::Str(PyStr(vec![c]))).collect(),
                other => return Err(PyStr::from(format!("'{}' object is not iterable", json::type_name(&other)))),
            };
            let mut sessions = Vec::new();
            for r in &items {
                let Value::Object(r) = r else {
                    return Err(PyStr::from(format!("'{}' object has no attribute 'get'", json::type_name(r))));
                };
                if r.get("archived").is_some_and(truthy) {
                    continue;
                }
                sessions.push(Value::Object(Obj::of(keep.iter().map(|k| (*k, r.get(k).cloned().unwrap_or(Value::Null))).collect())));
            }
            let out = Obj::of(vec![("you", me.map_or(Value::Null, Value::Str)), ("sessions", Value::Array(sessions))]);
            return Ok((PyStr::from(json::dumps(&Value::Object(out))), false));
        }
        if name_is("session_read") {
            let Some(n) = session_name(&py_str(or(a.get("name"), &empty))) else {
                return answer("session_read needs a session's name (see sessions)", true);
            };
            let lines = py_int(or(a.get("lines"), &Value::Int("80".into())))?;
            return self.run(vec![s("--json"), s("agent"), s("read"), Value::Str(n), s("--lines"), s(&lines)], &[0]);
        }
        if name_is("session_message") {
            let raw = py_str(or(a.get("name"), &empty));
            // <session>@<machine>: a session on another of the user's machines
            let n = if remote_session(&raw) { Some(raw) } else { session_name(&raw) };
            let text = py_str(or(a.get("text"), &empty));
            let Some(n) = n.filter(|_| !text.strip().is_empty()) else {
                return answer("session_message needs a session's name and some text", true);
            };
            let Some(me) = self.whoami()? else {
                // every message says which session sent it; one that can't is refused
                return Self::no_session("not sent, since every message names the session it's from");
            };
            let re = py_str(or(a.get("reply_to"), &empty));
            if !re.is_empty() && !message_id(&re) {
                return answer("reply_to is a message id from inbox", true);
            }
            let mut args = vec![s("agent"), s("send"), Value::Str(n), s("--from"), Value::Str(me)];
            if !re.is_empty() {
                args.extend([s("--reply-to"), Value::Str(re)]);
            }
            args.extend([s("--"), Value::Str(text)]);
            return self.run(args, &[0]);
        }
        if name_is("inbox") {
            let Some(me) = self.whoami()? else { return Self::no_session("no inbox to read") };
            let mut args = vec![s("--json"), s("agent"), s("inbox"), Value::Str(me)];
            if a.get("unread").is_some_and(truthy) {
                args.push(s("--unread"));
            }
            return self.run(args, &[0]);
        }
        if name_is("job_start") {
            let Some(cmd) = command(a) else { return answer("job_start needs command: a list of strings", true) };
            let mut args = strs(&["job", "run"]);
            if let Some(n) = a.get("name").filter(|v| truthy(v)) {
                args.extend([s("--name"), Value::Str(py_str(n))]);
            }
            if let Some(d) = a.get("dir").filter(|v| truthy(v)) {
                args.extend([s("--dir"), Value::Str(py_str(d))]);
            }
            let me = self.whoami()?;
            if let Some(me) = me.filter(|_| a.get("notify_me").map_or(true, truthy)) {
                args.extend([s("--notify"), Value::Str(me)]);
            }
            args.push(s("--"));
            args.extend(cmd);
            return self.run(args, &[0]);
        }
        if name_is("machines") {
            return self.run(strs(&["--json", "machine", "check"]), &[0]);
        }
        if name_is("machine_job") || name_is("machine_run") || name_is("machine_fetch") {
            let m = py_str(or(a.get("machine"), &empty));
            if !machine_name(&m) {
                return Ok((name.clone().plus_str(" needs a machine's name (see machines)"), true));
            }
            let d = py_str(or(a.get("dir"), &empty));
            if d.starts_with("-") {
                return answer("dir is a folder", true);
            }
            let opt_dir = if d.is_empty() { vec![] } else { vec![s("--dir"), Value::Str(d)] };
            let nm = a.get("name").filter(|v| **v != Value::Null);
            if let Some(nm) = nm {
                if session_name(&py_str(or(Some(nm), &empty))).is_none() {
                    return answer("name is letters, digits, - and _", true);
                }
            }
            // the name goes on as it came: a number passes the check above and
            // then is no str to run with, as in the original
            let opt_name = match nm.filter(|v| truthy(v)) {
                Some(v) => vec![s("--name"), v.clone()],
                None => vec![],
            };
            if name_is("machine_job") {
                let Some(cmd) = command(a) else { return answer("machine_job needs command: a list of strings", true) };
                let me = self.whoami()?;
                let mut args = vec![s("machine"), s("job"), Value::Str(m)];
                args.extend(opt_name);
                args.extend(opt_dir);
                if let Some(me) = me.filter(|_| a.get("notify_me").map_or(true, truthy)) {
                    args.extend([s("--notify"), Value::Str(me)]);
                }
                args.push(s("--"));
                args.extend(cmd);
                return self.run(args, &[0]);
            }
            if name_is("machine_run") {
                let agent = py_str(or(a.get("agent"), &empty));
                let prompt = py_str(or(a.get("prompt"), &empty));
                if !agent_name(&agent) || prompt.strip().is_empty() {
                    return answer("machine_run needs an agent's name and a prompt", true);
                }
                // an agent asked, so the prompt is staged there whatever this
                // server knows of its session, and the sandbox is only ever
                // asked for, never turned off
                let sandbox = a.get("sandbox") == Some(&Value::Bool(true));
                self.whoami()?;
                let mut args = vec![s("machine"), s("run"), Value::Str(m), Value::Str(agent)];
                args.extend(opt_name);
                args.extend(opt_dir);
                if sandbox {
                    args.push(s("--sandbox"));
                }
                args.extend([s("--stage"), s("--prompt"), Value::Str(prompt)]);
                let rec = self.rec.clone().filter(|r| !r.is_empty());
                return run::run(&self.cli, &args, &[0], rec.as_ref().map(|r| ("PULSAR_SESSION_RECORD", r)));
            }
            let Some(sess) = session_name(&py_str(or(a.get("session"), &empty))) else {
                return answer("machine_fetch needs a session's name (see sessions)", true);
            };
            let mut args = vec![s("machine"), s("fetch"), Value::Str(m), Value::Str(sess)];
            args.extend(opt_dir);
            return self.run(args, &[0]);
        }
        if name_is("jobs") {
            return self.run(strs(&["--json", "job", "list"]), &[0]);
        }
        if name_is("job_log") {
            let Some(n) = session_name(&py_str(or(a.get("name"), &empty))) else {
                return answer("job_log needs a job's name (see jobs)", true);
            };
            let lines = py_int(or(a.get("lines"), &Value::Int("50".into())))?;
            return self.run(vec![s("job"), s("log"), Value::Str(n), s("--lines"), s(&lines)], &[0]);
        }
        if name_is("job_stop") {
            let Some(n) = session_name(&py_str(or(a.get("name"), &empty))) else {
                return answer("job_stop needs a job's name (see jobs)", true);
            };
            return self.run(vec![s("job"), s("stop"), Value::Str(n)], &[0]);
        }
        if name_is("theme_list") {
            return self.run(strs(&["theme", "list"]), &[0]);
        }
        if name_is("theme_current") {
            return self.run(strs(&["theme", "current"]), &[0]);
        }
        if name_is("theme_set") {
            // str(a.get("theme", "")): a null theme is the slug "None", as it was
            let theme = py_str(a.get("theme").unwrap_or(&empty));
            if theme.is_empty() || theme.starts_with("-") {
                return answer("theme_set needs a theme slug (see theme_list)", true);
            }
            let mut args = vec![s("theme"), s("set"), Value::Str(theme), s("--no-restart")];
            if let Some(v @ Value::Str(variant)) = a.get("variant") {
                if variant.is("dark") || variant.is("light") {
                    args.extend([s("--variant"), v.clone()]);
                }
            }
            return self.run(args, &[0]);
        }
        Ok((PyStr::from("unknown tool: ").plus(name), true))
    }

    fn tool_list(&self) -> Value {
        let out = self
            .tools
            .iter()
            .map(|t| {
                let Value::Object(t) = t else { unreachable!() };
                let ro = t.get("readOnly") == Some(&Value::Bool(true));
                let mut d = Obj::new();
                for k in ["name", "description", "inputSchema"] {
                    d.set(k, t.get(k).cloned().unwrap_or(Value::Null));
                }
                d.set(
                    "annotations",
                    Value::Object(Obj::of(vec![
                        ("readOnlyHint", Value::Bool(ro)),
                        ("destructiveHint", Value::Bool(false)),
                        ("idempotentHint", Value::Bool(ro)),
                        ("openWorldHint", Value::Bool(false)),
                    ])),
                );
                Value::Object(d)
            })
            .collect();
        Value::Array(out)
    }

    /// One message's answer: None for a notification.
    fn handle(&mut self, msg: &Obj) -> Result<Option<Value>, RpcError> {
        let method = msg.get("method").cloned().unwrap_or(Value::Null);
        let mid = msg.get("id");
        let params = match or(msg.get("params"), &Value::Null) {
            Value::Object(o) => o.clone(),
            Value::Null => Obj::new(),
            _ => return Err(RpcError::Lookup("params must be an object".into())),
        };
        if mid.is_none_or(|v| *v == Value::Null) {
            return Ok(None); // a notification (initialized, cancelled): nothing to say
        }
        let is = |m: &str| matches!(&method, Value::Str(x) if x.is(m));
        if is("initialize") {
            let version = match params.get("protocolVersion") {
                Some(Value::Str(w)) if PROTOCOLS.iter().any(|p| w.is(p)) => Value::Str(w.clone()),
                _ => s(PROTOCOLS[0]),
            };
            return Ok(Some(Value::Object(Obj::of(vec![
                ("protocolVersion", version),
                (
                    "capabilities",
                    Value::Object(Obj::of(vec![("tools", Value::Object(Obj::new())), ("resources", Value::Object(Obj::new()))])),
                ),
                ("serverInfo", Value::Object(Obj::of(vec![("name", s("pulsar")), ("version", Value::Str(self.version.clone()))]))),
                (
                    "instructions",
                    s("Facts about this Pulsar machine (image-based Fedora Silverblue). Read the guide \
                       resource first. Nothing here needs or grants root."),
                ),
            ]))));
        }
        if is("ping") {
            return Ok(Some(Value::Object(Obj::new())));
        }
        if is("tools/list") {
            return Ok(Some(Value::Object(Obj::of(vec![("tools", self.tool_list())]))));
        }
        if is("tools/call") {
            let name = params.get("name").cloned().unwrap_or(s(""));
            let args = or(params.get("arguments"), &Value::Null).clone();
            let args = match args {
                Value::Null => Some(Obj::new()),
                Value::Object(o) => Some(o),
                _ => None,
            };
            let (Value::Str(name), Some(args)) = (name, args) else {
                return Err(RpcError::Lookup("tools/call takes a name and an arguments object".into()));
            };
            let (text, err) = self.call(&name, &args)?;
            return Ok(Some(Value::Object(Obj::of(vec![
                ("content", Value::Array(vec![Value::Object(Obj::of(vec![("type", s("text")), ("text", Value::Str(text))]))])),
                ("isError", Value::Bool(err)),
            ]))));
        }
        if is("resources/list") {
            return Ok(Some(Value::Object(Obj::of(vec![(
                "resources",
                Value::Array(vec![Value::Object(Obj::of(vec![
                    ("uri", s("pulsar://guide")),
                    ("name", s("AGENTS.md")),
                    ("description", s("How this machine works, and what to ask the user before touching")),
                    ("mimeType", s("text/markdown")),
                ]))]),
            )]))));
        }
        if is("resources/read") {
            let uri = params.get("uri").cloned().unwrap_or(Value::Null);
            if !matches!(&uri, Value::Str(u) if u.is("pulsar://guide")) {
                return Err(RpcError::Lookup(PyStr::from("no resource ").plus(&py_str(&uri))));
            }
            let text = read_text(&self.guide).map_err(|e| match e {
                ReadError::Os(msg) => RpcError::Lookup(PyStr::from("no guide in this image: ").plus(&msg)),
                ReadError::Decode(msg) => RpcError::Internal(msg),
            })?;
            return Ok(Some(Value::Object(Obj::of(vec![(
                "contents",
                Value::Array(vec![Value::Object(Obj::of(vec![
                    ("uri", s("pulsar://guide")),
                    ("mimeType", s("text/markdown")),
                    ("text", Value::Str(text)),
                ]))]),
            )]))));
        }
        Err(RpcError::NotFound(py_str(&method)))
    }
}

/// `command`: a non-empty list of strings, or None.
fn command(a: &Obj) -> Option<Vec<Value>> {
    match a.get("command") {
        Some(Value::Array(c)) if !c.is_empty() && c.iter().all(|v| matches!(v, Value::Str(_))) => Some(c.clone()),
        _ => None,
    }
}

/// The RecursionError's text for JSON nested past the stack.
fn too_deep(kind: &str) -> PyStr {
    PyStr::from(format!("Stack overflow (used 8152 kB) while decoding a JSON {kind} from a unicode string"))
}

enum ReadError {
    Os(PyStr),
    Decode(PyStr),
}

/// open(path, encoding="utf-8").read(): strict UTF-8, newlines translated;
/// an OSError's text as Python words it ("[Errno 2] ...: 'path'").
fn read_text(path: &OsStr) -> Result<PyStr, ReadError> {
    use std::os::unix::ffi::OsStrExt;
    let shown = PyStr::decode_escape(path.as_bytes()).repr();
    let os = |e: std::io::Error, named: bool| {
        let t = run::errno_text(e.raw_os_error().unwrap_or(0));
        ReadError::Os(PyStr::from(if named { format!("{t}: {shown}") } else { t }))
    };
    let mut f = std::fs::File::open(path).map_err(|e| os(e, true))?;
    let mut bytes = Vec::new();
    // a folder opens and then fails to read: Python says so at the open, by name
    f.read_to_end(&mut bytes).map_err(|e| {
        let named = e.raw_os_error() == Some(libc::EISDIR);
        os(e, named)
    })?;
    PyStr::decode_strict(&bytes).map(|t| t.universal_newlines()).map_err(ReadError::Decode)
}

/// The release the image carries, or "dev" (a checkout has none installed).
/// A file that isn't UTF-8 stopped the original before it started.
fn release() -> PyStr {
    let path = std::env::var_os("PULSAR_RELEASE_FILE").unwrap_or_else(|| "/usr/share/pulsar/release".into());
    match read_text(&path) {
        Ok(t) if !t.strip().is_empty() => t.strip(),
        Ok(_) | Err(ReadError::Os(_)) => PyStr::from("dev"),
        Err(ReadError::Decode(msg)) => {
            eprintln!("UnicodeDecodeError: {}", msg.lossy());
            std::process::exit(1);
        }
    }
}

/// The reply line for one line of input, or None for none.
fn reply_to(server: &mut Server, line: &PyStr) -> Option<Value> {
    let error = |id: Value, code: i64, message: PyStr| {
        Value::Object(Obj::of(vec![
            ("jsonrpc", s("2.0")),
            ("id", id),
            ("error", Value::Object(Obj::of(vec![("code", Value::Int(code.to_string())), ("message", Value::Str(message))]))),
        ]))
    };
    let msg = match json::parse(line) {
        Ok(Value::Object(o)) => o,
        // a batch or a bare value: answered, never a crash that takes
        // every tool away for the rest of the session
        Ok(_) => return Some(error(Value::Null, -32600, "invalid request: one JSON object per line".into())),
        Err(ParseError::Invalid) => return Some(error(Value::Null, -32700, "parse error".into())),
        Err(ParseError::TooDeep(kind)) => {
            // nothing caught this in the original: it ended the server
            eprintln!("RecursionError: {}", too_deep(kind).lossy());
            std::process::exit(1);
        }
    };
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    Some(match server.handle(&msg) {
        Ok(None) => return None,
        Ok(Some(result)) => Value::Object(Obj::of(vec![("jsonrpc", s("2.0")), ("id", id), ("result", result)])),
        Err(RpcError::NotFound(m)) => error(id, -32601, PyStr::from("method not found: ").plus(&m)),
        Err(RpcError::Lookup(m)) => error(id, -32602, m),
        Err(RpcError::Internal(m)) => error(id, -32603, PyStr::from("internal error: ").plus(&m)),
    })
}

/// The next line of stdin as Python's sys.stdin gives it: up to a "\n"
/// only (on Linux it translates no other line ending), as UTF-8 with any
/// bad byte kept as a surrogate (surrogateescape). A "\n" never falls inside
/// a UTF-8 sequence, so a line decodes the same alone as in the stream.
/// A read that would block ends the input as Python's buffered stdin took
/// it (what came before it is a line); any other read error is Python's
/// OSError, raised with the line it cut off unhandled.
fn next_line(input: &mut impl std::io::BufRead) -> Result<Option<PyStr>, std::io::Error> {
    let mut raw = Vec::new();
    loop {
        match input.read_until(b'\n', &mut raw) {
            Ok(0) if raw.is_empty() => return Ok(None),
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && raw.is_empty() => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => return Err(e),
        }
    }
    if raw.last() == Some(&b'\n') {
        raw.pop();
    }
    Ok(Some(PyStr::decode_escape(&raw)))
}

/// fd 1 as Python's sys.stdout: a write that fails ends the server.
fn write_line(text: &str, stdout_open: bool) {
    if !stdout_open {
        eprintln!("AttributeError: 'NoneType' object has no attribute 'write'");
        std::process::exit(1);
    }
    let mut out = ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(1) });
    if let Err(e) = out.write_all(text.as_bytes()) {
        match e.raw_os_error().unwrap_or(0) {
            // a full non-blocking stdout: BufferedWriter raises this itself,
            // in its own words rather than strerror's
            libc::EAGAIN => eprintln!("BlockingIOError: [Errno {}] write could not complete without blocking", libc::EAGAIN),
            errno => eprintln!("{}", run::os_error(errno)),
        }
        std::process::exit(120);
    }
}

/// Python's start-up refuses a folder as stdin, before anything is read.
fn stdin_is_a_directory() -> bool {
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        libc::fstat(0, &mut st) == 0 && st.st_mode & libc::S_IFMT == libc::S_IFDIR
    }
}

fn fd_open(fd: i32) -> bool {
    unsafe { libc::fcntl(fd, libc::F_GETFD) != -1 }
}

extern "C" fn on_sigint(_: libc::c_int) {
    // KeyboardInterrupt: the CLI it was waiting on is killed, exit 130
    let pid = run::CHILD.load(std::sync::atomic::Ordering::SeqCst);
    unsafe {
        if pid > 0 {
            libc::kill(pid, libc::SIGKILL);
        }
        libc::_exit(130);
    }
}

/// Ctrl-C as Python takes it: exit 130, no traceback; left alone if this
/// process started with SIGINT ignored, as Python leaves it.
fn catch_sigint() {
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_DFL {
            let mut act: libc::sigaction = std::mem::zeroed();
            act.sa_sigaction = on_sigint as *const () as usize;
            libc::sigemptyset(&mut act.sa_mask);
            libc::sigaction(libc::SIGINT, &act, std::ptr::null_mut());
        }
    }
}

/// Which of stdin and stdout were open when the process started: Python
/// made a closed one None, and failed on its first use.
struct Stdio {
    stdin: bool,
    stdout: bool,
}

fn serve(stdio: Stdio) -> i32 {
    let cli = std::env::var_os("PULSAR_CLI").unwrap_or_else(|| "/usr/bin/pulsar".into());
    let guide = std::env::var_os("PULSAR_AGENTS_MD").unwrap_or_else(|| "/usr/share/pulsar/AGENTS.md".into());
    let version = release();
    let tools = match json::parse(&PyStr::from(TOOLS)) {
        Ok(Value::Array(t)) => t,
        _ => unreachable!("tools.json is a list"),
    };
    let mut server = Server { cli, guide, version, tools, me: None, rec: None };
    if !stdio.stdin {
        eprintln!("AttributeError: 'NoneType' object has no attribute 'isatty'");
        return 1;
    }
    if unsafe { libc::isatty(0) } == 1 {
        // a person ran it: say what it is waiting for (stderr, never the protocol stream)
        eprintln!(
            "pulsar mcp: an MCP server, waiting for JSON-RPC on stdin. An agent starts it, \
             not you: `pulsar agent add` registers it. Ctrl-D or Ctrl-C to quit."
        );
    }
    // read as Python's stdin reads: 8 KiB at a time, what's past this line
    // kept here, not left for the CLI (which shares this stdin)
    let stdin = ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) });
    let mut input = std::io::BufReader::with_capacity(8192, &*stdin);
    loop {
        let line = match next_line(&mut input) {
            Ok(Some(line)) => line.strip(),
            Ok(None) => break,
            // nothing caught this in the original: it ended the server
            Err(e) => {
                eprintln!("{}", run::os_error(e.raw_os_error().unwrap_or(0)));
                return 1;
            }
        };
        if line.is_empty() {
            continue;
        }
        if let Some(reply) = reply_to(&mut server, &line) {
            write_line(&(json::dumps(&reply) + "\n"), stdio.stdout);
        }
    }
    0
}

/// The process, started as Python starts: called from a C main (src/main.rs),
/// so Rust's runtime hasn't put /dev/null on a closed stdin or stdout, with
/// SIGPIPE and SIGXFSZ ignored (a write fails instead of killing it) and
/// Ctrl-C caught.
pub fn main() -> i32 {
    let stdio = Stdio { stdin: fd_open(0), stdout: fd_open(1) };
    if stdin_is_a_directory() {
        // Python stopped before the script ran; its next lines name a thread
        eprintln!("Fatal Python error: init_sys_streams: <stdin> is a directory, cannot continue");
        return 1;
    }
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
    }
    catch_sigint();
    run::remember_signal_mask();
    // JSON nests as deep as Python's stack allowed (MAX_DEPTH): reading,
    // writing and dropping it recurse, so on a stack with room for that
    let worker = std::thread::Builder::new().stack_size(256 << 20).spawn(move || serve(stdio)).expect("thread");
    worker.join().unwrap_or(1)
}
