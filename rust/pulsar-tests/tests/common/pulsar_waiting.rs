// What tests/pulsar.bats's messaging cases (msg_env and the helpers after
// it) gave each case, for tests/pulsar/waiting.rs: sessions talking to each
// other on a real tmux, on servers of the case's own whose sockets are in
// its folder, with tmux wrapped so a case can say someone is looking at a
// session (FAKE_WATCHING). Every program runs with the case's PATH (its
// stand-ins, then links to named harmless tools, tmux among them) and
// RLIMIT_CORE 0, through slice 2's Ctx. The servers are killed when the
// case ends, however it ends.
#![allow(dead_code)]

use crate::agents::pulsar_2::*;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The tools these cases run beyond the harness's list: a real tmux and
/// what its panes and the cases run.
const MORE_TOOLS: &[&str] = &["tmux", "stty", "pkill", "script", "tput", "xxd", "fuser", "ss", "renice", "chrt", "unshare"];

static N: AtomicUsize = AtomicUsize::new(0);

/// The system's tool of that name, where there is one.
fn system_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

/// Links the extra tools into the case's tools folder.
pub fn more_tools(t: &Ctx) {
    for tool in MORE_TOOLS {
        if t.tools.join(tool).exists() {
            continue;
        }
        if let Some(p) = system_tool(tool) {
            symlink(&p, t.tools.join(tool));
        }
    }
}

/// `[[ s == pat ]]` for a pattern whose only wildcard is `*`.
pub fn glob_match(pat: &str, s: &str) -> bool {
    let parts: Vec<&str> = pat.split('*').collect();
    if parts.len() == 1 {
        return pat == s;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !s.starts_with(first) || s.len() < first.len() + last.len() || !s.ends_with(last) {
        return false;
    }
    let mut rest = &s[first.len()..s.len() - last.len()];
    for p in &parts[1..parts.len() - 1] {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    true
}

/// `for i in $(seq n); do cond && break; sleep d; done`: whether it came true.
pub fn wait_for(n: usize, secs: f64, mut cond: impl FnMut() -> bool) -> bool {
    for _ in 0..n {
        if cond() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
    }
    false
}

pub fn sleep(secs: f64) {
    std::thread::sleep(std::time::Duration::from_secs_f64(secs));
}

/// A case's world for the messaging cases: msg_env.
pub struct Msg {
    pub t: Ctx,
    /// PULSAR_AGENT_TMUX_SOCKET, PULSAR_JOB_TMUX_SOCKET
    pub sock: String,
    pub job_sock: String,
    /// PULSAR_AGENT_SESSIONS, PULSAR_JOBS, NOTES, HOME, STUB
    pub rec: PathBuf,
    pub jobs: PathBuf,
    pub notes: PathBuf,
    pub home: PathBuf,
    /// the fixtures a case started in the background, killed at its end
    pub kids: Vec<Child>,
}

impl std::ops::Deref for Msg {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        &self.t
    }
}

impl std::ops::DerefMut for Msg {
    fn deref_mut(&mut self) -> &mut Ctx {
        &mut self.t
    }
}

impl Drop for Msg {
    fn drop(&mut self) {
        for k in &mut self.kids {
            let _ = k.kill();
            let _ = k.wait();
        }
        // msg_teardown, and teardown's: every server the case started in its
        // own folder
        let tmux = self.t.tool("tmux");
        if tmux.exists() {
            for s in [&self.sock, &self.job_sock] {
                let _ = self.t.cmd(&tmux, &["-L", s, "kill-server"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
            if let Ok(d) = std::fs::read_dir(&self.t.tmp) {
                for e in d.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("tmux-")) {
                    for s in std::fs::read_dir(e.path()).into_iter().flatten().flatten() {
                        let p = s.path();
                        let _ = self
                            .t
                            .cmd(&tmux, &["-S", p.to_str().unwrap_or(""), "kill-server"])
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                    }
                }
            }
        }
    }
}

impl Msg {
    /// msg_env: a home of the case's own, the sessions' records, the jobs,
    /// notify-send's lines (NOTES), the servers' names, and tmux wrapped.
    /// None, with the skip said, as root or with no tmux.
    pub fn new() -> Option<Msg> {
        let t = Ctx::setup();
        more_tools(&t);
        Msg::from(t)
    }

    pub fn from(mut t: Ctx) -> Option<Msg> {
        if t.is_root() {
            pulsar_tests::skip("agent commands refuse root; these run as a user");
            return None;
        }
        let Some(real) = system_tool("tmux") else {
            pulsar_tests::skip("needs tmux");
            return None;
        };
        let n = N.fetch_add(1, Ordering::SeqCst) + 1;
        let pid = std::process::id();
        let home = t.tmp.join("home");
        let stub = t.tmp.join("stub");
        let rec = t.tmp.join("rec");
        let jobs = t.tmp.join("jobs");
        let notes = t.tmp.join("notes");
        let (sock, job_sock) = (format!("msg-{pid}-{n}"), format!("job-{pid}-{n}"));
        t.setp("HOME", &home);
        t.setp("STUB", &stub);
        t.set("PULSAR_AGENT_TMUX_SOCKET", &sock);
        t.setp("PULSAR_AGENT_SESSIONS", &rec);
        t.set("PULSAR_JOB_TMUX_SOCKET", &job_sock);
        t.setp("PULSAR_JOBS", &jobs);
        t.setp("NOTES", &notes);
        t.set("PULSAR_AGENT_TMUX_CONF", "/dev/null");
        let conf = t.tmp.join("agent.conf");
        t.setp("PULSAR_AGENT_CONF", &conf);
        let projects = t.tmp.join("agent-projects");
        t.setp("PULSAR_AGENT_PROJECTS", &projects);
        // the servers' sockets in the case's own folder, gone with it
        let tmpdir = t.tmp.clone();
        t.setp("TMUX_TMPDIR", &tmpdir);
        mkdir(&home);
        mkdir(&stub);
        mkdir(&rec);
        write_exec(
            stub.join("tmux"),
            &format!(
                "#!/bin/sh\ncase \" $* \" in\n    *\" list-clients \"*) [ -z \"${{FAKE_WATCHING:-}}\" ] || {{ printf '%s\\t%s\\n' \"$FAKE_WATCHING\" \"${{FAKE_FLAGS:-attached,focused,UTF-8}}\"; exit 0; }} ;;\nesac\nexec \"{}\" \"$@\"\n",
                real.display()
            ),
        );
        write_exec(stub.join("notify-send"), &format!("#!/bin/sh\necho \"$*\" >> \"{}\"\n", notes.display()));
        write_exec(stub.join("systemd-run"), "#!/bin/sh\nexit 1\n");
        t.stub = stub;
        t.v.insert("HOME", home.clone());
        Some(Msg { t, sock, job_sock, rec, jobs, notes, home, kids: Vec::new() })
    }

    /// `"${T[@]}" args...`: tmux on the sessions' server, through the wrapper
    pub fn tm(&self, args: &[&str]) -> Out {
        let mut a = vec!["-L", self.sock.as_str()];
        a.extend_from_slice(args);
        self.t.run(self.t.stub.join("tmux"), &a)
    }

    /// `"${T[@]}" args... 2>/dev/null`: its stdout alone
    pub fn tm_out(&self, args: &[&str]) -> Out {
        let mut a = vec!["-L", self.sock.as_str()];
        a.extend_from_slice(args);
        self.t.run_stdout(self.t.cmd(self.t.stub.join("tmux"), &a))
    }

    /// A bare `"${T[@]}" ...` of a case: it fails the case when it fails.
    pub fn tm_ok(&self, args: &[&str]) {
        let o = self.tm(args);
        assert_eq!(o.status, 0, "tmux {}: {}", args.join(" "), o.output);
    }

    /// `"$PULSAR" args...` with variables more
    pub fn pv(&self, vars: &[(&str, &str)], args: &[&str]) -> Out {
        self.t.pulsar_envs(vars, args)
    }

    /// A bare `"$PULSAR" ... >/dev/null` of a case
    pub fn p_ok(&self, args: &[&str]) {
        let o = self.t.pulsar(args);
        assert_eq!(o.status, 0, "pulsar {}: {}", args.join(" "), o.output);
    }

    /// `"$PULSAR" args...` with stdin from the text
    pub fn p_stdin(&self, args: &[&str], text: &str) -> Out {
        let f = self.t.tmp.join(format!(".stdin.{}", N.fetch_add(1, Ordering::SeqCst)));
        write(&f, text);
        let mut c = self.t.cmd(&self.t.pulsar, args);
        c.stdin(std::fs::File::open(&f).unwrap());
        self.t.run_cmd(c)
    }

    /// msg_session: a session whose "agent" echoes what it is sent
    pub fn session(&self, s: &str) {
        write(self.rec.join(format!("{s}.session")), &format!("agent=claude\ndir={}\nid=sid-{s}\n", self.home.display()));
        self.tm_ok(&["new-session", "-d", "-s", s, "-x", "120", "-y", "30", "stty -echo; cat"]);
    }

    /// A session's record, as the case writes it
    pub fn record(&self, s: &str, text: &str) {
        write(self.rec.join(format!("{s}.session")), text);
    }

    /// pane_of: what a session's screen shows
    pub fn pane_of(&self, s: &str) -> String {
        self.tm(&["capture-pane", "-p", "-J", "-t", &format!("={s}:")]).output
    }

    /// alert_of: a session's @pulsar-alert, empty when none
    pub fn alert_of(&self, s: &str) -> String {
        self.tm_out(&["show-options", "-v", "-t", &format!("={s}:"), "@pulsar-alert"]).output
    }

    /// alert_becomes: waits for a session's @pulsar-alert to be the value
    pub fn alert_becomes(&self, s: &str, v: &str) -> bool {
        wait_for(50, 0.1, || self.alert_of(s) == v)
    }

    /// claude_said: what Claude's hook last said for session s: an event,
    /// and a notification's type
    pub fn claude_said(&self, s: &str, event: &str, kind: &str) {
        let d = self.home.join(".local/state/pulsar/agent-alerts");
        let json = if kind.is_empty() {
            format!("{{\"hook_event_name\":\"{event}\"}}\n")
        } else {
            format!("{{\"hook_event_name\":\"{event}\",\"notification_type\":\"{kind}\"}}\n")
        };
        write(d.join(format!("sid-{s}.json")), &json);
    }

    /// The staged messages (messages.log), one JSON object a line
    pub fn messages(&self) -> Vec<serde_json::Value> {
        let f = self.rec.join("messages.log");
        std::fs::read_to_string(f)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("messages.log: {e}: {l}")))
            .collect()
    }

    /// `jq -r .id messages.log` of the first message
    pub fn first_id(&self) -> String {
        self.messages().first().and_then(|m| m["id"].as_str()).unwrap_or("").to_string()
    }

    /// state <name>: the session's state in `agent sessions --json`
    pub fn state(&self, s: &str) -> String {
        let o = self.t.pulsar(&["agent", "sessions", "--json"]);
        let v: serde_json::Value = serde_json::from_str(&o.output).unwrap_or(serde_json::Value::Null);
        v.as_array()
            .and_then(|a| a.iter().find(|x| x["name"] == s))
            .and_then(|x| x["state"].as_str())
            .unwrap_or("")
            .to_string()
    }

    /// Waits up to 6 s for the first job to be done, as the cases poll
    pub fn job_done(&self) {
        wait_for(30, 0.2, || {
            let o = self.t.pulsar(&["job", "list", "--json"]);
            let v: serde_json::Value = serde_json::from_str(&o.output).unwrap_or(serde_json::Value::Null);
            v[0]["state"] == "done"
        });
    }

    /// A Python fixture started in the background (a pty client), with the
    /// case's environment; killed at the case's end.
    pub fn fixture(&mut self, script: &str, args: &[&str]) {
        let f = self.t.tmp.join(format!("fixture.{}.py", N.fetch_add(1, Ordering::SeqCst)));
        write(&f, script);
        let mut a = vec![f.to_str().unwrap().to_string()];
        a.extend(args.iter().map(|s| s.to_string()));
        let av: Vec<&str> = a.iter().map(String::as_str).collect();
        let mut c = self.t.cmd(self.t.tool("python3"), &av);
        c.stdout(Stdio::null()).stderr(Stdio::null());
        let k = c.spawn().unwrap_or_else(|e| panic!("python3: {e}"));
        self.kids.push(k);
    }

    /// A FIFO the case makes, and the writing end of it once the fixture
    /// reading it has opened it (`exec 7>"$fifo"`)
    pub fn fifo(&self, name: &str) -> PathBuf {
        let f = self.t.tmp.join(name);
        let o = self.t.run(self.t.tool("mkfifo"), &[f.to_str().unwrap()]);
        assert_eq!(o.status, 0, "{}", o.output);
        f
    }
}

/// A line to a fixture's FIFO (`echo ... >&7`)
pub fn say(w: &mut std::fs::File, line: &str) {
    use std::io::Write;
    w.write_all(format!("{line}\n").as_bytes()).unwrap();
    w.flush().unwrap();
}

/// Opens a FIFO for writing, as `exec 7>"$fifo"` does: it waits for the
/// reader, here for at most 20 s (a fixture that never came is a failure,
/// not a hang).
pub fn open_fifo(f: &Path) -> std::fs::File {
    for _ in 0..200 {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK: ENXIO until the reader is there
        if let Ok(w) = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(f) {
            // back to blocking writes
            use std::os::fd::AsRawFd;
            unsafe {
                let fl = libc::fcntl(w.as_raw_fd(), libc::F_GETFL);
                libc::fcntl(w.as_raw_fd(), libc::F_SETFL, fl & !libc::O_NONBLOCK);
            }
            return w;
        }
        sleep(0.1);
    }
    panic!("no reader for {}", f.display());
}

/// start_argv <agent> on|off [<record line>]: what `pulsar agent run
/// <agent> --tmux` hands the pane, from a start in a folder of its own (its
/// own sessions' records, scratch, sandbox homes and Claude config, and a
/// tmux stand-in that keeps the pane's argv and runs nothing). `home`: the
/// HOME it runs with, else the case's.
pub fn start_argv(t: &Ctx, home: Option<&Path>, agent: &str, sandbox: bool, rec_line: Option<&str>) -> Vec<String> {
    let d = t.tmp.join(format!("start.{}", N.fetch_add(1, Ordering::SeqCst)));
    for s in ["bin", "rec", "proj"] {
        mkdir(d.join(s));
    }
    write_exec(
        d.join("bin/tmux"),
        "#!/bin/sh\ncase \" $* \" in\n  *\" has-session \"*) exit 1 ;;\n  *\" new-session \"*) for a; do case \"$a\" in PULSAR_PANE_ARGV=*) cp \"${a#PULSAR_PANE_ARGV=}\" \"${0%/bin/tmux}/argv\" ;; esac; done ;;\nesac\nexit 0\n",
    );
    if let Some(l) = rec_line {
        write(d.join("rec/s.session"), &format!("agent={agent}\ndir={}\n{l}\n", d.join("proj").display()));
    }
    let mode = if sandbox { "--sandbox" } else { "--no-sandbox" };
    let mut c = t.cmd(&t.pulsar, &["agent", "run", agent, mode, "--tmux", "s"]);
    for k in ["TMUX", "PULSAR_SESSION_RECORD", "PULSAR_TTY", "XDG_STATE_HOME", "XDG_DATA_HOME"] {
        c.env_remove(k);
    }
    c.env("PATH", format!("{}:{}", d.join("bin").display(), t.path()));
    c.env("CLAUDE_CONFIG_DIR", d.join("claude"));
    c.env("PULSAR_AGENT_SESSIONS", d.join("rec"));
    c.env("PULSAR_AGENT_SCRATCH", d.join("scratch"));
    c.env("PULSAR_SANDBOX_HOMES", d.join("sbx"));
    c.env("PULSAR_AGENT_TMUX_CONF", "/dev/null");
    if let Some(h) = home {
        c.env("HOME", h);
    }
    c.current_dir(d.join("proj"));
    let o = t.run_cmd(c);
    assert_eq!(o.status, 0, "the start of {agent}: {}", o.output);
    let raw = std::fs::read(d.join("argv")).unwrap_or_else(|_| panic!("the start of {agent} started no pane: {}", o.output));
    let mut v: Vec<String> = raw.split(|b| *b == 0).map(|x| String::from_utf8_lossy(x).into_owned()).collect();
    if v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    v
}

/// claude_settings <id> [on|off]: the --settings Pulsar gives Claude, from a
/// start of the session that holds that conversation
pub fn claude_settings(t: &Ctx, home: Option<&Path>, id: &str, sandbox: bool) -> serde_json::Value {
    let a = start_argv(t, home, "claude", sandbox, Some(&format!("id={id}")));
    let i = a.iter().position(|x| x == "--settings").unwrap_or_else(|| panic!("no --settings in the start: {}", a.join(" ")));
    serde_json::from_str(&a[i + 1]).expect("--settings is JSON")
}

/// stop_hook <id> [<event>]: Claude's hook command for that event
pub fn stop_hook(t: &Ctx, home: Option<&Path>, id: &str, event: &str) -> String {
    let s = claude_settings(t, home, id, false);
    s["hooks"][event][0]["hooks"][0]["command"].as_str().unwrap_or_else(|| panic!("no {event} hook: {s}")).to_string()
}

/// agy_hook [<event>]: agy's hook command, as Pulsar installs it in
/// ~/.gemini/config/hooks.json (the case's HOME)
pub fn agy_hook(t: &Ctx, home: &Path, event: &str) -> String {
    start_argv(t, Some(home), "agy", false, None);
    let v: serde_json::Value = serde_json::from_str(&read(home.join(".gemini/config/hooks.json"))).unwrap();
    v["pulsar"][event][0]["command"].as_str().unwrap_or_else(|| panic!("no {event} in agy's hooks: {v}")).to_string()
}

/// `printf input | env ... sh -c cmd`: its stdout, its stderr too when
/// `both`, and its status
pub fn sh_c(t: &Ctx, cmd: &str, input: &str, set: &[(&str, &str)], unset: &[&str], both: bool) -> Out {
    let f = t.tmp.join(format!(".stdin.{}", N.fetch_add(1, Ordering::SeqCst)));
    write(&f, input);
    let mut c = t.cmd(t.tool("sh"), &["-c", cmd]);
    for (k, v) in set {
        c.env(k, v);
    }
    for k in unset {
        c.env_remove(k);
    }
    c.stdin(std::fs::File::open(&f).unwrap());
    if both {
        t.run_cmd(c)
    } else {
        t.run_stdout(c)
    }
}
