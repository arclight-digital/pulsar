//! agent run --tmux and agent attach (src/tmux.rs): the binary run as a
//! program, as tests/pulsar.bats runs the CLI, each case named after the
//! bats case it stands for. The PATH is a folder of stand-ins and a folder
//! of links to exactly the harmless tools the commands use, never /usr/bin
//! or /bin. tmux is tests/pulsar.bats's tmux_env stand-in (a session is a
//! file in $TMUX_LIVE, every call logged to $TMUX_CALLS), with the Agents
//! app's view answered too (its bindings, and its grouped session).
//! No jq: agent_alert_settings' program runs in the CLI, and the tests
//! read the settings the agent was handed. The toolchain image has no git, so a
//! session's folder is in no repository here (the bats cases cover the
//! snapshots and worktrees). Every child runs with no core dumps, and as
//! nobody (65534) when the tests run as root: these commands refuse root.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");

/// The harmless tools the commands and the stand-ins run.
const TOOLS: &[&str] = &[
    "sh", "bash", "cat", "sed", "head", "tail", "mkdir", "mv", "rm", "chmod", "date", "env", "stat", "realpath", "awk",
    "od", "tr", "cut", "grep", "touch", "true", "false", "sort", "basename", "dirname", "flock", "mktemp", "sleep",
    "python3", "timeout", "id", "getent", "tput",
];

/// tests/pulsar.bats's tmux_env stand-in for tmux, and the view's calls.
const TMUX: &str = r#"#!/bin/bash
{ printf '%s\n' "$@"; echo ---; } >> "$TMUX_CALLS"
[ "$1" = -L ] && [ "$2" = pulsar-agents ] || { echo "wrong server: $1 $2" >&2; exit 9; }
shift 2
[ "$1" != -f ] || shift 2
cmd=$1; shift
target() { while [ $# -gt 0 ]; do [ "$1" != -t ] || { printf '%s' "${2#=}"; return; }; shift; done; }
case "$cmd" in
    has-session) [ -e "${TMUX_LIVE}/$(target "$@")" ] ;;
    new-session)   # TMUX_NEW_FAIL: refuse it; TMUX_NEW_DELAY: take that long
        [ "$1" != -t ] || { echo viewing; exit 0; }   # the app's view, grouped with the session
        [ -z "${TMUX_NEW_FAIL:-}" ] || exit 1
        [ -z "${TMUX_NEW_DELAY:-}" ] || sleep "$TMUX_NEW_DELAY"
        argvf=""
        while [ "$1" != -- ]; do
            [ "$1" != -s ] || s=$2; [ "$1" != -c ] || c=$2
            case "$1:${2:-}" in -e:PULSAR_PANE_ARGV=*) argvf=${2#PULSAR_PANE_ARGV=} ;; esac
            shift
        done; shift
        if [ -n "$argvf" ]; then mapfile -d '' -t more < "$argvf"; rm -f "$argvf"; set -- "$@" "${more[@]}"; fi
        ( set -C; : > "${TMUX_LIVE}/${s}" ) 2>/dev/null || { echo "duplicate session: ${s}" >&2; exit 1; }
        printf '%s\n' "$c" "$@" > "${TMUX_LIVE}/${s}"
        printf '%s\0' "$@" > "${TMUX_LIVE}/.${s}.argv" ;;
    kill-session) rm "${TMUX_LIVE}/$(target "$@")" ;;
    list-sessions)
        fmt=; while [ $# -gt 0 ]; do [ "$1" != -F ] || fmt=$2; shift; done
        for f in "$TMUX_LIVE"/*; do
            [ -e "$f" ] || continue; n=${f##*/}
            case "$fmt" in
                '#{session_name}') printf '%s\n' "$n" ;;
                *session_last_attached*)
                    printf '%s\t%s\t%s\n' "$(cat "${TMUX_LIVE}/.${n}.attached" 2>/dev/null || echo 0)" \
                        "$(stat -c %Y "$f")" "$n" ;;
                *)  printf '%s\t%s\t%s\n' "$n" "$(stat -c %Y "$f")" "$(sed -n 2p "${TMUX_LIVE}/.${n}.opt" 2>/dev/null)" ;;
            esac
        done ;;
    attach-session|switch-client)
        echo "tmux-env=${TMUX-unset}" >> "$TMUX_CALLS"; t=$(target "$@")
        c=$(( $(cat "${TMUX_LIVE}/.clock" 2>/dev/null || echo 1000) + 1 ))
        echo "$c" > "${TMUX_LIVE}/.clock"; echo "$c" > "${TMUX_LIVE}/.${t}.attached"
        echo "attached ${t}" ;;
    set-hook) ;;
    bind|set) [ -z "${TMUX_BIND_FAIL:-}" ] || exit 1 ;;
    *) exit 9 ;;
esac
"#;

static N: AtomicU32 = AtomicU32::new(0);

fn root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

struct T {
    dir: PathBuf,
    as_user: bool,
    env: Vec<(String, String)>,
    cwd: PathBuf,
}

struct R {
    status: i32,
    out: String,
    err: String,
}

impl R {
    fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
}

fn write_exe(p: &Path, body: &str) {
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

impl T {
    fn new() -> T {
        let dir = std::env::temp_dir()
            .join(format!("pulsar-tmux-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "home/code/proj", "live", "tmp"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let cwd = dir.join("home/code/proj");
        let t = T { dir, as_user: root(), env: Vec::new(), cwd };
        t.stub("tmux", TMUX);
        fs::write(t.p("agents-tmux.conf"), "").unwrap();
        fs::write(t.p("calls"), "").unwrap();
        t
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }

    fn stub(&self, name: &str, body: &str) {
        write_exe(&self.p("stub").join(name), body);
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    fn unset(&mut self, k: &str) {
        self.env.retain(|(a, _)| a != k);
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    fn proj(&self) -> String {
        self.s("home/code/proj")
    }

    fn rec(&self, n: &str) -> String {
        self.read(&format!("home/.local/state/pulsar/agents/{n}.session"))
    }

    fn rec_id(&self, n: &str) -> String {
        self.rec(n).lines().find_map(|l| l.strip_prefix("id=")).unwrap_or("").to_string()
    }

    /// the pane command of a live session, one argument a line (its folder first)
    fn pane(&self, n: &str) -> Vec<String> {
        self.read(&format!("live/{n}")).lines().map(String::from).collect()
    }

    /// the pane's exact argv, NUL-separated as the stand-in kept it
    /// the --settings JSON the agent was handed
    fn settings(&self, n: &str) -> serde_json::Value {
        let p = self.argv(n);
        let i = p.iter().position(|a| a == "--settings").expect("no --settings in the pane");
        serde_json::from_str(&p[i + 1]).expect("the --settings are JSON")
    }

    /// what is at a JSON pointer in them: a text as it is, anything else as JSON
    fn setting(&self, n: &str, pointer: &str) -> String {
        match self.settings(n).pointer(pointer) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => panic!("nothing at {pointer}"),
        }
    }

    /// the events the settings have hooks for, in order
    fn hooked(&self, n: &str) -> String {
        let v = self.settings(n);
        let mut k: Vec<&str> = v["hooks"].as_object().unwrap().keys().map(String::as_str).collect();
        k.sort();
        k.join(" ")
    }

    fn argv(&self, n: &str) -> Vec<String> {
        let b = fs::read(self.p(&format!("live/.{n}.argv"))).unwrap_or_default();
        b.split(|&c| c == 0).filter(|x| !x.is_empty()).map(|x| String::from_utf8_lossy(x).into_owned()).collect()
    }

    /// what the agent itself is handed: the pane's argv after the -- that
    /// `agent run` ends its own options with; the --settings JSON as {settings}
    fn agent_args(&self, n: &str) -> String {
        let p = self.argv(n);
        let i = p.iter().position(|a| a == "--").expect("no -- in the pane");
        let mut out = Vec::new();
        let mut prev = "";
        for a in &p[i + 1..] {
            out.push(if prev == "--settings" { "{settings}".to_string() } else { a.clone() });
            prev = a;
        }
        out.join(" ")
    }

    fn calls(&self) -> String {
        self.read("calls")
    }

    fn kill(&self, n: &str) {
        let _ = fs::remove_file(self.p(&format!("live/{n}")));
    }

    /// nobody owns the test's folder, when the commands run as nobody
    fn own(&self) {
        if !self.as_user {
            return;
        }
        fn walk(p: &Path) {
            let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
            unsafe { libc::lchown(c.as_ptr(), 65534, 65534) };
            if p.is_dir() && !p.is_symlink() {
                for e in fs::read_dir(p).unwrap().flatten() {
                    if e.file_name() != "tools" {
                        walk(&e.path());
                    }
                }
            }
        }
        walk(&self.dir);
    }

    fn cmd(&self, prog: &str, args: &[&str]) -> Command {
        self.own();
        let mut c = Command::new(prog);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        c.env("TMPDIR", self.s("tmp"));
        c.env("XDG_RUNTIME_DIR", self.s("tmp"));
        c.env("PULSAR_AGENT_SCRATCH", self.s("scratch"));
        c.env("PULSAR_AGENT_TMUX_CONF", self.s("agents-tmux.conf"));
        c.env("TMUX_LIVE", self.s("live"));
        c.env("TMUX_CALLS", self.s("calls"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.cwd);
        let user = self.as_user;
        unsafe {
            c.pre_exec(move || {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                if user
                    && (libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(65534) != 0 || libc::setuid(65534) != 0)
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        c
    }

    fn out(&self, mut c: Command) -> R {
        let o = c.stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn run(&self, args: &[&str]) -> R {
        self.out(self.cmd(BIN, args))
    }

    /// on a terminal: python's pty gives it one, as the bats case does
    fn run_pty(&self, args: &[&str]) -> R {
        let mut a = vec!["-c", "import pty,sys; pty.spawn(sys.argv[1:])", BIN];
        a.extend_from_slice(args);
        let py = self.s("tools/python3");
        self.out(self.cmd(&py, &a))
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.iter().map(|p| p.len()).collect::<Vec<_>>() == [8, 4, 4, 4, 12]
        && s.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[test]
fn agent_run_tmux_a_new_session_pins_a_fresh_conversation_in_this_folder_on_the_agents_server() {
    let t = T::new();
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--", "--model", "opus"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("work is running; attach with: pulsar agent attach work"), "{}", r.all());
    let id = t.rec_id("work");
    assert!(is_uuid(&id), "id: {id}");
    let rec = t.rec("work");
    assert!(rec.lines().any(|l| l == "agent=claude"), "{rec}");
    assert!(rec.lines().any(|l| l == format!("dir={}", t.proj())), "{rec}");
    assert!(rec.lines().any(|l| l == "sandbox=off"), "{rec}");
    // the pane runs pulsar agent run itself, mode decided up front, the
    // conversation pinned, the user's own arguments after it, and nothing else
    let p = t.argv("work");
    let real = fs::canonicalize(BIN).unwrap().to_string_lossy().into_owned();
    assert_eq!(p[..3], ["bash".to_string(), "-c".into(), p[2].clone()]);
    assert_eq!(p[3..10].join(" "), format!("claude {real} agent run claude --no-sandbox --"), "{p:?}");
    assert_eq!(t.agent_args("work"), format!("--session-id {id} --settings {{settings}} --model opus"));
    assert_eq!(t.pane("work")[0], t.proj());
    // the pane's own environment: the record, the scratch folder, the argv file
    let calls = t.calls();
    assert!(calls.lines().any(|l| l == t.s("agents-tmux.conf")), "{calls}");
    assert!(calls.contains(&format!("PULSAR_SESSION_RECORD={}/work.session\n", t.s("home/.local/state/pulsar/agents"))));
    assert!(calls.contains(&format!("PULSAR_SCRATCH={}/work\n", t.s("scratch"))), "{calls}");
    assert!(t.p("scratch/work").is_dir());
    assert_eq!(fs::metadata(t.p("scratch/work")).unwrap().permissions().mode() & 0o777, 0o700);
    // no repository here: said, and nothing to undo to
    assert!(r.err.contains(" is not in a git repository, so pulsar agent undo has nothing to go back to"), "{}", r.err);
    // the hooks: the bell's, through this CLI
    assert!(calls.contains("set-hook\n-g\nalert-bell\n"), "{calls}");
    let bell = calls.split("alert-bell\n").nth(1).unwrap().lines().next().unwrap();
    assert!(bell.starts_with("if-shell -F '#{!:#{m:*~*,#{session_name}}}' 'run-shell -b "), "{bell}");
    assert!(bell.contains(&real) && bell.ends_with(" agent notify #{session_name}'\"'\"''"), "{bell}");
}

#[test]
fn agent_notify_claudes_hooks_ring_the_bell_on_its_own_terminal_say_why_in_a_file_and_stay_quiet_to_claude() {
    let t = T::new();
    let r = t.run(&["agent", "run", "claude", "--tmux", "work"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let id = t.rec_id("work");
    // the settings Claude is handed: its hooks, word for word
    let c = t.setting("work", "/hooks/Notification/0/hooks/0/command");
    let v = t.settings("work");
    assert_eq!(v["hooks"]["Notification"], serde_json::json!([{"hooks": [{"type": "command", "command": c}]}]));
    assert_eq!(
        c,
        format!(
            r#"d="$HOME/.local/state/pulsar/agent-alerts"; mkdir -p "$d" && cat > "$d/{id}.json"; printf "\a" 2>/dev/null > "/proc/${{CLAUDE_PID:-$PPID}}/fd/1"; exit 0"#
        )
    );
    // Stop takes the mail Automatic delivery leaves, then does as Notification
    let s = t.setting("work", "/hooks/Stop/0/hooks/0/command");
    assert_eq!(
        s,
        format!(r#"m="$HOME/.local/state/pulsar/agent-alerts/{id}.mail"; [ -f "$m" ] && mv -f "$m" "$m.taken" 2>/dev/null && head -n 1 "$m.taken"; {c}"#)
    );
    let w = t.setting("work", "/hooks/Stop/1/hooks/0/command");
    assert!(w.contains("while [ $i -lt 3600 ]; do"), "{w}");
    assert_eq!(t.setting("work", "/hooks/Stop/1/hooks/0/timeout"), "3660");
    let a = t.setting("work", "/hooks/PostToolUse/0/hooks/0/command");
    assert!(a.starts_with(r#"grep -Eq "\"hook_event_name\" *: *\"(Notification|PermissionRequest)\"" "#), "{a}");
    assert!(a.contains(r#"echo "{\"hook_event_name\":\"PostToolUse\"}""#), "{a}");
    let waiter = &v["hooks"]["Stop"][1]["hooks"][0];
    assert_eq!(serde_json::json!([waiter["async"], waiter["asyncRewake"], waiter["rewakeSummary"]]), serde_json::json!([true, true, "Message via Pulsar"]));
    // the session's start records the conversation id and starts the same waiter
    assert_eq!(
        v["hooks"]["SessionStart"],
        serde_json::json!([{"hooks": [{"type": "command", "command": c}]}, {"hooks": [waiter]}])
    );
    assert_eq!(t.hooked("work"), "Notification PermissionRequest PostToolUse PostToolUseFailure SessionStart Stop StopFailure UserPromptSubmit");
    // the hooks reach Claude whole, as one argument
    assert_eq!(t.agent_args("work"), format!("--session-id {id} --settings {{settings}}"));
}

#[test]
fn agent_notify_a_sandboxed_claudes_hooks_take_no_mail() {
    let mut t = T::new();
    t.set("PULSAR_MAIL_WAIT_TICKS", "010");
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--sandbox"]);
    assert_eq!(r.status, 0, "{}", r.all());
    // sandboxed: Stop, SessionStart, the prompt, the tool and Notification; no waiter, no mail
    assert_eq!(t.hooked("work"), "Notification PermissionRequest PostToolUse PostToolUseFailure SessionStart Stop StopFailure UserPromptSubmit");
    let v = t.settings("work");
    assert_eq!(v["hooks"]["Stop"].as_array().map(Vec::len), Some(1));
    assert_eq!(v["hooks"]["Stop"], v["hooks"]["Notification"]);
    assert_eq!(v["hooks"]["SessionStart"], v["hooks"]["Notification"]);
    assert!(!v.to_string().contains(".mail"));
    assert!(t.argv("work").iter().any(|x| x == "--sandbox"));
    // unsandboxed, a waiting time of 010 is ten, and is in the hook as written
    t.kill("work");
    let r = t.run(&["agent", "run", "claude", "--tmux", "w2", "--no-sandbox"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(t.setting("w2", "/hooks/Stop/1/hooks/0/command").contains("while [ $i -lt 010 ]; do"));
    assert_eq!(t.setting("w2", "/hooks/Stop/1/hooks/0/timeout"), "70");
}

#[test]
fn agent_notify_the_users_own_settings_wins_and_says_what_it_costs() {
    let t = T::new();
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--", "--settings", "mine.json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.err.contains("your --settings replaces the hooks that notify you when work waits"), "{}", r.err);
    assert!(!t.pane("work").iter().any(|l| l.contains("hooks")));
    assert!(t.pane("work").iter().any(|l| l == "mine.json"));
    assert_eq!(t.argv("work").iter().filter(|a| *a == "--settings").count(), 1);
}

#[test]
fn agent_run_tmux_a_session_that_died_comes_back_on_its_own_conversation_in_its_own_folder() {
    let mut t = T::new();
    t.run(&["agent", "run", "claude", "--tmux", "work"]);
    let id = t.rec_id("work");
    t.kill("work");
    // never used: Claude has not written it, so it is started, not resumed
    t.run(&["agent", "run", "claude", "--tmux", "work"]);
    let pane = t.pane("work");
    assert!(pane.iter().any(|l| l == "--session-id") && pane.iter().any(|l| *l == id), "{pane:?}");
    t.kill("work");
    let d = t.p("home/.claude/projects/-code-proj");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join(format!("{id}.jsonl")), "").unwrap();
    t.cwd = t.p("home");
    let r = t.run(&["agent", "run", "claude", "--tmux", "work"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let pane = t.pane("work");
    assert!(pane.iter().any(|l| l == "--resume") && pane.iter().any(|l| *l == id), "{pane:?}");
    assert!(!pane.iter().any(|l| l == "--session-id"), "both --resume and --session-id");
    assert_eq!(pane[0], t.proj());
    // if Claude moved on via /clear while the session ran and hooks missed it,
    // resuming follows derived-from transcripts to the newest one in this home
    t.kill("work");
    let mid = "11111111-2222-3333-4444-555555555555";
    let cleared = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let old_f = d.join(format!("{id}.jsonl"));
    let mid_f = d.join(format!("{mid}.jsonl"));
    let cleared_f = d.join(format!("{cleared}.jsonl"));
    fs::write(&mid_f, format!("{{\"type\":\"derived-from\",\"sessions\":[{{\"type\":\"claude_code_session\",\"id\":\"{id}\",\"via\":\"clear\"}}]}}\n")).unwrap();
    fs::write(&cleared_f, format!("{{\"type\":\"derived-from\",\"sessions\":[{{\"type\":\"claude_code_session\",\"id\":\"{mid}\",\"via\":\"clear\"}}]}}\n")).unwrap();
    let set_t = |p: &Path, secs: i64| {
        let ts = [libc::timespec { tv_sec: secs, tv_nsec: 0 }, libc::timespec { tv_sec: secs, tv_nsec: 0 }];
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), 0) }, 0);
    };
    let now_s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    set_t(&old_f, now_s - 300);
    set_t(&mid_f, now_s - 200);
    set_t(&cleared_f, now_s - 100);
    let r = t.run(&["agent", "run", "claude", "--tmux", "work"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let pane = t.pane("work");
    assert!(pane.iter().any(|l| l == "--resume") && pane.iter().any(|l| *l == cleared), "{pane:?}");
    assert_eq!(t.rec_id("work"), cleared);
    // a sandboxed start of it can't reach that conversation: a new one, said
    t.kill("work");
    t.set("PULSAR_SANDBOX_HOMES", &t.s("sb"));
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--sandbox"]);
    assert!(r.err.contains("note: work's conversation was unsandboxed; this start is sandboxed, so it begins a new one"), "{}", r.err);
    assert_ne!(t.rec_id("work"), cleared);
}

#[test]
fn agent_run_tmux_a_running_session_is_attached_to_never_started_twice() {
    let t = T::new();
    t.run(&["agent", "run", "claude", "--tmux", "work"]);
    fs::write(t.p("calls"), "").unwrap();
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--", "more"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(!t.calls().lines().any(|l| l == "new-session"), "started twice");
    assert!(r.err.contains("note: work is already running; the arguments after -- were not used"), "{}", r.err);
    let r = t.run(&["agent", "run", "codex", "--tmux", "work"]);
    assert_ne!(r.status, 0);
    assert!(r.err.contains("work is running claude, not codex"), "{}", r.err);
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--new"]);
    assert_ne!(r.status, 0);
    assert!(r.err.contains("end it first (pulsar agent sessions --kill work)"), "{}", r.err);
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--dir", &t.s("home")]);
    assert_ne!(r.status, 0);
    assert!(r.err.contains(&format!("work is running in {}, not {}", t.proj(), t.s("home"))), "{}", r.err);
}

#[test]
fn agent_run_tmux_on_a_terminal_it_attaches_and_from_inside_the_agents_server_it_switches() {
    let mut t = T::new();
    t.run(&["agent", "run", "claude", "--tmux", "work"]);
    let r = t.run_pty(&["agent", "run", "claude", "--tmux", "work"]);
    assert!(r.out.contains("attached work"), "{}", r.all());
    assert!(t.calls().lines().any(|l| l == "attach-session"));
    t.set("TMUX", "/tmp/tmux-1/pulsar-agents,1,0");
    t.run_pty(&["agent", "run", "claude", "--tmux", "work"]);
    assert!(t.calls().lines().any(|l| l == "switch-client"));
    // another tmux: attach, nested, with TMUX unset so tmux allows it
    fs::write(t.p("calls"), "").unwrap();
    t.set("TMUX", "/tmp/tmux-1/default,1,0");
    t.run_pty(&["agent", "run", "claude", "--tmux", "work"]);
    assert!(t.calls().lines().any(|l| l == "attach-session"));
    assert!(t.calls().lines().any(|l| l == "tmux-env=unset"), "{}", t.calls());
}

#[test]
fn agent_run_tmux_new_is_a_new_conversation_the_old_folder_and_claudes_own_picks_are_refused() {
    let t = T::new();
    t.run(&["agent", "run", "claude", "--tmux", "work"]);
    let id = t.rec_id("work");
    t.kill("work");
    let home = t.s("home");
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--dir", &home]);
    assert_ne!(r.status, 0);
    assert!(r.err.contains(&format!("work's conversation is in {}; --new starts a fresh one in {home}", t.proj())), "{}", r.err);
    for a in ["--continue", "-c", "--resume=x", "--session-id", "--fork-session", "-r"] {
        let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--", a]);
        assert_ne!(r.status, 0, "{a} was let through");
        assert!(r.err.contains(&format!("--tmux picks the conversation itself; drop {a}")), "{}", r.err);
    }
    assert!(!t.p("live/work").exists());
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--new", "--dir", &home]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_ne!(t.rec_id("work"), id);
    assert_eq!(t.pane("work")[0], home);
    assert!(t.pane("work").iter().any(|l| *l == t.rec_id("work")));
    // a folder that isn't one: bash's emptied ${dir} in the words
    t.kill("work");
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--new", "--dir", &t.s("nope")]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: not a folder: \n"));
}

#[test]
fn agent_run_tmux_names_tmux_cannot_hold_and_new_or_dir_without_tmux_are_refused() {
    let t = T::new();
    for n in ["a.b", "a:b", "a b", "", "-a", "--x"] {
        let r = t.run(&["agent", "run", "claude", "--tmux", n]);
        assert_ne!(r.status, 0, "'{n}' accepted");
        assert!(r.err.contains("a session name is letters, digits, - and _"), "{n}: {}", r.err);
    }
    let r = t.run(&["agent", "run", "claude", "--tmux=a.b"]);
    assert_eq!(r.err, "pulsar: a session name is letters, digits, - and _, and does not start with - (got: 'a.b')\n");
    let r = t.run(&["agent", "run", "claude", "--new"]);
    assert!(r.err.contains("--new, --dir and --worktree go with --tmux <session>"));
    let r = t.run(&["agent", "run", "claude", "--dir", &t.proj()]);
    assert!(r.err.contains("--new, --dir and --worktree go with --tmux <session>"));
    assert_eq!(t.calls(), "");
    assert!(!t.p("home/.local/state/pulsar/agents").exists());
}

#[test]
fn agent_run_tmux_a_start_tmux_refuses_leaves_the_record_and_the_snapshots_as_they_were() {
    let mut t = T::new();
    t.run(&["agent", "run", "claude", "--tmux", "work"]);
    t.kill("work");
    let rec = t.rec("work");
    t.set("TMUX_NEW_FAIL", "1");
    let r = t.run(&["agent", "run", "claude", "--tmux", "work", "--new"]);
    assert_eq!(r.status, 1);
    assert!(r.err.contains("tmux could not start work"), "{}", r.err);
    assert_eq!(t.rec("work"), rec);
    let r = t.run(&["agent", "run", "claude", "--tmux", "other"]);
    assert_ne!(r.status, 0);
    assert!(!t.p("home/.local/state/pulsar/agents/other.session").exists());
    // and its argv file is gone with it
    let left: Vec<_> = fs::read_dir(t.p("home/.local/state/pulsar/agents"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".argv."))
        .collect();
    assert!(left.is_empty());
}

#[test]
fn agent_run_tmux_two_starts_of_one_name_at_once_one_starts_it_the_other_finds_it_running() {
    let mut t = T::new();
    t.set("TMUX_NEW_DELAY", "2");
    let mut first = t.cmd(BIN, &["agent", "run", "claude", "--tmux", "work"]);
    let child = first.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    for _ in 0..100 {
        if t.calls().lines().any(|l| l == "new-session") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(t.calls().lines().any(|l| l == "new-session"), "the first never got to tmux");
    t.unset("TMUX_NEW_DELAY");
    let r = t.run(&["agent", "run", "claude", "--tmux", "work"]);
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success(), "the first: {}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(r.status, 0, "the second: {}", r.all());
    assert!(r.out.contains("work is running; attach with"), "{}", r.all());
    assert_eq!(t.calls().lines().filter(|l| *l == "new-session").count(), 1);
    let id = t.rec_id("work");
    assert_eq!(t.pane("work").iter().filter(|l| **l == id).count(), 1);
}

#[test]
fn agent_run_tmux_an_agent_that_cannot_resume_gets_the_session_and_is_told_it_starts_fresh() {
    let t = T::new();
    let r = t.run(&["agent", "run", "gemini", "--tmux", "gm"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(!r.err.contains("new gemini conversation"));
    assert!(!t.pane("gm").iter().any(|l| l == "--session-id"));
    assert_eq!(t.pane("gm").last().unwrap(), "--");
    t.kill("gm");
    let r = t.run(&["agent", "run", "gemini", "--tmux", "gm"]);
    assert!(r.err.contains("gm comes back as a new gemini conversation; gemini cannot resume the one it had"), "{}", r.err);
}

#[test]
fn agent_run_tmux_opencode_agy_and_codex_come_back_on_their_own_conversation() {
    let t = T::new();
    t.run(&["agent", "run", "opencode", "--tmux", "oc"]);
    let oid = t.rec_id("oc");
    assert!(oid.len() == 28 && oid.starts_with("ses_") && oid[4..].bytes().all(|b| b.is_ascii_hexdigit()), "id: {oid}");
    assert_eq!(t.agent_args("oc"), format!("--session {oid}"));
    t.kill("oc");
    let r = t.run(&["agent", "run", "opencode", "--tmux", "oc"]);
    assert!(!r.err.contains("new opencode conversation"), "{}", r.err);
    assert_eq!(t.agent_args("oc"), format!("--session {oid}"));
    t.kill("oc");
    t.run(&["agent", "run", "opencode", "--tmux", "oc", "--new"]);
    assert_ne!(t.rec_id("oc"), oid, "--new kept {oid}");
    for a in ["-s", "--session=x", "--fork", "-c"] {
        let r = t.run(&["agent", "run", "opencode", "--tmux", "oc2", "--", a]);
        assert!(r.err.contains(&format!("--tmux picks the conversation itself; drop {a}")), "{a}: {}", r.err);
    }
    // codex: its last conversation in the folder, on a restart only; its
    // notify is the user's here, so Pulsar adds none
    fs::create_dir_all(t.p("home/.codex")).unwrap();
    fs::write(t.p("home/.codex/config.toml"), "notify = [\"mine\"]\n").unwrap();
    let says = r#"-c tui.terminal_title=["status"] -c tui.notifications=["approval-requested","plan-mode-prompt"] -c tui.notification_method="osc9" -c tui.notification_condition="always""#;
    t.run(&["agent", "run", "codex", "--tmux", "cx"]);
    assert_eq!(t.agent_args("cx"), says);
    t.kill("cx");
    // nor its own title or notices over the user's
    fs::write(t.p("home/.codex/config.toml"), "notify = [\"mine\"]\n[tui]\nterminal_title = [\"project\"]\n").unwrap();
    t.run(&["agent", "run", "codex", "--tmux", "cx"]);
    assert_eq!(t.agent_args("cx"), "resume --last");
    t.kill("cx");
    t.run(&["agent", "run", "codex", "--tmux", "cx", "--new"]);
    assert_eq!(t.agent_args("cx"), "");
    t.kill("cx");
    t.run(&["agent", "run", "codex", "--tmux", "cx"]);
    assert_eq!(t.agent_args("cx"), "resume --last");
    let r = t.run(&["agent", "run", "codex", "--tmux", "cx2", "--", "resume"]);
    assert!(r.err.contains("--tmux picks the conversation itself; drop resume"), "{}", r.err);
    // without a notify of the user's, its turn-end program rings the bell
    fs::remove_file(t.p("home/.codex/config.toml")).unwrap();
    t.kill("cx");
    t.run(&["agent", "run", "codex", "--tmux", "cx"]);
    let a = t.agent_args("cx");
    assert!(a.starts_with("-c notify=['sh','-c','") && a.ends_with(" resume --last"), "{a}");
    // agy: -c on a restart, with no conversation learned
    t.run(&["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(t.agent_args("ag"), "");
    assert!(t.rec("ag").lines().any(|l| l == "agy_before=none"), "{}", t.rec("ag"));
    t.kill("ag");
    t.run(&["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(t.agent_args("ag"), "-c");
}

#[test]
fn agent_run_tmux_prompt_a_new_session_starts_on_that_message_in_each_agents_own_way_a_restart_does_not_send_it_again() {
    let t = T::new();
    t.run(&["agent", "run", "claude", "--tmux", "c1", "--prompt", "hello; there", "--", "--settings", "s.json"]);
    assert_eq!(t.agent_args("c1"), format!("--session-id {} --settings {{settings}} hello; there", t.rec_id("c1")));
    assert_eq!(t.argv("c1").last().unwrap(), "hello; there");
    assert!(t.argv("c1").iter().any(|a| a == "s.json"));
    t.run(&["agent", "run", "opencode", "--tmux", "o1", "--prompt", "hi"]);
    assert!(t.agent_args("o1").ends_with(" --prompt hi"), "{}", t.agent_args("o1"));
    t.run(&["agent", "run", "agy", "--tmux", "a1", "--prompt", "hi"]);
    assert_eq!(t.agent_args("a1"), "-i hi");
    let r = t.run(&["agent", "run", "aider", "--tmux", "d1", "--prompt", "hi"]);
    assert!(r.err.contains("note: aider takes no first message from Pulsar; type it in the session"), "{}", r.err);
    t.kill("o1");
    let r = t.run(&["agent", "run", "opencode", "--tmux", "o1", "--prompt", "again"]);
    assert!(r.err.contains("note: o1 picks up where it was, so --prompt was not sent; type it in the session"), "{}", r.err);
    assert!(!t.agent_args("o1").contains("again"));
    // the title is kept across starts, a newline made a space
    t.kill("o1");
    t.run(&["agent", "run", "opencode", "--tmux", "o1", "--title", "a\nb"]);
    assert!(t.rec("o1").lines().any(|l| l == "title=a b"), "{}", t.rec("o1"));
    t.kill("o1");
    t.run(&["agent", "run", "opencode", "--tmux", "o1"]);
    assert!(t.rec("o1").lines().any(|l| l == "title=a b"), "{}", t.rec("o1"));
}

#[test]
fn agent_attach_by_name_onto_a_running_session_and_alone_onto_the_one_you_were_on_last() {
    let t = T::new();
    let r = t.run(&["agent", "attach"]);
    assert_ne!(r.status, 0);
    assert!(r.err.contains("no agent session is running"), "{}", r.all());
    t.run(&["agent", "run", "claude", "--tmux", "one"]);
    t.run(&["agent", "run", "claude", "--tmux", "two"]);
    // one started last; none attached yet, so alone it is the one
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    fs::File::options().write(true).open(t.p("live/one")).unwrap().set_modified(later).unwrap();
    let r = t.run(&["agent", "attach"]);
    assert!(r.out.contains("one is running; attach with: pulsar agent attach one"), "{}", r.all());
    fs::write(t.p("calls"), "").unwrap();
    let r = t.run_pty(&["agent", "attach", "one"]);
    assert!(r.out.contains("attached one"), "{}", r.all());
    assert!(!t.calls().lines().any(|l| l == "new-session"), "started again");
    let r = t.run_pty(&["agent", "attach", "two"]);
    assert!(r.out.contains("attached two"), "{}", r.all());
    let r = t.run_pty(&["agent", "attach"]);
    assert!(r.out.contains("attached two"), "{}", r.all());
    t.run_pty(&["agent", "attach", "one"]);
    let r = t.run_pty(&["agent", "attach"]);
    assert!(r.out.contains("attached one"), "{}", r.all());
    let r = t.run(&["agent", "attach", "two"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("two is running; attach with: pulsar agent attach two"), "{}", r.all());
    for n in ["nope", "a b", "-x", "../agents/one"] {
        fs::write(t.p("calls"), "").unwrap();
        let r = t.run(&["agent", "attach", n]);
        assert_ne!(r.status, 0, "'{n}' accepted");
        assert!(!t.calls().lines().any(|l| l == "new-session"), "'{n}' started a session");
    }
    assert_eq!(t.run(&["agent", "attach", "nope"]).err, "pulsar: no session called nope (pulsar agent sessions lists them)\n");
    assert_eq!(t.run(&["agent", "attach", "../agents/one"]).err, "pulsar: not a session name: '../agents/one'\n");
    assert_eq!(t.run(&["agent", "attach", "-x"]).err, "pulsar: usage: pulsar agent attach [<session>]\n");
    assert_eq!(t.run(&["agent", "attach", "a", "b"]).err, "pulsar: usage: pulsar agent attach [<session>]\n");
    let r = t.run(&["agent", "attach", "--help"]);
    assert_eq!((r.status, r.out.as_str()), (0, "usage: pulsar agent attach [<session>]\n"));
    assert_eq!(t.run(&["--json", "agent", "attach", "one"]).err, "pulsar: 'agent attach' has no --json output\n");
}

#[test]
fn agent_attach_an_ended_session_starts_again_with_its_agent_folder_conversation_and_sandbox() {
    let mut t = T::new();
    t.run(&["agent", "run", "claude", "--tmux", "work", "--sandbox"]);
    let id = t.rec_id("work");
    assert!(t.rec("work").lines().any(|l| l == "sandbox=on"));
    t.kill("work");
    t.cwd = t.p("home");
    let r = t.run(&["agent", "attach", "work"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.pane("work")[0], t.proj());
    let p = t.argv("work");
    assert_eq!(p[6..10].join(" "), "run claude --sandbox --", "{p:?}");
    assert!(t.agent_args("work").starts_with(&format!("--session-id {id}")));
    // asked for, --no-sandbox still wins
    t.kill("work");
    t.run(&["agent", "run", "claude", "--tmux", "work", "--no-sandbox"]);
    assert_eq!(t.argv("work")[8], "--no-sandbox");
    assert!(t.rec("work").lines().any(|l| l == "sandbox=off"));
    // a record whose agent Pulsar no longer knows
    t.kill("work");
    let rec = t.rec("work").replace("agent=claude", "agent=gone");
    fs::write(t.p("home/.local/state/pulsar/agents/work.session"), rec).unwrap();
    assert_eq!(t.run(&["agent", "attach", "work"]).err, "pulsar: work ran gone, which Pulsar no longer knows\n");
    // the attach path reads the first message from the environment, as bash's globals did
    t.set("AGENT_RUN_PROMPT", "from the env");
    let rec = t.rec("work").replace("agent=gone", "agent=opencode");
    fs::write(t.p("home/.local/state/pulsar/agents/work.session"), rec).unwrap();
    let r = t.run(&["agent", "attach", "work"]);
    assert!(r.err.contains("note: work picks up where it was, so --prompt was not sent; type it in the session"), "{}", r.err);
}

#[test]
fn agent_attach_from_the_agents_app_a_view_of_its_own_with_no_tmux_keys_menus_or_status_line() {
    let mut t = T::new();
    t.run(&["agent", "run", "claude", "--tmux", "t1"]);
    fs::write(t.p("calls"), "").unwrap();
    t.set("PULSAR_AGENT_VIEW", "1");
    t.set("PULSAR_AGENT_VIEW_TAG", "a1-b_2");
    t.set("PULSAR_AGENT_VIEW_MOUSE", "on");
    t.run_pty(&["agent", "attach", "t1"]);
    let calls = t.calls();
    let runs: Vec<&str> = calls.split("---\n").collect();
    // the wheel binding, then the user-keys and their bindings in one call
    let wheel = runs.iter().position(|r| r.contains("WheelUpPane")).expect("no wheel binding");
    assert!(runs[wheel].contains("bind\n-T\npulsar-app\nWheelUpPane\nif\n-F\n#{||:#{pane_in_mode},#{mouse_any_flag}}\nsend -M\nif -F '#{!:#{alternate_on}}' 'copy-mode -e'\n"), "{}", runs[wheel]);
    let keys = runs[wheel + 1];
    assert!(keys.contains("set\n-s\nuser-keys[90]\n\x1b[9001~\n;\n"), "{keys}");
    assert!(keys.contains("bind\n-T\npulsar-app\nUser90\nif\n-F\n#{||:#{mouse_any_flag},#{alternate_on}}\n\ncopy-mode -e ; send -X scroll-up\n"), "{keys}");
    assert!(keys.ends_with("bind\n-T\ncopy-mode-vi\nUser92\nsend\n-X\ncancel\n"), "{keys}");
    // the view: grouped with the session, its own options, the tag
    let view = runs.iter().find(|r| r.contains("new-session\n-t\n=t1\n")).expect("no view");
    let words: Vec<&str> = view.lines().collect();
    let i = words.iter().position(|w| *w == "new-session").unwrap();
    let name = words[i + 4];
    assert!(name.starts_with("t1~app"), "{name}");
    let tv = format!("={name}:");
    let rest = words[i + 5..].join(" ");
    assert_eq!(
        rest,
        format!(
            "; set -t {tv} destroy-unattached on ; set -t {tv} prefix None ; set -t {tv} prefix2 None ; set -t {tv} key-table pulsar-app ; set -t {tv} status off ; set -t {tv} mouse on ; set -t {tv} @pulsar-view a1-b_2"
        )
    );
    // a tag that isn't one is left out; the mouse is off unless asked
    fs::write(t.p("calls"), "").unwrap();
    t.set("PULSAR_AGENT_VIEW_TAG", "x;id");
    t.unset("PULSAR_AGENT_VIEW_MOUSE");
    t.run_pty(&["agent", "attach", "t1"]);
    let calls = t.calls();
    assert!(!calls.contains("@pulsar-view") && calls.contains("mouse\noff\n---"), "{calls}");
    // tmux refusing the bindings: said, nothing attached
    fs::write(t.p("calls"), "").unwrap();
    t.set("TMUX_BIND_FAIL", "1");
    let r = t.run_pty(&["agent", "attach", "t1"]);
    assert!(r.out.contains("tmux could not open t1"), "{}", r.all());
    assert!(!t.calls().contains("new-session"));
}

#[test]
fn an_agent_command_pulsar_does_not_know_is_its_own_error() {
    let t = T::new();
    let r = t.run(&["agent", "nosuch"]);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (1, "", "pulsar: unknown agent command: nosuch (see: pulsar agent --help)\n"));
    let r = t.run(&["--json", "agent", "nosuch", "x"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: unknown agent command: nosuch (see: pulsar agent --help)\n"));
}
