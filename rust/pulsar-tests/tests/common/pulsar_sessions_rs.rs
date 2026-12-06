// What tests/pulsar/sessions.rs's Rust cases share, on top of slice 2's
// harness (crate::agents::pulsar_2's Ctx): the tools these cases run beyond
// its list (a real tmux, and what its panes and the cases run), bats'
// msg_env (sessions on a real tmux server of the case's own) and the helpers
// of tests/pulsar.bats the cases call, in Rust. A case's tmux servers are
// ended when it ends, pass or fail (S's Drop, as bats' teardown did).
#![allow(dead_code)]

use crate::agents::pulsar_2::*;
use serde_json::Value;
use std::io::Write;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The tools these cases run beyond the harness's list, linked by name
/// where the system has them: a case that needs one it lacks skips.
const MORE_TOOLS: &[&str] = &["tmux", "stty", "pkill", "script", "tput", "xxd", "fuser", "ss", "renice", "chrt", "unshare"];

static N: AtomicUsize = AtomicUsize::new(0);

/// What a case's first line set up.
pub enum Env {
    Bare,
    Sandbox,
    Tmux,
    Notify,
    Undo,
}

/// A case: its Ctx, and the tmux servers it started (by -L name), ended
/// with it.
pub struct S {
    pub t: Ctx,
    servers: Vec<String>,
    children: Vec<std::process::Child>,
}

impl Deref for S {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        &self.t
    }
}
impl DerefMut for S {
    fn deref_mut(&mut self) -> &mut Ctx {
        &mut self.t
    }
}

impl Drop for S {
    fn drop(&mut self) {
        let tmux = self.t.tool("tmux");
        if exists(&tmux) {
            for s in &self.servers {
                let _ = self.t.run(&tmux, &["-L", s, "kill-server"]);
            }
            // and any a case started in its own folder (TMUX_TMPDIR)
            if let Ok(rd) = std::fs::read_dir(&self.t.tmp) {
                for d in rd.flatten().filter(|d| d.file_name().to_string_lossy().starts_with("tmux-")) {
                    for sock in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
                        let _ = self.t.run(&tmux, &["-S", sock.path().to_str().unwrap_or(""), "kill-server"]);
                    }
                }
            }
        }
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// A case's set-up: setup(), the extra tools, and the environment helper of
/// its first line. None when that helper skipped.
pub fn setup(env: Env) -> Option<S> {
    let t = Ctx::setup();
    for tool in MORE_TOOLS {
        if exists(t.tools.join(tool)) {
            continue;
        }
        for d in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
            let p = Path::new(d).join(tool);
            if p.exists() {
                symlink(&p, t.tools.join(tool));
                break;
            }
        }
    }
    let mut s = S { t, servers: Vec::new(), children: Vec::new() };
    let ready = match env {
        Env::Bare => true,
        Env::Sandbox => s.t.sandbox_env(),
        Env::Tmux => s.t.tmux_env(),
        Env::Notify => s.t.notify_env(),
        Env::Undo => s.t.undo_env(),
    };
    ready.then_some(s)
}

/// A unique number for a server's name ($$ and the case's number in bats)
pub fn unique_number() -> String {
    format!("{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst))
}

/// `jq <args> <<<input` parsed: the input as JSON
pub fn json(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("not JSON ({e}): {s}"))
}

/// Each line of a file as JSON (jq on a log of objects)
pub fn json_lines(p: impl AsRef<Path>) -> Vec<Value> {
    read(p).lines().filter(|l| !l.trim().is_empty()).map(json).collect()
}

/// A command's result with stdout and stderr apart.
pub struct Split {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl S {
    /// A tool on the case's PATH: its stand-in first, then the links
    pub fn which(&self, name: &str) -> Option<PathBuf> {
        [self.stub.join(name), self.tools.join(name)].into_iter().find(|p| exists(p))
    }

    /// Whether the case has a tool (command -v)
    pub fn has(&self, name: &str) -> bool {
        self.which(name).is_some()
    }

    /// A tmux server this case starts, ended with it
    pub fn server(&mut self, name: &str) {
        self.servers.push(name.to_string());
    }

    /// A child left running in the background (`&`), ended with the case
    pub fn background(&mut self, c: std::process::Child) {
        self.children.push(c);
    }

    /// `tmux -L <server> args...`, through the case's PATH (its tmux
    /// stand-in when it has one)
    pub fn tmux(&self, server: &str, args: &[&str]) -> Out {
        let mut a = vec!["-L", server];
        a.extend_from_slice(args);
        self.run(self.which("tmux").expect("tmux"), &a)
    }

    /// msg_env: sessions talking to each other on a real tmux, on servers
    /// of the case's own (MSG and JOB), tmux wrapped so a case can say
    /// someone is looking at a session (FAKE_WATCHING); notify-send's
    /// notes in NOTES; the sessions' records in SESS. False, the skip said,
    /// as root or without tmux.
    pub fn msg_env(&mut self) -> bool {
        if self.is_root() {
            pulsar_tests::skip("agent commands refuse root; these run as a user");
            return false;
        }
        if !exists(self.tools.join("tmux")) {
            pulsar_tests::skip("needs tmux");
            return false;
        }
        let tmp = self.tmp.clone();
        let home = tmp.join("home");
        let stub = tmp.join("stub");
        let sess = tmp.join("rec");
        for d in [&home, &stub, &sess] {
            mkdir(d);
        }
        let u = unique_number();
        let (msg, job) = (format!("msg-{u}"), format!("job-{u}"));
        self.setp("HOME", &home);
        self.setp("STUB", &stub);
        self.set("PULSAR_AGENT_TMUX_SOCKET", &msg);
        self.setp("PULSAR_AGENT_SESSIONS", &sess);
        self.set("PULSAR_JOB_TMUX_SOCKET", &job);
        self.setp("PULSAR_JOBS", &tmp.join("jobs"));
        self.setp("NOTES", &tmp.join("notes"));
        self.set("PULSAR_AGENT_TMUX_CONF", "/dev/null");
        self.setp("PULSAR_AGENT_CONF", &tmp.join("agent.conf"));
        self.setp("PULSAR_AGENT_PROJECTS", &tmp.join("agent-projects"));
        // the servers' sockets in the case's own folder, gone with it
        self.setp("TMUX_TMPDIR", &tmp);
        let real = self.tools.join("tmux");
        write_exec(
            stub.join("tmux"),
            &format!(
                "#!/bin/sh\ncase \" $* \" in\n    *\" list-clients \"*) [ -z \"${{FAKE_WATCHING:-}}\" ] || {{ printf '%s\\t%s\\n' \"$FAKE_WATCHING\" \"${{FAKE_FLAGS:-attached,focused,UTF-8}}\"; exit 0; }} ;;\nesac\nexec \"{}\" \"$@\"\n",
                real.display()
            ),
        );
        write_exec(stub.join("notify-send"), &format!("#!/bin/sh\necho \"$*\" >> \"{}\"\n", tmp.join("notes").display()));
        write_exec(stub.join("systemd-run"), "#!/bin/sh\nexit 1\n");
        self.t.stub = stub.clone();
        self.v.insert("HOME", home);
        self.v.insert("STUB", stub);
        self.v.insert("SESS", sess);
        self.v.insert("MSG", PathBuf::from(&msg));
        self.v.insert("JOB", PathBuf::from(&job));
        self.server(&msg);
        self.server(&job);
        true
    }

    /// The msg server's name
    pub fn msg(&self) -> String {
        self.p("MSG").display().to_string()
    }

    /// `"${T[@]}" args...` on the msg server, which must succeed
    pub fn t_ok(&self, args: &[&str]) -> Out {
        let o = self.tmux(&self.msg(), args);
        assert_eq!(o.status, 0, "tmux {args:?}: {}", o.output);
        o
    }

    /// A session's record in SESS
    pub fn record(&self, name: &str, text: &str) {
        write(self.p("SESS").join(format!("{name}.session")), text);
    }

    /// msg_session: a Claude session whose "agent" echoes what it is sent
    pub fn msg_session(&self, name: &str) {
        self.record(name, &format!("agent=claude\ndir={}\nid=sid-{name}\n", self.p("HOME").display()));
        self.t_ok(&["new-session", "-d", "-s", name, "-x", "120", "-y", "30", "stty -echo; cat"]);
    }

    /// A session of `agent` whose pane runs `cmd`, -x by -y
    pub fn session_of(&self, name: &str, agent: &str, extra: &str, cmd: &str, x: &str, y: &str) {
        self.record(name, &format!("agent={agent}\ndir={}\n{extra}", self.p("HOME").display()));
        self.t_ok(&["new-session", "-d", "-s", name, "-x", x, "-y", y, cmd]);
    }

    /// The alerts folder of the case's HOME
    pub fn alerts(&self) -> PathBuf {
        self.p("HOME").join(".local/state/pulsar/agent-alerts")
    }

    /// claude_said: what Claude's hook last said for session s: Stop, or a
    /// Notification of a type
    pub fn claude_said(&self, s: &str, event: &str, typ: &str) {
        let mut v = serde_json::json!({ "hook_event_name": event });
        if !typ.is_empty() {
            v["notification_type"] = Value::String(typ.into());
        }
        write(self.alerts().join(format!("sid-{s}.json")), &format!("{v}\n"));
    }

    /// pane_of: what a session's pane shows
    pub fn pane_of(&self, s: &str) -> String {
        self.tmux_stdout(&self.msg(), &["capture-pane", "-p", "-J", "-t", &format!("={s}:")])
    }

    /// `$(tmux -L <server> args... 2>/dev/null)`: its stdout alone
    pub fn tmux_stdout(&self, server: &str, args: &[&str]) -> String {
        let mut a = vec!["-L", server];
        a.extend_from_slice(args);
        self.run_stdout(self.cmd(self.which("tmux").expect("tmux"), &a)).output
    }

    /// A JSON object's keys, sorted (jq's keys)
    pub fn keys(v: &Value) -> Vec<String> {
        let mut k: Vec<String> = v.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
        k.sort();
        k
    }

    /// The CLI with variables more, its status and output
    pub fn pulsar_env(&self, vars: &[(&str, &str)], args: &[&str]) -> Out {
        self.pulsar_envs(vars, args)
    }

    /// A bare `"$PULSAR" args...` of a bats case: it must succeed
    pub fn pulsar_ok(&self, args: &[&str]) -> Out {
        let o = self.pulsar(args);
        assert_eq!(o.status, 0, "pulsar {args:?}: {}", o.output);
        o
    }

    /// `sh -c <cmd>` with `input` on stdin and variables more: its status,
    /// stdout and stderr apart
    pub fn sh_split(&self, cmd: &str, input: &str, vars: &[(&str, &str)]) -> Split {
        let mut c = self.cmd(self.tool("sh"), &["-c", cmd]);
        for (k, v) in vars {
            c.env(k, v);
        }
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut ch = c.spawn().unwrap();
        let mut si = ch.stdin.take().unwrap();
        let _ = si.write_all(input.as_bytes());
        drop(si);
        let o = ch.wait_with_output().unwrap();
        let trim = |b: &[u8]| String::from_utf8_lossy(b).trim_end_matches('\n').to_string();
        Split { status: o.status.code().unwrap_or(128), stdout: trim(&o.stdout), stderr: trim(&o.stderr) }
    }

    /// AGENT_TMUX_PANE, what a session's pane runs, as the CLI has it (a raw
    /// string in rust/pulsar-cli/src)
    pub fn agent_tmux_pane(&self) -> String {
        let src = self.root.join("rust/pulsar-cli/src");
        for f in glob(&src, ".rs") {
            let text = read(&f);
            let key = "AGENT_TMUX_PANE: &str = r#\"";
            if let Some(i) = text.find(key) {
                let rest = &text[i + key.len()..];
                let end = rest.find("\"#;").expect("the raw string's end");
                let pane = rest[..end].to_string();
                assert!(pane.ends_with("exec \"${SHELL:-/bin/bash}\" -l"), "no AGENT_TMUX_PANE in rust/pulsar-cli/src: {pane}");
                return pane;
            }
        }
        panic!("no AGENT_TMUX_PANE in rust/pulsar-cli/src");
    }

    /// start_argv: what `pulsar agent run <agent> --tmux` hands the pane,
    /// from a start in a folder of its own (its own records, one for the
    /// session with the line given, scratch, sandbox homes and Claude
    /// config, and a tmux stand-in that keeps the pane's argv and runs
    /// nothing). The HOME is the case's.
    pub fn start_argv(&self, agent: &str, sandbox: bool, line: Option<&str>) -> Vec<String> {
        self.start_argv_env(agent, sandbox, line, &[])
    }

    /// start_argv with variables more for the start (`K=V start_argv ...`)
    pub fn start_argv_env(&self, agent: &str, sandbox: bool, line: Option<&str>, vars: &[(&str, &str)]) -> Vec<String> {
        let d = self.tmp.join(format!("start.{}", unique_number()));
        for s in ["bin", "rec", "proj"] {
            mkdir(d.join(s));
        }
        write_exec(
            d.join("bin/tmux"),
            "#!/bin/sh\ncase \" $* \" in\n  *\" has-session \"*) exit 1 ;;\n  *\" new-session \"*) for a; do case \"$a\" in PULSAR_PANE_ARGV=*) cp \"${a#PULSAR_PANE_ARGV=}\" \"${0%/bin/tmux}/argv\" ;; esac; done ;;\nesac\nexit 0\n",
        );
        if let Some(l) = line {
            write(d.join("rec/s.session"), &format!("agent={agent}\ndir={}\n{l}\n", d.join("proj").display()));
        }
        let mode = if sandbox { "--sandbox" } else { "--no-sandbox" };
        let mut c = self.cmd(&self.pulsar, &["agent", "run", agent, mode, "--tmux", "s"]);
        for k in ["TMUX", "PULSAR_SESSION_RECORD", "PULSAR_TTY", "XDG_STATE_HOME", "XDG_DATA_HOME"] {
            c.env_remove(k);
        }
        c.env("PATH", format!("{}:{}", d.join("bin").display(), self.path()));
        c.env("CLAUDE_CONFIG_DIR", d.join("claude"));
        c.env("PULSAR_AGENT_SESSIONS", d.join("rec"));
        c.env("PULSAR_AGENT_SCRATCH", d.join("scratch"));
        c.env("PULSAR_SANDBOX_HOMES", d.join("sbx"));
        c.env("PULSAR_AGENT_TMUX_CONF", "/dev/null");
        for (k, v) in vars {
            c.env(k, v);
        }
        c.current_dir(d.join("proj"));
        let o = self.run_cmd(c);
        assert_eq!(o.status, 0, "the start of {agent}: {}", o.output);
        assert!(exists(d.join("argv")), "the start of {agent} started no pane: {}", o.output);
        let raw = std::fs::read(d.join("argv")).unwrap();
        let mut v: Vec<String> = raw.split(|b| *b == 0).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
        if v.last().is_some_and(|l| l.is_empty()) {
            v.pop();
        }
        v
    }

    /// claude_settings: the --settings Pulsar gives Claude for conversation
    /// `id`, sandboxed or not
    pub fn claude_settings(&self, id: &str, sandbox: bool) -> Value {
        self.claude_settings_env(id, sandbox, &[])
    }

    pub fn claude_settings_env(&self, id: &str, sandbox: bool, vars: &[(&str, &str)]) -> Value {
        let a = self.start_argv_env("claude", sandbox, Some(&format!("id={id}")), vars);
        let i = a.iter().position(|x| x == "--settings").unwrap_or_else(|| panic!("no --settings in the start: {a:?}"));
        json(&a[i + 1])
    }

    /// stop_hook: Claude's hook command for an event (its idx'th), as
    /// Pulsar gives it to Claude for conversation `id`
    pub fn stop_hook(&self, id: &str, event: &str, idx: usize) -> String {
        self.stop_hook_env(id, event, idx, &[])
    }

    /// `K=V stop_hook ...`: the start that makes the settings gets them
    pub fn stop_hook_env(&self, id: &str, event: &str, idx: usize, vars: &[(&str, &str)]) -> String {
        let s = self.claude_settings_env(id, false, vars);
        s["hooks"][event][idx]["hooks"][0]["command"].as_str().unwrap_or_else(|| panic!("no {event} hook: {s}")).to_string()
    }

    /// agy_hook: agy's hook command for an event, as Pulsar installs it in
    /// ~/.gemini/config/hooks.json
    pub fn agy_hook(&self, event: &str) -> String {
        self.start_argv("agy", false, None);
        let h = json(&read(self.p("HOME").join(".gemini/config/hooks.json")));
        h["pulsar"][event][0]["command"].as_str().unwrap_or_else(|| panic!("no {event}: {h}")).to_string()
    }

    /// mcp_stand_in: an executable that says how it was run, for the MCP
    /// server; its path
    pub fn mcp_stand_in(&self) -> PathBuf {
        let f = self.tmp.join("pulsar-mcp");
        write_exec(&f, "#!/bin/sh\nprintf \"%s\\n\" \"args=$*\" \"cli=$PULSAR_CLI\" \"guide=$PULSAR_AGENTS_MD\"\n");
        f
    }

    /// agent_args: what the agent itself is handed, from the pane's argv
    /// after the -- that `agent run` ends its own options with, the
    /// --settings JSON shown as {settings}
    pub fn agent_args(&self, s: &str) -> Vec<String> {
        let raw = std::fs::read(self.p("TMUX_LIVE").join(format!(".{s}.argv"))).unwrap();
        let mut p: Vec<String> = raw.split(|b| *b == 0).map(|x| String::from_utf8_lossy(x).into_owned()).collect();
        if p.last().is_some_and(|l| l.is_empty()) {
            p.pop();
        }
        // (bats' printed nothing to stdout without one)
        let Some(at) = p.iter().position(|a| a == "--") else { return Vec::new() };
        let mut out = Vec::new();
        let mut prev = String::new();
        for a in &p[at + 1..] {
            out.push(if prev == "--settings" { "{settings}".to_string() } else { a.clone() });
            prev = a.clone();
        }
        out
    }

    /// The pulsar refs of the case's repository under a prefix
    pub fn refs(&self, prefix: &str) -> Vec<String> {
        let o = self.git(&["for-each-ref", "--format=%(refname)", prefix]);
        o.output.lines().filter(|l| !l.is_empty()).map(String::from).collect()
    }

    /// turn_ends: Claude's turn ends in session s: its Stop hook's note,
    /// then its bell (agent notify), which snapshots the files in the
    /// background; waits for snapshot number n
    pub fn turn_ends(&self, s: &str, n: usize) {
        let id = self.rec_id(s);
        write(self.alerts().join(format!("{id}.json")), "{\"hook_event_name\":\"Stop\"}\n");
        self.pulsar_ok(&["agent", "notify", s]);
        for _ in 0..50 {
            if self.refs(&format!("refs/pulsar/turn/{s}/")).len() >= n {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("no snapshot {n} of {s}'s turns");
    }
}

/// `sleep <s>`
pub fn sleep(s: f64) {
    std::thread::sleep(std::time::Duration::from_secs_f64(s));
}
