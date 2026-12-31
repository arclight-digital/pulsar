//! agent sessions and agent usage (src/sessions.rs): the binary run as a
//! program, as tests/pulsar.bats runs the CLI, each case named after the
//! bats case it stands for. The PATH is a folder of stand-ins and a folder
//! of links to exactly the harmless tools the commands use, never /usr/bin
//! or /bin. tmux (the agents' server, tests/stand-in/atmux) and jq are
//! stand-ins, as the toolchain image has neither. There is no git: what
//! --forget, --tidy and the snapshots' count ask of it is the suite's, on
//! real git (rust/pulsar-tests/tests/pulsar). Every child runs
//! with no core dumps, and as nobody (65534)
//! when the tests run as root: these commands refuse root.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");
const ATMUX: &str = include_str!("stand-in/atmux");

/// The harmless tools the commands and the stand-ins run.
const TOOLS: &[&str] = &[
    "sh", "bash", "cat", "sed", "head", "tail", "mkdir", "mv", "rm", "chmod", "date", "env", "id", "getent", "stat",
    "du", "realpath", "awk", "od", "tr", "cut", "grep", "wc", "touch", "true", "false", "timeout", "sort", "md5sum",
    "python3", "basename", "dirname",
];

static N: AtomicU32 = AtomicU32::new(0);

fn root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

struct T {
    dir: PathBuf,
    as_user: bool,
    env: Vec<(String, String)>,
}

struct R {
    status: i32,
    out: String,
    err: String,
}

fn write_exe(p: &Path, body: &str) {
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

/// a file's times set, as `touch -d @<t>` sets them
fn set_mtime(p: &Path, t: i64) {
    let ts = [libc::timespec { tv_sec: t, tv_nsec: 0 }, libc::timespec { tv_sec: t, tv_nsec: 0 }];
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), 0) }, 0);
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

/// The proj's transcripts, as tests/pulsar.bats's usage_env writes them:
/// m1 written twice (one line per content block, the second with the full
/// output), m2 the latest, a subagent's one, a user line and a summary.
const TRANSCRIPT: &str = concat!(
    "{\"type\":\"user\",\"message\":{\"content\":\"hi\"}}\n",
    "{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:00:00Z\",\"message\":{\"id\":\"m1\",\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":10,\"cache_creation_input_tokens\":1000,\"cache_read_input_tokens\":0,\"output_tokens\":5}}}\n",
    "{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:00:01Z\",\"message\":{\"id\":\"m1\",\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":10,\"cache_creation_input_tokens\":1000,\"cache_read_input_tokens\":0,\"output_tokens\":400}}}\n",
    "{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:01:00Z\",\"message\":{\"id\":\"m2\",\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":2,\"cache_creation_input_tokens\":500,\"cache_read_input_tokens\":272000,\"output_tokens\":1600}}}\n",
    "{\"type\":\"summary\",\"summary\":\"x\"}\n",
);
const SUBAGENT: &str = "{\"type\":\"assistant\",\"isSidechain\":true,\"timestamp\":\"2026-11-05T10:02:00Z\",\"message\":{\"id\":\"s1\",\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":3000000,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0,\"output_tokens\":100}}}\n";
const USAGE_JSON: &str = "{\"model\":\"claude-opus-5-5\",\"requests\":2,\"subagent_requests\":1,\"context\":272502,\"read\":3273512,\"read_cached\":272000,\"written\":2100}\n";
const ID: &str = "0b1c2d3e-0000-4000-8000-000000000001";

impl T {
    fn new() -> T {
        let dir = std::env::temp_dir()
            .join(format!("pulsar-sessions-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub/lib", "tools", "home/code/proj", "atmux", "rec"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let t = T { dir, as_user: root(), env: Vec::new() };
        t.stub("tmux", ATMUX);
        fs::write(t.p("agents-tmux.conf"), "").unwrap();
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

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    fn proj(&self) -> String {
        self.s("home/code/proj")
    }

    /// a session's record
    fn record(&self, n: &str, body: &str) {
        fs::write(self.p(&format!("rec/{n}.session")), body).unwrap();
    }

    fn rec(&self, n: &str) -> String {
        self.read(&format!("rec/{n}.session"))
    }

    /// a live session on the agents' server, with its options
    fn live(&self, n: &str, opts: &str) {
        fs::write(self.p(&format!("atmux/{n}")), "").unwrap();
        fs::write(self.p(&format!("atmux/.{n}.opts")), opts).unwrap();
    }

    fn opts(&self, n: &str) -> String {
        self.read(&format!("atmux/.{n}.opts"))
    }

    fn atmux_calls(&self) -> String {
        self.read("atmux/calls")
    }

    /// Claude's transcripts for a session whose id is ID, in the home's
    /// config (or the sandbox's)
    fn transcripts(&self, claude: &str) -> PathBuf {
        let d = self.p(&format!("{claude}/projects/-code-proj"));
        fs::create_dir_all(d.join(ID).join("subagents")).unwrap();
        fs::write(d.join(format!("{ID}.jsonl")), TRANSCRIPT).unwrap();
        fs::write(d.join(ID).join("subagents/agent-1.jsonl"), SUBAGENT).unwrap();
        d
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

    fn run(&self, args: &[&str]) -> R {
        self.own();
        let mut c = Command::new(BIN);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        c.env("PULSAR_AGENT_SESSIONS", self.s("rec"));
        c.env("PULSAR_AGENT_SCRATCH", self.s("scratch"));
        c.env("PULSAR_AGENT_TMUX_CONF", self.s("agents-tmux.conf"));
        c.env("ATMUX", self.s("atmux"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.dir).stdin(Stdio::null());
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
        let o = c.output().unwrap();
        R {
            status: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// One field of each object of a JSON list, by a key, as "name=value"
/// (values as JSON text), for the stand-in jq's compact objects.
fn field(json: &str, name: &str, key: &str) -> String {
    for line in json.lines() {
        let l = line.trim().trim_end_matches(',');
        if l.contains(&format!("\"name\":\"{name}\"")) || l.contains(&format!("\"name\": \"{name}\"")) {
            let pat = format!("\"{key}\": ");
            let pat2 = format!("\"{key}\":");
            let i = l.find(&pat).map(|i| i + pat.len()).or_else(|| l.find(&pat2).map(|i| i + pat2.len())).unwrap();
            let rest = &l[i..];
            let mut depth = 0;
            let mut in_s = false;
            let mut esc = false;
            for (j, ch) in rest.char_indices() {
                if in_s {
                    if esc {
                        esc = false;
                    } else if ch == '\\' {
                        esc = true;
                    } else if ch == '"' {
                        in_s = false;
                    }
                    continue;
                }
                match ch {
                    '"' => in_s = true,
                    '{' | '[' => depth += 1,
                    '}' | ']' if depth > 0 => depth -= 1,
                    ',' | '}' if depth == 0 => return rest[..j].to_string(),
                    _ => {}
                }
            }
            return rest.to_string();
        }
    }
    panic!("no {name} in {json}");
}

/// `agent sessions --json`
fn sessions_json(t: &T) -> String {
    let r = t.run(&["agent", "sessions", "--json"]);
    assert_eq!(r.status, 0, "{}{}", r.out, r.err);
    r.out
}

/// A JSON list's objects, compact, one a line (python3 reads it).
fn objects(out: &str) -> String {
    use std::io::Write;
    let mut c = Command::new(find_tool("python3").expect("python3"))
        .args(["-I", "-c", "import json, sys\nfor o in json.load(sys.stdin): print(json.dumps(o, separators=(',', ':')))"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(out.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    assert!(o.status.success(), "not a JSON list: {out}");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

// ---------------------------------------------------------------------------
// agent sessions
// ---------------------------------------------------------------------------

#[test]
fn agent_sessions_lists_live_and_ended_kill_keeps_the_conversation_forget_drops_it() {
    let t = T::new();
    let r = t.run(&["agent", "sessions"]);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (0, "no agent sessions  (pulsar agent run <name> --tmux <session>)\n", ""));
    // the bare list asks tmux about the empty name, as the bash did
    assert!(t.atmux_calls().contains("[\"-L\", \"pulsar-agents\", \"-f\""), "{}", t.atmux_calls());
    assert!(t.atmux_calls().contains("\"has-session\", \"-t\", \"=\"]"), "{}", t.atmux_calls());
    let p = t.proj();
    t.record("one", &format!("agent=claude\ndir={p}\nid=x\nsandbox=off\n"));
    t.record("two", &format!("agent=claude\ndir={p}\nid=y\nsandbox=off\n"));
    t.live("one", "{}");
    t.live("mine", "{}"); // a session someone started by hand
    t.live("one~app7", "{}"); // the Agents app's view of one: not listed
    let r = t.run(&["agent", "sessions"]);
    assert_eq!(r.status, 0, "{}", r.err);
    assert_eq!(
        r.out,
        "NAME             AGENT     STATE    SINCE    CONTEXT  FOLDER\n\
         mine             -         running  0m       -        -\n\
         one              claude    running  0m       -        ~/code/proj\n\
         two              claude    ended    -        -        ~/code/proj\n"
    );
    let r = t.run(&["agent", "sessions", "--kill", "two"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: two is not running\n"));
    let r = t.run(&["agent", "sessions", "--forget", "one"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: one is running; end it first (pulsar agent sessions --kill one)\n"));
    assert!(t.p("rec/one.session").exists());
    let r = t.run(&["agent", "sessions", "--forget", "two"]);
    assert_eq!((r.status, r.out.as_str()), (0, "forgot two (the agent's own history is not touched)\n"), "{}", r.err);
    assert!(!t.p("rec/two.session").exists());
    assert!(!t.run(&["agent", "sessions"]).out.contains("two"));
    // --kill ends the app's views with it, and nothing else
    t.live("one1", "{}");
    let r = t.run(&["agent", "sessions", "--kill", "one"]);
    assert_eq!(r.out, "ended one; pulsar agent attach one brings it back on the same conversation\n", "{}", r.err);
    assert!(!t.p("atmux/one").exists() && !t.p("atmux/one~app7").exists() && t.p("atmux/one1").exists());
    // another agent's session starts again rather than coming back
    t.record("cx", "agent=codex\ndir=/x\n");
    t.live("cx", "{}");
    assert_eq!(t.run(&["agent", "sessions", "--kill", "cx"]).out, "ended cx; pulsar agent attach cx starts it again\n");
    // the words it is given
    for (args, err) in [
        (vec!["--kill"], "pulsar: usage: pulsar agent sessions [--kill|--forget|--archive|--unarchive <name> | --title <name> <text> | --tidy [--days <n>]] [--json]\n"),
        (vec!["--forget", "a/b"], "pulsar: not a session name: 'a/b'\n"),
        (vec!["--title", "x"], "pulsar: usage: pulsar agent sessions [--kill|--forget|--archive|--unarchive <name> | --title <name> <text> | --tidy [--days <n>]] [--json]\n"),
        (vec!["list"], "pulsar: usage: pulsar agent sessions [--kill|--forget|--archive|--unarchive <name> | --title <name> <text> | --tidy [--days <n>]] [--json]\n"),
        (vec![""], "pulsar: usage: pulsar agent sessions [--kill|--forget|--archive|--unarchive <name> | --title <name> <text> | --tidy [--days <n>]] [--json]\n"),
    ] {
        let mut a = vec!["agent", "sessions"];
        a.extend(args.iter());
        let r = t.run(&a);
        assert_eq!((r.status, r.err.as_str()), (1, err), "{args:?}");
    }
    let r = t.run(&["agent", "sessions", "--help"]);
    assert_eq!((r.status, r.out.as_str()), (0, "usage: pulsar agent sessions [--kill|--forget|--archive|--unarchive <name> | --title <name> <text> | --tidy [--days <n>]] [--json]\n"));
}

/// A record that can't be read is left as it is: rewriting it from
/// nothing would leave one line of it (here a link to a folder, which reads
/// as an error the way a failing disk does).
#[test]
fn a_record_that_cant_be_read_is_never_rewritten() {
    let t = T::new();
    fs::create_dir_all(t.p("elsewhere")).unwrap();
    std::os::unix::fs::symlink(t.p("elsewhere"), t.p("rec/work.session")).unwrap();
    let r = t.run(&["agent", "sessions", "--title", "work", "New"]);
    assert_eq!(r.status, 1, "{}", r.out);
    assert!(fs::symlink_metadata(t.p("rec/work.session")).unwrap().file_type().is_symlink());
    let left: Vec<_> = fs::read_dir(t.p("rec")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(left, vec!["work.session".to_string()], "a temp file was left behind");
}

#[test]
fn agent_sessions_title_archive_unarchive_the_record_keeps_them() {
    let t = T::new();
    t.record("work", &format!("agent=claude\ndir={}\nid={ID}\nsandbox=off\ntitle=Fix the login page\n", t.proj()));
    set_mtime(&t.p("rec/work.session"), 1600000000);
    t.live("work", "{}");
    let r = t.run(&["agent", "sessions", "--title", "work", "Two\nlines"]);
    assert_eq!((r.status, r.out.as_str()), (0, "work is titled: Two lines\n"), "{}", r.err);
    let rec = t.rec("work");
    assert!(rec.contains("\ntitle=Two lines\n") && !rec.contains("Fix the login"), "{rec}");
    // a new title is a new icon seed: the name and 8 hex digits
    let icon = rec.lines().find_map(|l| l.strip_prefix("icon=")).unwrap().to_string();
    assert!(icon.starts_with("work:") && icon.len() == 13 && icon[5..].bytes().all(|b| b.is_ascii_hexdigit()), "{icon}");
    // a title is no activity: the record's time stays, and it stays private
    let m = fs::metadata(t.p("rec/work.session")).unwrap();
    assert_eq!((m.mtime(), m.mode() & 0o777), (1600000000, 0o600));
    // the same title keeps the seed
    t.run(&["agent", "sessions", "--title", "work", "Two lines"]);
    assert!(t.rec("work").contains(&format!("icon={icon}\n")));
    let r = t.run(&["agent", "sessions", "--title", "work", "x", "--json"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'agent sessions --title' has no --json output\n"));
    // archiving a running one ends it, and keeps the rest
    let r = t.run(&["agent", "sessions", "--archive", "work"]);
    assert_eq!(
        r.out,
        "archived work and ended it; its files, worktree and undo snapshots stay (pulsar agent sessions --unarchive work)\n",
        "{}",
        r.err
    );
    assert!(!t.p("atmux/work").exists());
    let at: i64 = t.rec("work").lines().find_map(|l| l.strip_prefix("archived=")).unwrap().parse().unwrap();
    assert!((at - now()).abs() < 60);
    assert_eq!(fs::metadata(t.p("rec/work.session")).unwrap().mtime(), 1600000000);
    let r = t.run(&["agent", "sessions", "--unarchive", "work", "--json"]);
    assert_eq!(r.out, "{\"name\":\"work\",\"archived\":null}\n");
    assert!(!t.rec("work").contains("archived="));
    let r = t.run(&["agent", "sessions", "--archive", "work", "--json"]);
    assert!(r.out.starts_with("{\"name\":\"work\",\"archived\":1") && r.out.ends_with("}\n"), "{}", r.out);
    let r = t.run(&["agent", "sessions", "--archive", "work"]);
    assert!(r.out.starts_with("archived work; its files"), "{}", r.out);
    let r = t.run(&["agent", "sessions", "--title", "work", ""]);
    assert_eq!(r.out, "work has no title\n");
    assert!(!t.rec("work").contains("title="));
    for a in ["--archive", "--unarchive"] {
        let r = t.run(&["agent", "sessions", a, "nope"]);
        assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no session called nope\n"));
    }
    assert_eq!(t.run(&["agent", "sessions", "--title", "nope", "x"]).status, 1);
}

#[test]
fn agent_sessions_json_project_last_active_archived_and_sandbox_for_the_agents_app() {
    let mut t = T::new();
    let p = t.proj();
    // no repository on its record and no git here: the project is its
    // folder. One in a repository, and its snapshots' count, are the
    // suite's on real git (rust/pulsar-tests/tests/pulsar/tmux.rs)
    t.record("fix", &format!("agent=claude\ndir={p}\nid=\nsandbox=on\ntitle=x\narchived=1700000999\n"));
    t.record("bare", "agent=codex\ndir=/nonexistent/plain\nsandbox=off\n");
    t.live("fix", "{}");
    t.set("ATMUX_ACTIVITY", "1700000123");
    let out = objects(&sessions_json(&t));
    assert_eq!(field(&out, "fix", "project"), format!("\"{p}\""));
    assert_eq!(field(&out, "fix", "last_active"), "1700000123");
    assert_eq!(field(&out, "fix", "state"), "\"running\"");
    assert_eq!(field(&out, "fix", "sandbox"), "\"on\"");
    assert_eq!(field(&out, "fix", "archived"), "1700000999");
    assert_eq!(field(&out, "fix", "title"), "\"x\"");
    assert_eq!(field(&out, "fix", "conversation"), "null");
    assert_eq!(field(&out, "fix", "exited"), "null");
    assert_eq!(field(&out, "bare", "project"), "\"/nonexistent/plain\"");
    assert_eq!(field(&out, "bare", "state"), "\"ended\"");
    assert_eq!(field(&out, "bare", "started"), "null");
    // this CLI takes the wheel keys: another machine's app may send them
    assert_eq!(field(&out, "fix", "view_wheel"), "\"keys\"");
    assert_eq!(field(&out, "bare", "view_wheel"), "\"keys\"");
    // ended: when its record was last touched
    fs::remove_file(t.p("atmux/fix")).unwrap();
    set_mtime(&t.p("rec/fix.session"), 1600000000);
    let out = objects(&sessions_json(&t));
    assert_eq!(field(&out, "fix", "last_active"), "1600000000");
    assert_eq!(field(&out, "fix", "state"), "\"ended\"");
    // a title or an archive is no activity
    t.run(&["agent", "sessions", "--title", "fix", "y"]);
    t.run(&["agent", "sessions", "--archive", "fix"]);
    assert_eq!(field(&objects(&sessions_json(&t)), "fix", "last_active"), "1600000000");
}

#[test]
fn agent_sessions_json_a_session_in_a_repository_is_listed_where_there_is_no_git() {
    let t = T::new();
    let p = t.proj();
    fs::create_dir_all(format!("{p}/.git")).unwrap();
    for n in ["a-first", "work"] {
        t.record(n, &format!("agent=claude\ndir={p}\ntop={p}\nid=x\nsandbox=off\n"));
    }
    t.record("plain", "agent=codex\ndir=/nonexistent/plain\nsandbox=off\n");
    // git's missing is said once and is the status; no session is left
    // out of the list, and none has snapshots counted
    let r = t.run(&["agent", "sessions", "--json"]);
    assert_eq!((r.status, r.err.as_str()), (127, "pulsar: can't run git: No such file or directory (os error 2)\n"));
    let out = objects(&r.out);
    assert_eq!(out.lines().count(), 3, "{out}");
    for n in ["a-first", "work"] {
        assert_eq!(field(&out, n, "project"), format!("\"{p}\""));
        assert_eq!(field(&out, n, "snapshots"), "0");
    }
    assert_eq!(field(&out, "plain", "state"), "\"ended\"");
}

#[test]
fn agent_sessions_json_one_session_whose_repository_is_gone_or_record_is_damaged_never_hides_the_others() {
    let t = T::new();
    let p = t.proj();
    // the folder is still there, without its .git
    t.record("a-gone", &format!("agent=claude\ndir={p}\ntop={p}\nid=x\nsandbox=off\n"));
    t.record("b-bad", "agent=codex\ndir=/x\nsandbox=off\narchived=soon\n");
    t.record("c-fine", "agent=codex\ndir=/nonexistent/plain\nsandbox=off\n");
    let r = t.run(&["agent", "sessions", "--json"]);
    assert_eq!((r.status, r.err.as_str()), (0, "pulsar: \"soon\": not a number\npulsar: the session b-bad was left out of the list\n"));
    let out = objects(&r.out);
    assert_eq!(out.lines().count(), 2, "{out}");
    assert_eq!(field(&out, "a-gone", "snapshots"), "0");
    assert_eq!(field(&out, "a-gone", "project"), format!("\"{p}\""));
    assert_eq!(field(&out, "c-fine", "state"), "\"ended\"");
}

#[test]
fn agent_sessions_json_messages_staged_for_a_session_less_the_read_and_the_deleted() {
    let t = T::new();
    t.record("work", "agent=codex\ndir=/x\n");
    fs::write(
        t.p("rec/messages.log"),
        "{\"to\":\"work\",\"id\":\"m1\"}\n{\"to\":\"work\",\"id\":\"m2\"}\n{\"to\":\"work\",\"id\":\"m3\"}\n{\"to\":\"other\",\"id\":\"m4\"}\n{\"to\":\"work\",\"id\n{\"to\":\"work\",\"id\":\"m5\"}\n",
    )
    .unwrap();
    fs::write(t.p("rec/work.read"), "m1\n").unwrap();
    fs::write(t.p("rec/messages.trash"), "m2 1700000000\n\n").unwrap();
    assert_eq!(field(&objects(&sessions_json(&t)), "work", "staged"), "2");
}

// PULSAR_SESSION_TIDY_DAYS is a variable in bash's $(( days * 86400 )), so
// an expression of its own: 0x10 is 16 days, 1+1 two. Its error ends the
// run before anything is forgotten, as bash's does; with no archived
// session bash never reads it.
#[test]
fn agent_sessions_tidy_days_from_the_environment_are_a_decimal_number() {
    let mut t = T::new();
    let p = t.proj();
    let n = now();
    let lay = |t: &T| {
        for (s, days) in [("ten", 10), ("twenty", 20)] {
            t.record(s, &format!("agent=claude\ndir={p}\nid={s}\nsandbox=off\narchived={}\n", n - days * 86400));
        }
    };
    t.record("plain", &format!("agent=claude\ndir={p}\nid=p\nsandbox=off\n"));
    t.set("PULSAR_SESSION_TIDY_DAYS", "1+");
    let r = t.run(&["agent", "sessions", "--tidy"]);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (0, "", ""), "no archived session: the value is never read");
    lay(&t);
    for v in ["1+", "now", "0x10", "(1+1)*3", "1.5", "99999999999999999999"] {
        t.set("PULSAR_SESSION_TIDY_DAYS", v);
        let r = t.run(&["agent", "sessions", "--tidy"]);
        assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (1, "", format!("pulsar: {v}: not a number of days\n").as_str()), "{v:?}");
        assert!(t.p("rec/ten.session").exists() && t.p("rec/twenty.session").exists(), "{v:?}: nothing forgotten");
    }
    t.set("PULSAR_SESSION_TIDY_DAYS", "016");
    let r = t.run(&["agent", "sessions", "--tidy"]);
    assert_eq!((r.status, r.out.as_str()), (0, "forgot twenty\n"), "{}", r.err);
    assert!(t.p("rec/ten.session").exists() && !t.p("rec/twenty.session").exists());
    lay(&t);
    t.set("PULSAR_SESSION_TIDY_DAYS", "08");
    let r = t.run(&["agent", "sessions", "--tidy"]);
    assert_eq!((r.status, r.out.as_str()), (0, "forgot ten\nforgot twenty\n"), "{}", r.err);
    assert!(!t.p("rec/ten.session").exists() && !t.p("rec/twenty.session").exists() && t.p("rec/plain.session").exists());
}

#[test]
fn agent_sessions_a_waiting_session_says_so_with_its_context_json_carries_it_all() {
    let t = T::new();
    let p = t.proj();
    t.transcripts("home/.claude");
    t.record("work", &format!("agent=claude\ndir={p}\nid={ID}\nsandbox=off\n"));
    t.record("other", &format!("agent=claude\ndir={p}\nid=\nsandbox=off\n"));
    t.live("work", "{\"@pulsar-alert\": \"Stop\"}");
    t.live("other", "{}");
    let r = t.run(&["agent", "sessions"]);
    assert_eq!(
        r.out,
        "NAME             AGENT     STATE    SINCE    CONTEXT  FOLDER\n\
         other            claude    running  0m       -        ~/code/proj\n\
         work             claude    waiting  0m       273k     ~/code/proj\n",
        "{}",
        r.err
    );
    let out = objects(&sessions_json(&t));
    assert_eq!(field(&out, "work", "state"), "\"waiting\"");
    assert_eq!(field(&out, "work", "waiting_for"), "\"Stop\"");
    assert_eq!(field(&out, "work", "dir"), format!("\"{p}\""));
    assert_eq!(field(&out, "work", "conversation"), format!("\"{ID}\""));
    assert_eq!(field(&out, "work", "usage"), USAGE_JSON.trim());
    assert_eq!(field(&out, "other", "usage"), "null");
    fs::remove_file(t.p("atmux/work")).unwrap();
    let out = objects(&sessions_json(&t));
    assert_eq!((field(&out, "work", "state"), field(&out, "work", "started")), ("\"ended\"".into(), "null".into()));
}

#[test]
fn agent_sessions_json_an_agent_that_quit_its_pane_left_at_a_shell_says_how_it_exited() {
    let t = T::new();
    t.record("quit", "agent=codex\ndir=/x\n");
    t.record("busy", "agent=codex\ndir=/x\n");
    t.live("quit", "{\"@pulsar-exited\": \"3\"}");
    t.live("busy", "{}");
    let out = objects(&sessions_json(&t));
    assert_eq!((field(&out, "quit", "state"), field(&out, "quit", "exited")), ("\"running\"".into(), "3".into()));
    assert_eq!(field(&out, "busy", "exited"), "null");
}

#[test]
fn codex_waiting_lasts_while_the_screen_is_the_one_the_turn_ended_on_a_resize_keeps_it_typing_ends_it() {
    let mut t = T::new();
    t.record("cx", "agent=codex\ndir=/x\n");
    fs::write(t.p("atmux/.cx.screen"), "› prompt\n").unwrap();
    // the turn ended on a screen of another size: the baseline moves
    t.live("cx", "{\"@pulsar-alert\": \"Waiting\", \"@pulsar-alert-screen\": \"100x30:0123456789abcdef\"}");
    let out = objects(&sessions_json(&t));
    assert_eq!(field(&out, "cx", "waiting_for"), "\"Waiting\"");
    let key = t.opts("cx");
    assert!(key.contains("\"@pulsar-alert-screen\": \"80x24:") && !key.contains("0123456789abcdef"), "{key}");
    // the same screen: still waiting
    assert_eq!(field(&objects(&sessions_json(&t)), "cx", "state"), "\"waiting\"");
    // typed into: it changes, and it is no longer waiting
    fs::write(t.p("atmux/.cx.screen"), "› prompt and a draft\n").unwrap();
    assert_eq!(field(&objects(&sessions_json(&t)), "cx", "state"), "\"running\"");
    // a screen that stands still for PULSAR_QUIET_SECONDS waits for you, at its
    // prompt or at a question: not a turn's end
    let o = t.opts("cx").replace("\"@pulsar-alert\": \"Waiting\", ", "");
    fs::write(t.p("atmux/.cx.opts"), o).unwrap();
    assert_eq!(field(&objects(&sessions_json(&t)), "cx", "state"), "\"running\"");
    assert!(t.opts("cx").contains("\"@pulsar-quiet\": \""), "{}", t.opts("cx"));
    t.set("PULSAR_QUIET_SECONDS", "0");
    let out = objects(&sessions_json(&t));
    assert_eq!((field(&out, "cx", "state"), field(&out, "cx", "waiting_for")), ("\"waiting\"".into(), "\"Still\"".into()));
    assert!(!t.opts("cx").contains("@pulsar-quiet"), "{}", t.opts("cx"));
}

#[test]
fn agent_sessions_json_the_account_each_agent_signs_in_with_from_the_home_it_runs_with_never_a_token() {
    let t = T::new();
    fs::write(t.p("home/.claude.json"), "{\"oauthAccount\":{\"emailAddress\":\"me@home.example\"},\"secretish\":\"sk-ant-SECRET\"}\n").unwrap();
    fs::create_dir_all(t.p("home/.codex")).unwrap();
    fs::create_dir_all(t.p("home/.gemini")).unwrap();
    // base64url of {"email":"cx@work.example","sub":"u1"}, unpadded
    fs::write(
        t.p("home/.codex/auth.json"),
        "{\"tokens\":{\"id_token\":\"h.eyJlbWFpbCI6ImN4QHdvcmsuZXhhbXBsZSIsInN1YiI6InUxIn0.sig\",\"access_token\":\"SECRET\"}}\n",
    )
    .unwrap();
    fs::write(t.p("home/.gemini/google_accounts.json"), "{\"active\":\"g@gmail.example\",\"old\":[]}\n").unwrap();
    for (n, a) in [("c1", "claude"), ("x1", "codex"), ("g1", "agy"), ("c2", "claude")] {
        t.record(n, &format!("agent={a}\ndir=/x\nsandbox=off\n"));
    }
    let out = objects(&sessions_json(&t));
    for (n, a) in [("c1", "me@home.example"), ("c2", "me@home.example"), ("g1", "g@gmail.example"), ("x1", "cx@work.example")] {
        assert_eq!(field(&out, n, "account"), format!("\"{a}\""), "{out}");
    }
    assert!(!out.contains("SECRET"));
    // sandboxed: the sandbox's own login, not yours; none there, none said
    fs::create_dir_all(t.p("home/.local/share/pulsar/sandbox/claude")).unwrap();
    fs::write(t.p("home/.local/share/pulsar/sandbox/claude/.claude.json"), "{\"oauthAccount\":{\"emailAddress\":\"box@sandbox.example\"}}\n").unwrap();
    t.record("c1", "agent=claude\ndir=/x\nsandbox=on\n");
    t.record("g1", "agent=agy\ndir=/x\nsandbox=on\n");
    let out = objects(&sessions_json(&t));
    assert_eq!(field(&out, "c1", "account"), "\"box@sandbox.example\"");
    assert_eq!(field(&out, "c2", "account"), "\"me@home.example\"");
    assert_eq!(field(&out, "g1", "account"), "null");
    // something that isn't one line of text: nothing
    fs::write(t.p("home/.gemini/google_accounts.json"), "{\"active\":\"a\\u0007b\"}\n").unwrap();
    t.record("g1", "agent=agy\ndir=/x\nsandbox=off\n");
    fs::write(t.p("home/.claude.json"), format!("{{\"oauthAccount\":{{\"emailAddress\":\"{}@x\"}}}}\n", "a".repeat(120))).unwrap();
    let out = objects(&sessions_json(&t));
    assert_eq!((field(&out, "g1", "account"), field(&out, "c2", "account")), ("null".into(), "null".into()));
    // a FIFO for a login file hangs nothing
    fs::remove_file(t.p("home/.claude.json")).unwrap();
    let c = std::ffi::CString::new(t.s("home/.claude.json")).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
    assert_eq!(field(&objects(&sessions_json(&t)), "c2", "account"), "null");
}

#[test]
fn agent_sessions_a_fresh_agy_session_doesnt_take_the_folders_previous_conversation_for_its_own() {
    let t = T::new();
    let (old, new) = ("11111111-2222-3333-4444-555555555555", "22222222-2222-3333-4444-555555555555");
    fs::create_dir_all(t.p("home/.gemini/antigravity-cli/cache")).unwrap();
    let cache = t.p("home/.gemini/antigravity-cli/cache/last_conversations.json");
    fs::write(&cache, format!("{{\"/w\": \"{old}\"}}\n")).unwrap();
    t.record("fresh", &format!("agent=agy\ndir=/w\nid=\nsandbox=off\nagy_before={old}\n"));
    t.live("fresh", "{}");
    assert_eq!(field(&objects(&sessions_json(&t)), "fresh", "conversation"), "null");
    assert!(t.rec("fresh").contains("\nid=\n"));
    fs::write(&cache, format!("{{\"/w\": \"{new}\"}}\n")).unwrap();
    assert_eq!(field(&objects(&sessions_json(&t)), "fresh", "conversation"), format!("\"{new}\""));
    assert!(t.rec("fresh").contains(&format!("\nid={new}\n")) && !t.rec("fresh").contains("agy_before"), "{}", t.rec("fresh"));
    // not live: the record as it is
    fs::write(&cache, format!("{{\"/w\": \"{old}\"}}\n")).unwrap();
    fs::remove_file(t.p("atmux/fresh")).unwrap();
    assert_eq!(field(&objects(&sessions_json(&t)), "fresh", "conversation"), format!("\"{new}\""));
}

// ---------------------------------------------------------------------------
// agent usage
// ---------------------------------------------------------------------------

#[test]
fn agent_usage_each_message_counted_once_subagents_included_context_from_the_latest_main_message() {
    let t = T::new();
    t.transcripts("home/.claude");
    t.record("work", &format!("agent=claude\ndir={}\nid={ID}\nsandbox=off\n", t.proj()));
    let r = t.run(&["agent", "usage", "work", "--json"]);
    assert_eq!((r.status, r.out.as_str()), (0, USAGE_JSON), "{}", r.err);
    let r = t.run(&["agent", "usage", "work"]);
    assert_eq!(
        r.out,
        "work  claude-opus-5-5\n  context now  273k tokens\n  requests     2, and 1 by subagents\n  read         3.3M tokens (272k of them from the cache)\n  written      2k tokens\n"
    );
}

#[test]
fn agent_usage_claudes_permission_mode_as_it_last_wrote_it_down_none_when_it_wrote_none_or_nonsense() {
    let t = T::new();
    let d = t.transcripts("home/.claude");
    t.record("work", &format!("agent=claude\ndir={}\nid={ID}\nsandbox=off\n", t.proj()));
    assert!(!t.run(&["agent", "usage", "work", "--json"]).out.contains("\"mode\""));
    let f = d.join(format!("{ID}.jsonl"));
    let add = |s: &str| {
        let mut c = fs::read_to_string(&f).unwrap();
        c.push_str(s);
        fs::write(&f, c).unwrap();
    };
    add("{\"type\":\"permission-mode\",\"permissionMode\":\"auto\"}\n{\"type\":\"mode\",\"mode\":\"normal\"}\n{\"type\":\"permission-mode\",\"permissionMode\":\"plan\"}\n");
    let r = t.run(&["agent", "usage", "work", "--json"]);
    assert!(r.out.ends_with(",\"written\":2100,\"mode\":\"plan\"}\n"), "{}", r.out);
    add("{\"type\":\"permission-mode\",\"permissionMode\":\"rm -rf; x\"}\n");
    assert!(!t.run(&["agent", "usage", "work", "--json"]).out.contains("\"mode\""));
}

#[test]
fn agent_usage_claude_carried_on_in_another_transcript_the_session_follows_it() {
    let t = T::new();
    let d = t.transcripts("home/.claude");
    t.record("work", &format!("agent=claude\ndir={}\nid={ID}\nsandbox=off\n", t.proj()));
    let f = d.join(format!("{ID}.jsonl"));
    set_mtime(&f, now() - 600);
    // a newer transcript in the folder that came from elsewhere: not this session's
    let other = "11111111-0000-0000-0000-000000000000";
    let other_f = d.join(format!("{other}.jsonl"));
    fs::write(
        &other_f,
        format!("{{\"type\":\"derived-from\",\"sessions\":[{{\"type\":\"claude_code_session\",\"id\":\"{other}\",\"via\":\"resume\"}}]}}\n"),
    )
    .unwrap();
    let r = t.run(&["agent", "usage", "work", "--json"]);
    assert_eq!(r.out, USAGE_JSON, "{}", r.err);
    assert!(t.rec("work").contains(&format!("id={ID}\n")) && t.rec("work").contains("\nfollow_seen="), "{}", t.rec("work"));
    // while neither the folder nor the transcript changed, it does not rescan
    let seen_before = t.rec("work");
    fs::set_permissions(&other_f, fs::Permissions::from_mode(0o000)).unwrap();
    let r = t.run(&["agent", "usage", "work", "--json"]);
    fs::set_permissions(&other_f, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(r.out, USAGE_JSON, "{}", r.err);
    assert_eq!(t.rec("work"), seen_before);
    // once /clear creates a newer derived transcript in the folder (without
    // touching the old transcript f), the folder's state changes and it
    // follows immediately — even past 64 KiB and across chained /clears
    let mid = "88888888-7777-6666-5555-444444444444";
    let new = "99999999-8888-7777-6666-555555555555";
    let mid_f = d.join(format!("{mid}.jsonl"));
    let new_f = d.join(format!("{new}.jsonl"));
    fs::write(
        &mid_f,
        format!("{{\"type\":\"derived-from\",\"sessions\":[{{\"type\":\"claude_code_session\",\"id\":\"{ID}\",\"via\":\"clear\"}}]}}\n"),
    )
    .unwrap();
    set_mtime(&mid_f, now() - 200);
    let pad = "x".repeat(80_000);
    fs::write(
        &new_f,
        format!(
            "{{\"type\":\"derived-from\",\"sessions\":[{{\"type\":\"claude_code_session\",\"id\":\"{mid}\",\"via\":\"clear\"}}]}}\n{{\"type\":\"user\",\"message\":{{\"content\":\"{pad}\"}}}}\n{{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T12:00:00Z\",\"message\":{{\"id\":\"n1\",\"model\":\"claude-opus-5-5\",\"usage\":{{\"input_tokens\":5,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":40000,\"output_tokens\":9}}}}}}\n"
        ),
    )
    .unwrap();
    set_mtime(&new_f, now() - 100);
    let r = t.run(&["agent", "usage", "work", "--json"]);
    assert!(r.out.contains("\"context\":40005"), "{}{}", r.out, r.err);
    let rec = t.rec("work");
    assert!(rec.contains(&format!("\nid={new}\n")) && rec.contains(&format!("\nhook_id={ID}\n")) && !rec.contains("follow_seen"), "{rec}");
}

#[test]
fn agent_usage_counted_once_and_kept_while_the_transcript_doesnt_change_counted_again_when_it_does() {
    let t = T::new();
    let d = t.transcripts("home/.claude");
    t.record("work", &format!("agent=claude\ndir={}\nid={ID}\nsandbox=off\n", t.proj()));
    assert_eq!(t.run(&["agent", "usage", "work", "--json"]).out, USAGE_JSON);
    let cache = t.read("home/.cache/pulsar/usage/work.json");
    assert!(cache.starts_with(&format!("{} ", d.join(format!("{ID}.jsonl")).display())) && cache.ends_with(&format!("\n{USAGE_JSON}")), "{cache}");
    // unchanged: the kept count, without reading it (it can't be read now)
    let f = d.join(format!("{ID}.jsonl"));
    fs::set_permissions(&f, fs::Permissions::from_mode(0o000)).unwrap();
    let r = t.run(&["agent", "usage", "work", "--json"]);
    fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
    if t.as_user || !root() {
        assert_eq!(r.out, USAGE_JSON, "not kept: {}", r.err);
    }
    // changed: counted again
    let mut c = fs::read_to_string(&f).unwrap();
    c.push_str("{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:09:00Z\",\"message\":{\"id\":\"m3\",\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":1,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":5,\"output_tokens\":2}}}\n");
    fs::write(&f, c).unwrap();
    let r = t.run(&["agent", "usage", "work", "--json"]);
    assert!(r.out.contains("\"requests\":3,") && r.out.contains("\"context\":6,"), "{}", r.out);
}

#[test]
fn agent_usage_an_api_errors_stand_in_message_is_no_request_no_model_and_no_context() {
    let t = T::new();
    let d = t.transcripts("home/.claude");
    t.record("work", &format!("agent=claude\ndir={}\nid={ID}\nsandbox=off\n", t.proj()));
    let f = d.join(format!("{ID}.jsonl"));
    let mut c = fs::read_to_string(&f).unwrap();
    c.push_str("{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:05:00Z\",\"isApiErrorMessage\":true,\"message\":{\"id\":\"e1\",\"model\":\"<synthetic>\",\"usage\":{\"input_tokens\":0,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0,\"output_tokens\":0}}}\n");
    fs::write(&f, c).unwrap();
    assert_eq!(t.run(&["agent", "usage", "work", "--json"]).out, USAGE_JSON);
}

#[test]
fn agent_usage_a_sandboxed_conversation_is_read_from_the_sandboxs_home_other_agents_and_empty_ones_say_why() {
    let t = T::new();
    t.transcripts("home/.local/share/pulsar/sandbox/claude/.claude");
    // the host's copy for the same id says something else
    let host = t.p(&format!("home/.claude/projects/p/{ID}.jsonl"));
    fs::create_dir_all(host.parent().unwrap()).unwrap();
    fs::write(&host, "{\"type\":\"assistant\",\"message\":{\"id\":\"old\",\"model\":\"m\",\"usage\":{\"output_tokens\":7}}}\n").unwrap();
    t.record("work", &format!("agent=claude\ndir={}\nid={ID}\nsandbox=on\n", t.proj()));
    assert_eq!(t.run(&["agent", "usage", "work", "--json"]).out, USAGE_JSON);
    // and a sandbox's transcript is never an unsandboxed session's
    t.record("u", &format!("agent=claude\ndir={}\nid={ID}\nsandbox=off\n", t.proj()));
    fs::remove_file(&host).unwrap();
    let r = t.run(&["agent", "usage", "u"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: u has no conversation on disk yet\n"));
    t.record("cx", "agent=codex\ndir=/x\n");
    let r = t.run(&["agent", "usage", "cx"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: cx runs codex; usage is read from Claude Code's transcripts only\n"));
    t.record("fresh", "agent=claude\ndir=/x\nid=\n");
    assert_eq!(t.run(&["agent", "usage", "fresh"]).err, "pulsar: fresh has no conversation on disk yet\n");
    let r = t.run(&["agent", "usage", "nope"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no session called nope (pulsar agent sessions)\n"));
    for a in [vec!["agent", "usage"], vec!["agent", "usage", "a", "b"], vec!["agent", "usage", "a/b"]] {
        assert_eq!(t.run(&a).err, "pulsar: usage: pulsar agent usage <session> [--json]\n", "{a:?}");
    }
    // there is no jq command here: the CLI reads the JSON itself
    let r = t.run(&["agent", "usage", "work", "--json"]);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (0, USAGE_JSON, ""));
}

#[test]
fn agent_sessions_and_usage_configure_your_session_so_refuse_root() {
    let mut t = T::new();
    t.as_user = false;
    if !root() {
        return;
    }
    for c in ["sessions", "usage"] {
        let r = t.run(&["agent", c]);
        assert_eq!((r.status, r.err), (1, format!("pulsar: 'agent {c}' configures your session, so run it without sudo\n")));
    }
    // undo and diff too (their other cases are the suite's, on real git:
    // rust/pulsar-tests/tests/pulsar/agents.rs)
    for c in ["undo", "diff"] {
        let r = t.run(&["agent", c, "x"]);
        assert_eq!((r.status, r.err), (1, format!("pulsar: 'agent {c}' configures your session, so run it without sudo\n")));
    }
}
