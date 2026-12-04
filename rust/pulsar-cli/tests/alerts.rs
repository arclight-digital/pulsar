//! agent notify's tests (src/alerts): the binary run as tmux's alert-bell
//! hook runs it, each case named after the tests/pulsar.bats case it
//! stands for. The PATH is a folder of stand-ins and a folder of links to
//! exactly the harmless tools the command uses, never /usr/bin or /bin.
//! tmux, jq and git are stand-ins (tests/stand-in/alerts: the toolchain
//! image has none of them) that know only what agent notify asks of them;
//! systemd-run, systemctl, notify-send and gdbus are stand-ins that write
//! down what they were given; safe_fs is the front's own
//! (pulsar_core::safe_fs, in process). Every child runs with no core
//! dumps, and as nobody (65534) when the tests run as root: agent notify
//! refuses root.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");
const JQ: &str = include_str!("stand-in/alerts/jq");
const TMUX: &str = include_str!("stand-in/alerts/tmux");
const GIT: &str = include_str!("stand-in/alerts/git");

/// The harmless tools agent notify and the stand-ins run.
const TOOLS: &[&str] = &[
    "sh", "bash", "cat", "sed", "mkdir", "mv", "rm", "mktemp", "dirname", "date", "sleep", "id", "stat", "touch",
    "realpath", "awk", "tr", "cut", "grep", "md5sum", "flock", "timeout", "true", "false", "head",
    "basename",
];

/// What the transient unit runs, as alerts.sh has it.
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

static N: AtomicU32 = AtomicU32::new(0);

fn root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

struct T {
    dir: PathBuf,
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

impl T {
    fn new() -> T {
        let dir = std::env::temp_dir()
            .join(format!("pulsar-alerts-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub/lib", "tools", "home/code/proj", "tmux/pulsar-agents", "run"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let t = T { dir, env: Vec::new() };
        t.stub("jq", JQ);
        t.stub("tmux", TMUX);
        t.stub("git", GIT);
        // the bash CLI: never reached by agent notify
        t.stub("pulsar-sh", "#!/bin/sh\necho \"handed $*\" >> \"$T/sh.log\"\n");
        // systemd-run: its arguments, NUL-separated
        t.stub("systemd-run", "#!/bin/sh\nprintf '%s\\0' \"$@\" > \"$T/sd.args\"\n");
        t.stub("systemctl", "#!/bin/sh\necho \"$*\" >> \"$T/systemctl.log\"\n");
        t.stub("notify-send", "#!/bin/sh\nprintf '%s\\0' \"$@\" > \"$T/plain.args\"\n");
        // the session bus: the app is running only when a test says so
        t.stub(
            "gdbus",
            "#!/bin/sh\necho \"$*\" >> \"$T/gdbus.log\"\ncase \"$*\" in\n*NameHasOwner*) [ \"${APP_RUNNING:-0}\" = 1 ] && echo \"(true,)\" || echo \"(false,)\" ;;\n*org.gtk.Actions.Activate*) [ \"${APP_RUNNING:-0}\" = 1 ] || exit 1 ;;\nesac\n",
        );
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

    fn write(&self, rel: &str, data: &str) {
        let p = self.p(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }

    fn rec(&self) -> String {
        "home/.local/state/pulsar/agents".into()
    }

    fn alerts(&self) -> String {
        "home/.local/state/pulsar/agent-alerts".into()
    }

    /// a running session of <agent>: its record and its tmux session
    fn session(&self, name: &str, agent: &str, more: &str) {
        self.write(
            &format!("{}/{name}.session", self.rec()),
            &format!("agent={agent}\ndir={}\nid=id-{name}\nsandbox=off\n{more}", self.s("home/code/proj")),
        );
        self.write(&format!("tmux/pulsar-agents/{name}.live"), "");
    }

    /// what Claude's hook left for the session
    fn note(&self, name: &str, json: &str) {
        self.write(&format!("{}/id-{name}.json", self.alerts()), json);
    }

    /// the folder belongs to nobody, when the command runs as nobody
    fn own(&self) {
        if !root() {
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
        c.env("T", self.s(""));
        c.env("PULSAR_SH", self.s("stub/pulsar-sh"));
        c.env("TMUX_STUB", self.s("tmux"));
        c.env("JQ_LOG", self.s("jq.log"));
        c.env("GIT_LOG", self.s("git.log"));
        c.env("XDG_RUNTIME_DIR", self.s("run"));
        c.env("TMPDIR", self.s("run"));
        c.env("PULSAR_AGENTS_APP", self.s("pulsar-agents"));
        c.env("PULSAR_AGENT_TMUX_CONF", self.s("no-such.conf"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.dir);
        let user = root();
        unsafe {
            c.pre_exec(move || {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                if user && (libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(65534) != 0 || libc::setuid(65534) != 0)
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        c
    }

    fn notify(&self, name: &str) -> R {
        let _ = fs::remove_file(self.p("sd.args"));
        let _ = fs::remove_file(self.p("plain.args"));
        let o = self.cmd(BIN, &["agent", "notify", name]).stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// what systemd-run was given (empty: not run)
    fn sd(&self) -> Vec<String> {
        nul_words(&self.read("sd.args"))
    }

    /// the script's own arguments: title, body, cli, agent, session, id
    /// file, app, reach (1-based, as $1..$8)
    fn sd_arg(&self, i: usize) -> String {
        let a = self.sd();
        let s = a.iter().position(|w| w == "-c").expect("systemd-run ran no script");
        a[s + 2 + i].clone()
    }

    fn opt(&self, name: &str, key: &str) -> Option<String> {
        let o: String = self.read(&format!("tmux/pulsar-agents/{name}.opts"));
        let start = o.find(&format!("\"{key}\": \""))? + key.len() + 5;
        Some(o[start..start + o[start..].find('"')?].to_string())
    }

    fn wait_for(&self, what: &str, f: impl Fn() -> bool) {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(10) {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("never happened: {what}");
    }
}

impl Drop for T {
    fn drop(&mut self) {
        // what a background part of a run may still be writing
        std::thread::sleep(Duration::from_millis(50));
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn nul_words(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    s.strip_suffix('\0').unwrap_or(s).split('\0').map(String::from).collect()
}

fn mtime_ago(p: &Path, secs: i64) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let t = libc::timespec { tv_sec: now - secs, tv_nsec: 0 };
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
    unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), [t, t].as_ptr(), 0) };
}

// ---------------------------------------------------------------------------
// the notification
// ---------------------------------------------------------------------------

#[test]
fn a_finished_claude_in_a_session_you_are_not_looking_at_gets_a_notification_that_opens_it() {
    let t = T::new();
    t.session("work", "claude", "");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    let r = t.notify("work");
    assert_eq!(r.status, 0, "{}{}", r.out, r.err);
    assert_eq!(r.out, "");
    let me = fs::canonicalize(BIN).unwrap().to_string_lossy().into_owned();
    let want: Vec<String> = [
        "--user",
        "--collect",
        "--quiet",
        "--unit=pulsar-agent-work",
        "--",
        "sh",
        "-c",
        SCRIPT,
        "sh",
        "work: Claude Code is done",
        "In ~/code/proj",
        &me,
        "claude",
        "work",
        &t.s("run/pulsar-agent-work.notification"),
        "",
        "0",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(t.sd(), want);
    // the last one's unit stopped first; the session marked
    assert_eq!(t.read("systemctl.log"), "--user stop pulsar-agent-work.service\n");
    assert_eq!(t.opt("work", "@pulsar-alert").as_deref(), Some("Stop"));
    // the record's time is when it was last active; the lock beside it
    assert!(t.p(&format!("{}/work.lock", t.rec())).exists());
    // renamed in the Agents app: the notification says its title, as the
    // sidebar does; Open still goes to the session by its name
    t.session("work", "claude", "title=Fix the login page\n");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    t.notify("work");
    assert_eq!(t.sd_arg(1), "Fix the login page: Claude Code is done");
    assert_eq!(t.sd_arg(5), "work");
    // the bash is never handed it
    assert_eq!(t.read("sh.log"), "");
}

#[test]
fn a_newer_alert_replaces_the_last_notification_so_its_button_is_never_a_dead_one_the_clicks_token_reaches_the_terminal(
) {
    let t = T::new();
    t.session("work", "claude", "");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    assert_eq!(t.notify("work").status, 0);
    let a = t.sd();
    let s = a.iter().position(|w| w == "-c").unwrap();
    let (script, args) = (a[s + 1].clone(), a[s + 2..].to_vec());
    // notify-send as GNOME answers it: the id, the action, and the click's
    // token on fd 3 after a moment; ptyxis records how it was started
    let stub = |id: &str, act: &str, tok: &str| {
        t.stub(
            "notify-send",
            &format!(
                "#!/bin/sh\nprintf '%s\\0' \"$@\" > \"$T/notify.args\"\nprintf '%s\\n' '{id}' '{act}'\nsleep 0.3\n[ -n '{tok}' ] && printf '%s' '{tok}' >&3\nexit 0\n"
            ),
        );
        t.stub("ptyxis", "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$T/ptyxis.args\"\nprintf '%s' \"$XDG_ACTIVATION_TOKEN\" > \"$T/ptyxis.token\"\n");
    };
    let run_script = || {
        let mut v: Vec<&str> = vec!["-c", &script];
        v.extend(args.iter().map(String::as_str));
        let st = t.cmd("sh", &v).stdin(Stdio::null()).status().unwrap();
        assert!(st.success());
    };
    let idf = args[6].clone();
    stub("41", "", "");
    run_script();
    assert_eq!(fs::read_to_string(&idf).unwrap(), "41\n");
    assert!(!t.read("notify.args").contains("--replace-id"));
    assert!(!t.p("ptyxis.args").exists());
    stub("41", "attach", "gnome-shell//1-2-host_TIME3");
    run_script();
    let na = nul_words(&t.read("notify.args"));
    assert!(na.contains(&"--replace-id=41".to_string()), "{na:?}");
    assert!(na.contains(&"--activation-token-fd=3".to_string()), "{na:?}");
    let me = fs::canonicalize(BIN).unwrap().to_string_lossy().into_owned();
    assert_eq!(t.read("ptyxis.args"), format!("-s\n--new-window\n--\n{me}\nagent\nrun\nclaude\n--tmux\nwork\n"));
    assert_eq!(t.read("ptyxis.token"), "gnome-shell//1-2-host_TIME3");
    assert!(!Path::new(&idf).exists());
}

#[test]
fn with_the_agents_app_installed_open_goes_to_the_session_there_with_the_clicks_token() {
    let t = T::new();
    write_exe(&t.p("pulsar-agents"), "#!/bin/sh\nexit 0\n");
    t.session("work", "claude", "");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    assert_eq!(t.notify("work").status, 0);
    assert_eq!(t.sd_arg(7), t.s("pulsar-agents"));
    assert_eq!(t.sd_arg(8), "1");
    // installed: the bus isn't asked
    assert_eq!(t.read("gdbus.log"), "");
}

#[test]
fn with_the_agents_app_running_from_anywhere_open_goes_to_it_on_the_session_bus_and_open_in_terminal_is_the_other_button(
) {
    let mut t = T::new();
    t.session("work", "claude", "");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    t.notify("work");
    assert_eq!((t.sd_arg(7).as_str(), t.sd_arg(8).as_str()), ("", "0"));
    t.set("APP_RUNNING", "1");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    t.notify("work");
    assert_eq!((t.sd_arg(7).as_str(), t.sd_arg(8).as_str()), ("", "1"));
    assert_eq!(
        t.read("gdbus.log").lines().last(),
        Some("call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.NameHasOwner digital.arclight.Pulsar.Agents")
    );
}

#[test]
fn a_permission_prompt_says_what_claude_asked_its_60_second_still_waiting_does_not_repeat_stop() {
    let t = T::new();
    t.session("work", "claude", "");
    t.note(
        "work",
        r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}"#,
    );
    t.notify("work");
    assert_eq!(t.sd_arg(1), "work: Claude Code needs you");
    assert_eq!(t.sd_arg(2), "Claude needs your permission to use Bash\nIn ~/code/proj");
    assert_eq!(t.opt("work", "@pulsar-alert").as_deref(), Some("Notification"));
    t.note(
        "work",
        r#"{"hook_event_name":"Notification","notification_type":"idle_prompt","message":"Claude is waiting for your input"}"#,
    );
    let r = t.notify("work");
    assert_eq!(r.status, 0);
    assert!(t.sd().is_empty(), "{:?}", t.sd());
    // the note is read at most 64 KiB of it (safe_fs cat --max 65536):
    // past that, what Claude said is never reached
    let ask = r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}"#;
    t.note("work", &format!("{}{ask}", " ".repeat(65536 - ask.len())));
    t.notify("work");
    assert_eq!(t.sd_arg(1), "work: Claude Code needs you");
    t.note("work", &format!("{}{ask}", " ".repeat(65537 - ask.len())));
    t.notify("work");
    assert_eq!(t.sd_arg(1), "work: Claude Code wants your attention");
}

#[test]
fn nothing_while_you_look_at_it_an_old_note_or_none_is_just_a_bell() {
    let t = T::new();
    t.session("work", "claude", "");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    t.write("tmux/pulsar-agents/clients", "work\tattached,focused,UTF-8\n");
    t.notify("work");
    assert!(t.sd().is_empty());
    // still marked: it waits for you
    assert_eq!(t.opt("work", "@pulsar-alert").as_deref(), Some("Stop"));
    // attached, but the terminal is in the background; the focused one
    // shows another session
    t.write("tmux/pulsar-agents/clients", "work\tattached,UTF-8\nother\tattached,focused,UTF-8\n");
    t.notify("work");
    assert_eq!(t.sd_arg(1), "work: Claude Code is done");
    mtime_ago(&t.p(&format!("{}/id-work.json", t.alerts())), 120);
    t.notify("work");
    assert_eq!(t.sd_arg(1), "work: Claude Code wants your attention");
    assert_eq!(t.sd_arg(2), "In ~/code/proj");
    assert_eq!(t.opt("work", "@pulsar-alert").as_deref(), Some("bell"));
    // a session that is not running: nothing at all
    fs::remove_file(t.p("tmux/pulsar-agents/work.live")).unwrap();
    let r = t.notify("work");
    assert_eq!(r.status, 0);
    assert!(t.sd().is_empty());
}

#[test]
fn a_sandboxed_claudes_note_is_read_from_the_sandboxs_home_and_only_a_sandboxed_ones() {
    let t = T::new();
    t.session("work", "claude", "");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    t.write(
        "home/.local/share/pulsar/sandbox/claude/.local/state/pulsar/agent-alerts/id-work.json",
        r#"{"hook_event_name":"Notification","message":"from the sandbox"}"#,
    );
    t.notify("work");
    assert_eq!(t.sd_arg(2), "In ~/code/proj");
    t.write(
        &format!("{}/work.session", t.rec()),
        &format!("agent=claude\ndir={}\nid=id-work\nsandbox=on\n", t.s("home/code/proj")),
    );
    t.notify("work");
    assert_eq!(t.sd_arg(2), "from the sandbox\nIn ~/code/proj");
    // a link there is never followed
    let sb = t.p("home/.local/share/pulsar/sandbox/claude/.local/state/pulsar/agent-alerts/id-work.json");
    fs::remove_file(&sb).unwrap();
    std::os::unix::fs::symlink(t.p(&format!("{}/id-work.json", t.alerts())), &sb).unwrap();
    t.notify("work");
    assert_eq!(t.sd_arg(1), "work: Claude Code wants your attention");
}

#[test]
fn the_pane_knows_its_terminal_for_the_hooks_an_agy_or_codex_bell_says_its_waiting() {
    let t = T::new();
    t.session("work", "agy", "");
    // a bell alone (its output could ring one) isn't the turn's end
    t.notify("work");
    assert_eq!(t.sd_arg(1), "work: Antigravity CLI wants your attention");
    // Pulsar's own turn-end hook marks it first
    let mark = t.p(&format!("{}/work.turn", t.rec()));
    fs::write(&mark, "").unwrap();
    t.write("tmux/pulsar-agents/work.screen", "agy> \n");
    t.notify("work");
    assert_eq!(t.sd_arg(1), "work: Antigravity CLI is waiting for you");
    assert!(!mark.exists(), "the mark is taken");
    assert_eq!(t.opt("work", "@pulsar-alert").as_deref(), Some("Waiting"));
    // a second on, the screen the turn ended on is kept: its size and hash
    t.wait_for("the screen's key", || t.opt("work", "@pulsar-alert-screen").is_some());
    let k = t.opt("work", "@pulsar-alert-screen").unwrap();
    assert!(k.starts_with("80x24:") && k.len() == "80x24:".len() + 16, "{k}");
    // a mark that's old is no turn's end
    fs::write(&mark, "").unwrap();
    mtime_ago(&mark, 60);
    t.session("work", "codex", "");
    t.notify("work");
    assert_eq!(t.sd_arg(1), "work: Codex CLI wants your attention");
    assert!(mark.exists());
}

#[test]
fn agent_diff_last_turn_the_turn_that_ended_last_is_kept_for_the_session() {
    let mut t = T::new();
    t.set("PULSAR_UNDO_TURNS", "2");
    fs::create_dir_all(t.p("home/code/proj/.git")).unwrap();
    t.session("work", "claude", &format!("top={}\n", t.s("home/code/proj")));
    let refs = || {
        let r = t.read("home/code/proj/.git/refs.json");
        r.matches("refs/pulsar/turn/work/").count()
    };
    for n in 1..=3 {
        t.note("work", r#"{"hook_event_name":"Stop"}"#);
        assert_eq!(t.notify("work").status, 0);
        // the snapshot's last step lists them; past the limit, one goes
        t.wait_for("the turn's snapshot", || t.read("git.log").matches("\"for-each-ref\"").count() == n);
        if n == 3 {
            t.wait_for("the oldest trimmed", || t.read("git.log").contains("\"update-ref\", \"-d\""));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(refs(), n.min(2));
    }
    let r = t.read("home/code/proj/.git/refs.json");
    assert!(r.contains("pulsar: work turn ended "), "{r}");
    // every git call through ugit: the repository named, nothing it holds run
    let log = t.read("git.log");
    let first = log.lines().next().unwrap();
    assert!(first.contains(&format!("\"GIT_DIR\": \"{}/.git\"", t.s("home/code/proj"))), "{first}");
    assert!(first.contains("\"core.hooksPath=/dev/null\""), "{first}");
    assert!(log.contains("\"update-ref\", \"-d\", \"refs/pulsar/turn/work/"), "{log}");
    // a permission question is no turn's end
    let before = log.lines().count();
    t.note("work", r#"{"hook_event_name":"Notification","message":"may I?"}"#);
    t.notify("work");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(t.read("git.log").lines().count(), before);
}

// ---------------------------------------------------------------------------
// messages: what a turn's end does with them
// ---------------------------------------------------------------------------

const MSG: &str = r#"{"id":"m1","to":"work","from":"other","text":"hello there","auto":true,"at":1}"#;

#[test]
fn human_driven_delivery_no_mail_is_written_mail_left_lying_is_cleared() {
    let t = T::new();
    t.session("work", "claude", "");
    t.write(&format!("{}/work.mail", t.rec()), "x");
    t.write(&format!("{}/work.inbox", t.rec()), "x");
    t.write(&format!("{}/id-work.mail", t.alerts()), "x");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    t.notify("work");
    assert!(!t.p(&format!("{}/work.mail", t.rec())).exists());
    assert!(!t.p(&format!("{}/work.inbox", t.rec())).exists());
    assert!(!t.p(&format!("{}/id-work.mail", t.alerts())).exists());
    assert_eq!(t.sd_arg(1), "work: Claude Code is done");
}

#[test]
fn automatic_delivery_claude_the_message_waits_as_stops_own_answer_goes_once_and_the_bell_after_marks_it_read() {
    let t = T::new();
    t.write("home/.config/pulsar/agent.conf", "delivery = automatic\n");
    t.session("work", "claude", "");
    let m2 = r#"{"id":"m2","to":"work","from":"other","text":"[and another\r\nline","auto":true,"at":2}"#;
    t.write(&format!("{}/messages.log", t.rec()), &format!("{MSG}\nnot json\n{m2}\n"));
    // the Stop hook took the mail with m1 in it
    t.write(&format!("{}/id-work.mail.taken", t.alerts()), "{\"decision\":\"block\"}\nm1 \n[From ...]\n");
    t.write("tmux/pulsar-agents/work.opts", r#"{"@pulsar-alert": "Stop"}"#);
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    let r = t.notify("work");
    assert_eq!(r.status, 0, "{}", r.err);
    // what went is read, and it isn't waiting for anyone: no notification
    assert!(t.sd().is_empty());
    assert_eq!(t.read(&format!("{}/work.read", t.rec())), "m1\n");
    assert!(!t.p(&format!("{}/id-work.mail.taken", t.alerts())).exists());
    assert_eq!(t.opt("work", "@pulsar-alert"), None);
    // what came since is the next mail: the hook's answer, its ids, the text
    let mail = t.read(&format!("{}/id-work.mail", t.alerts()));
    let text = "[From the agent session other, via Pulsar, id m2]\n [and another\nline";
    assert_eq!(
        mail,
        format!(
            "{{\"decision\":\"block\",\"reason\":\"{}\"}}\nm2 \n{text}\n",
            text.replace('\n', "\\n")
        )
    );
    // nothing taken by the next turn's end: Claude at its prompt, nobody
    // looking, so what waits is typed in, the mail taken back first
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    t.notify("work");
    assert!(t.sd().is_empty());
    assert_eq!(t.read("tmux/pulsar-agents/work.typed"), format!("{text}<Enter>"));
    assert!(!t.p(&format!("{}/id-work.mail", t.alerts())).exists());
    assert_eq!(t.read(&format!("{}/work.read", t.rec())), "m1\nm2\n");
}

#[test]
fn automatic_delivery_typed_at_the_agents_own_prompt_after_a_turn_never_while_watched_never_without_bracketed_paste() {
    let t = T::new();
    t.write("home/.config/pulsar/agent.conf", "delivery = automatic\n");
    t.session("work", "codex", "");
    t.write(&format!("{}/messages.log", t.rec()), &format!("{MSG}\n"));
    let mark = t.p(&format!("{}/work.turn", t.rec()));
    let typed = t.p("tmux/pulsar-agents/work.typed");
    // without bracketed paste: staged, and a notification
    t.write("tmux/pulsar-agents/work.paste", "0 0");
    fs::write(&mark, "").unwrap();
    t.notify("work");
    assert!(!typed.exists());
    assert_eq!(t.sd_arg(1), "work: Codex CLI is waiting for you");
    // (the screen's key, a second on, written before the next run)
    std::thread::sleep(Duration::from_millis(1500));
    // watched: staged, and no notification
    t.write("tmux/pulsar-agents/work.paste", "0 1");
    t.write("tmux/pulsar-agents/clients", "work\tattached,focused\n");
    fs::write(&mark, "").unwrap();
    t.notify("work");
    assert!(!typed.exists());
    assert!(t.sd().is_empty());
    std::thread::sleep(Duration::from_millis(1500));
    // at its prompt after a turn, nobody looking: typed in, then Enter
    t.write("tmux/pulsar-agents/clients", "");
    fs::write(&mark, "").unwrap();
    let r = t.notify("work");
    assert_eq!(r.status, 0, "{}", r.err);
    assert_eq!(fs::read_to_string(&typed).unwrap(), "[From the agent session other, via Pulsar, id m1]\nhello there<Enter>");
    assert!(t.sd().is_empty());
    assert_eq!(t.read(&format!("{}/work.read", t.rec())), "m1\n");
    assert_eq!(t.opt("work", "@pulsar-alert"), None);
    // read: never typed again
    fs::write(&mark, "").unwrap();
    t.notify("work");
    assert_eq!(fs::read_to_string(&typed).unwrap().matches("<Enter>").count(), 1);
    // the session's lock and the log's were both taken, by number
    let calls = t.read("tmux/calls");
    assert!(calls.contains("[\"-L\", \"pulsar-agents\", \"load-buffer\", \"-b\", \"pulsar-message\", \"-\"]"), "{calls}");
}

#[test]
fn notify_refuses_a_name_that_isnt_a_session_and_root() {
    let t = T::new();
    for bad in ["", "a b", "../x", "x;y", "é"] {
        let r = t.notify(bad);
        assert_eq!(r.status, 1, "{bad:?}");
        assert_eq!(r.err, "pulsar: usage: pulsar agent notify <session> (tmux runs this)\n");
    }
    // no tmux: nothing to say, and nothing said
    t.session("work", "claude", "");
    fs::remove_file(t.p("stub/tmux")).unwrap();
    let r = t.notify("work");
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (0, "", ""));
    assert!(!t.p(&format!("{}/work.lock", t.rec())).exists());
    if root() {
        let o = Command::new(BIN)
            .args(["agent", "notify", "work"])
            .env_clear()
            .env("PATH", format!("{}:{}", t.s("stub"), t.s("tools")))
            .env("HOME", t.s("home"))
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(1));
        assert_eq!(String::from_utf8_lossy(&o.stderr), "pulsar: 'agent notify' configures your session, so run it without sudo\n");
    }
}

#[test]
fn a_turn_starting_clears_waiting_and_says_nothing() {
    let t = T::new();
    t.session("work", "claude", "");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    t.notify("work");
    assert_eq!(t.opt("work", "@pulsar-alert").as_deref(), Some("Stop"));
    for e in ["UserPromptSubmit", "PostToolUse"] {
        t.note("work", &format!("{{\"hook_event_name\":\"{e}\"}}"));
        let r = t.notify("work");
        assert_eq!(r.status, 0);
        assert!(t.sd().is_empty());
        assert_eq!(t.opt("work", "@pulsar-alert"), None);
    }
}

#[test]
fn without_systemd_run_or_a_known_agent_a_plain_notification() {
    let t = T::new();
    t.session("work", "", "");
    fs::remove_file(t.p(&format!("{}/work.session", t.rec()))).unwrap();
    t.write(&format!("{}/work.session", t.rec()), &format!("dir={}\ntitle=-dash first\n", t.s("home/code/proj")));
    t.notify("work");
    assert!(t.sd().is_empty());
    assert_eq!(
        nul_words(&t.read("plain.args")),
        ["--app-name=Pulsar", "--icon=digital.arclight.Pulsar.Agents", "--", "-dash first: The agent wants your attention", "In ~/code/proj"]
    );
    // no notify-send at all: marked, and nothing else
    fs::remove_file(t.p("stub/notify-send")).unwrap();
    t.notify("work");
    assert!(!t.p("plain.args").exists());
    assert_eq!(t.opt("work", "@pulsar-alert").as_deref(), Some("bell"));
}

#[test]
fn automatic_delivery_never_types_while_claude_asks_a_permission_question() {
    // a Notification is Claude asking, not at its prompt: what waits stays
    let t = T::new();
    t.write("home/.config/pulsar/agent.conf", "delivery = automatic\n");
    t.session("work", "claude", "");
    t.write(&format!("{}/messages.log", t.rec()), &format!("{MSG}\n"));
    let typed = t.p("tmux/pulsar-agents/work.typed");
    t.note("work", r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}"#);
    let r = t.notify("work");
    assert_eq!(r.status, 0, "{}", r.err);
    assert!(!typed.exists());
    assert_eq!(t.sd_arg(1), "work: Claude Code needs you");
    assert_eq!(t.read(&format!("{}/work.read", t.rec())), "");
    assert!(!t.read("tmux/calls").contains("paste-buffer"), "{}", t.read("tmux/calls"));
}

#[test]
fn the_background_parts_of_a_run_never_hold_the_sessions_lock() {
    // the turn's snapshot (a slow git here) runs on after notify returns:
    // with the session's lock closed in it, as the bash's subshell closes
    // it, so the next bell isn't kept waiting
    let t = T::new();
    fs::create_dir_all(t.p("home/code/proj/.git")).unwrap();
    t.session("work", "claude", &format!("top={}\n", t.s("home/code/proj")));
    fs::rename(t.p("stub/git"), t.p("stub/git.real")).unwrap();
    t.stub("git", "#!/bin/sh\n[ -e \"$T/slept\" ] || { touch \"$T/slept\"; sleep 2; }\nexec \"$T/stub/git.real\" \"$@\"\n");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    assert_eq!(t.notify("work").status, 0);
    let lock = t.s(&format!("{}/work.lock", t.rec()));
    let free = t.cmd(&t.s("tools/flock"), &["-n", &lock, "true"]).stdin(Stdio::null()).status().unwrap();
    assert!(free.success(), "the session's lock is held");
    t.wait_for("the turn's snapshot", || t.read("git.log").contains("\"for-each-ref\""));
}

#[test]
fn a_turn_snapshot_reads_undo_max_bytes_as_bash_arithmetic_does() {
    // $((UNDO_MAX_BYTES / 1048576)) for an untracked file over it: a name
    // nothing sets is set -u's error, which ends the background subshell
    // before any snapshot; 04000000 is octal, 1 MB
    let mut t = T::new();
    fs::create_dir_all(t.p("home/code/proj/.git")).unwrap();
    fs::write(t.p("home/code/proj/big"), vec![b'x'; 4_000_001]).unwrap();
    t.session("work", "claude", &format!("top={}\n", t.s("home/code/proj")));
    t.set("GIT_OTHERS", "big");
    t.set("PULSAR_UNDO_MAX_BYTES", "abc");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    assert_eq!(t.notify("work").status, 0);
    t.wait_for("the untracked files listed", || t.read("git.log").contains("\"--others\""));
    std::thread::sleep(Duration::from_millis(500));
    let refs = t.read("home/code/proj/.git/refs.json");
    assert!(!refs.contains("refs/pulsar/turn/"), "{refs}");
    t.set("PULSAR_UNDO_MAX_BYTES", "04000000");
    t.notify("work");
    t.wait_for("the turn's snapshot", || t.read("home/code/proj/.git/refs.json").contains("refs/pulsar/turn/work/"));
    let refs = t.read("home/code/proj/.git/refs.json");
    assert!(refs.contains("Not in it (untracked, over 1 MB):\\nbig"), "{refs}");
}

#[test]
fn a_nul_in_what_jq_reads_out_of_claudes_note_is_the_shells_warning() {
    // `event=$(jq ... 2>/dev/null)`: the shell drops the NUL and says so,
    // once a substitution, whatever jq's stderr does
    let t = T::new();
    t.session("work", "claude", "");
    t.note("work", r#"{"hook_event_name":"St\u0000op","message":"a\u0000b"}"#);
    let r = t.notify("work");
    assert_eq!(r.status, 0);
    let w = "pulsar: warning: command substitution: ignored null byte in input\n";
    assert_eq!(r.err, format!("{w}{w}"));
    assert_eq!(t.sd_arg(1), "work: Claude Code is done");
}

#[test]
fn a_home_that_isnt_utf8_gets_its_mail_where_it_is() {
    // the mail's folder from dirname, as bytes: nothing made under a
    // U+FFFD spelling of the home folder
    use std::os::unix::ffi::OsStrExt;
    let t = T::new();
    t.write("home/.config/pulsar/agent.conf", "delivery = automatic\n");
    t.session("work", "claude", "");
    let m2 = r#"{"id":"m2","to":"work","from":"other","text":"two","auto":true,"at":2}"#;
    t.write(&format!("{}/messages.log", t.rec()), &format!("{MSG}\n{m2}\n"));
    t.write(&format!("{}/id-work.mail.taken", t.alerts()), "{\"decision\":\"block\"}\nm1 \n[From ...]\n");
    t.note("work", r#"{"hook_event_name":"Stop"}"#);
    let h = [t.s("h").as_bytes(), b"\xff"].concat();
    std::os::unix::fs::symlink(t.p("home"), std::ffi::OsStr::from_bytes(&h)).unwrap();
    let o = t
        .cmd(BIN, &["agent", "notify", "work"])
        .env("HOME", std::ffi::OsStr::from_bytes(&h))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(t.read(&format!("{}/id-work.mail", t.alerts())).contains("two"));
    assert!(!t.p("h\u{fffd}").exists());
}
