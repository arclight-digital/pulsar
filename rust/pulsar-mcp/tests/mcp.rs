//! The MCP protocol pulsar-mcp speaks, and that each tool is the CLI's own
//! --json answer: tests/mcp.bats' cases, against the binary. The CLI is a
//! stand-in that records what it was asked, as the bats file's is.

use pulsar_mcp::json::{self, Value};
use pulsar_mcp::pystr::PyStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-mcp");

const STUB: &str = r#"#!/bin/sh
echo "$*" >> "$CLI_LOG"
case "$*" in
    # as the CLI does: the session's record, when the agent's environment names one
    "agent whoami") if [ -n "${WHOAMI:-}" ]; then echo "$WHOAMI"
        elif [ -n "${PULSAR_SESSION_RECORD:-}" ]; then basename "$PULSAR_SESSION_RECORD" .session
        else echo "not in an agent session" >&2; exit 1; fi ;;
    "--json agent sessions") echo '[{"name":"a","agent":"claude","state":"running","dir":"/p","usage":{"x":1},"archived":null},{"name":"old","archived":5}]' ;;
    *"update --check"*) echo '{"status":"available"}'; exit 10 ;;
    *doctor*) echo '{"checks":[],"ok":false}'; exit 1 ;;
    *) echo '{"ok":true}' ;;
esac
"#;

const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#;

struct Env {
    dir: PathBuf,
}

fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The harmless tools the stand-ins use, linked into `dir/bin`: the tests'
/// PATH is the stand-in folder and that one, never /usr/bin or /bin, so no
/// case can reach a real system tool.
const TOOLS: [&str; 3] = ["basename", "env", "sleep"];

fn link_tools(dir: &Path) {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    for tool in TOOLS {
        let found = std::env::split_paths(&path)
            .map(|d| d.join(tool))
            .find(|p| p.is_file())
            .unwrap_or_else(|| panic!("no {tool} to link"));
        std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
    }
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("pulsar-mcp-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        link_tools(&dir);
        script(&dir.join("pulsar"), STUB);
        std::fs::write(dir.join("AGENTS.md"), "# This machine runs Pulsar\r\nsecond line\rthird\n").unwrap();
        Env { dir }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("cli.log")).unwrap_or_default()
    }

    fn clear_log(&self) {
        let _ = std::fs::remove_file(self.dir.join("cli.log"));
    }

    /// The server's environment: the stand-in CLI, its log, a guide, no
    /// release file, not the session these tests run in, and a PATH of the
    /// stand-in folder and the linked tools only.
    fn command(&self, program: &Path, whoami: Option<&str>) -> Command {
        let mut c = Command::new(program);
        c.env("PATH", format!("{}:{}", self.dir.display(), self.dir.join("bin").display()))
            .env("PULSAR_CLI", self.dir.join("pulsar"))
            .env("CLI_LOG", self.dir.join("cli.log"))
            .env("PULSAR_AGENTS_MD", self.dir.join("AGENTS.md"))
            .env("PULSAR_RELEASE_FILE", self.dir.join("no-release"))
            .env_remove("PULSAR_SESSION_RECORD")
            .env_remove("WHOAMI");
        if let Some(w) = whoami {
            c.env("WHOAMI", w);
        }
        c
    }

    /// Send JSON-RPC lines, get the raw replies back.
    fn raw(&self, whoami: Option<&str>, input: &[u8]) -> String {
        use std::io::Write;
        let mut child = self
            .command(Path::new(BIN), whoami)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0));
        String::from_utf8(out.stdout).unwrap()
    }

    /// Send JSON-RPC lines, get the replies back, parsed.
    fn rpc(&self, whoami: Option<&str>, lines: &[&str]) -> Vec<Value> {
        let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
        self.raw(whoami, input.as_bytes()).lines().map(parse).collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A pty, both ends close-on-exec from the start: the tests run in parallel,
/// and a server another test spawns must not hold this one's master open.
fn pty() -> (i32, i32) {
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        assert!(master >= 0);
        assert_eq!(libc::grantpt(master), 0);
        assert_eq!(libc::unlockpt(master), 0);
        let mut name = [0 as libc::c_char; 128];
        assert_eq!(libc::ptsname_r(master, name.as_mut_ptr(), name.len()), 0);
        let slave = libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        assert!(slave >= 0);
        (master, slave)
    }
}

fn parse(line: &str) -> Value {
    json::parse(&PyStr::from(line)).unwrap_or_else(|e| panic!("not JSON ({e:?}): {line}"))
}

/// v[k1][k2]..., where a key of digits indexes a list.
fn at<'a>(v: &'a Value, path: &[&str]) -> &'a Value {
    let mut v = v;
    for k in path {
        v = match v {
            Value::Object(o) => o.get(k).unwrap_or_else(|| panic!("no {k} in {}", json::dumps(v))),
            Value::Array(a) => &a[k.parse::<usize>().unwrap()],
            _ => panic!("can't take {k} of {}", json::dumps(v)),
        };
    }
    v
}

fn string(v: &Value) -> String {
    match v {
        Value::Str(s) => s.lossy(),
        _ => panic!("not a string: {}", json::dumps(v)),
    }
}

fn int(v: &Value) -> i64 {
    match v {
        Value::Int(d) => d.parse().unwrap(),
        _ => panic!("not an int: {}", json::dumps(v)),
    }
}

/// result.content[0].text
fn text(reply: &Value) -> String {
    string(at(reply, &["result", "content", "0", "text"]))
}

fn is_error(reply: &Value) -> bool {
    *at(reply, &["result", "isError"]) == Value::Bool(true)
}

fn call(id: u32, name: &str, args: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#)
}

fn has_line(log: &str, line: &str) -> bool {
    log.lines().any(|l| l == line)
}

#[test]
fn initialize_names_the_server_and_keeps_a_protocol_version_it_knows() {
    let env = Env::new("init");
    let r = &env.rpc(None, &[INIT])[0];
    assert_eq!(string(at(r, &["result", "serverInfo", "name"])), "pulsar");
    assert_eq!(string(at(r, &["result", "protocolVersion"])), "2025-06-18");
    assert!(matches!(at(r, &["result", "capabilities", "tools"]), Value::Object(_)));
    let r = &env.rpc(None, &[r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#])[0];
    assert_eq!(string(at(r, &["result", "protocolVersion"])), "2025-06-18");
    let r = &env.rpc(None, &[r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#])[0];
    assert_eq!(string(at(r, &["result", "protocolVersion"])), "2024-11-05");
}

#[test]
fn notifications_get_no_reply_and_an_unknown_method_is_method_not_found() {
    let env = Env::new("notify");
    let out = env.rpc(None, &[r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, r#"{"jsonrpc":"2.0","id":7,"method":"nope"}"#]);
    assert_eq!(out.len(), 1);
    assert_eq!(int(at(&out[0], &["id"])), 7);
    assert_eq!(int(at(&out[0], &["error", "code"])), -32601);
}

#[test]
fn the_tools_that_change_things_are_marked_so_and_none_of_them_is_a_root_command() {
    let env = Env::new("list");
    let r = &env.rpc(None, &[r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#])[0];
    let Value::Array(tools) = at(r, &["result", "tools"]) else { panic!() };
    let writes: Vec<String> = tools
        .iter()
        .filter(|t| *at(t, &["annotations", "readOnlyHint"]) != Value::Bool(true))
        .map(|t| string(at(t, &["name"])))
        .collect();
    assert_eq!(writes, ["session_message", "job_start", "machine_job", "machine_run", "machine_fetch", "job_stop", "theme_set"]);
    let names: Vec<String> = tools.iter().map(|t| string(at(t, &["name"]))).collect();
    for n in ["update", "rollback", "checkpoint", "guard", "pin", "pin_on"] {
        assert!(!names.iter().any(|x| x == n), "{n} offered");
    }
}

#[test]
fn a_tool_is_the_clis_json_answer_and_exit_codes_that_are_answers_are_not_errors() {
    let env = Env::new("answers");
    let out = env.rpc(None, &[&call(3, "doctor", r#"{"check":"crashes"}"#), &call(4, "update_check", "{}"), &call(5, "status", "{}")]);
    assert!(!is_error(&out[0]) && !is_error(&out[1]) && !is_error(&out[2]));
    assert_eq!(string(at(&parse(&text(&out[1])), &["status"])), "available");
    assert_eq!(text(&out[2]), r#"{"ok":true}"#);
    let log = env.log();
    assert!(has_line(&log, "--json doctor crashes"), "{log}");
    assert!(has_line(&log, "--json update --check"), "{log}");
}

#[test]
fn a_cli_that_fails_or_cannot_start_is_an_error_answer() {
    let env = Env::new("fails");
    // exit 1 is an answer for doctor, not for status
    script(&env.dir.join("pulsar"), "#!/bin/sh\necho ' out '; echo err >&2; exit 1\n");
    let out = env.rpc(None, &[&call(1, "doctor", "{}"), &call(2, "status", "{}")]);
    assert!(!is_error(&out[0]));
    assert!(is_error(&out[1]));
    assert_eq!(text(&out[1]), "out");
    // nothing on stdout: stderr is the answer
    script(&env.dir.join("pulsar"), "#!/bin/sh\necho ' why\r\n' >&2; exit 3\n");
    assert_eq!(text(&env.rpc(None, &[&call(1, "status", "{}")])[0]), "why");
    // a CLI with no #! line is not run through a shell
    script(&env.dir.join("pulsar"), "echo hi\n");
    let r = &env.rpc(None, &[&call(1, "status", "{}")])[0];
    assert!(is_error(r));
    assert_eq!(text(r), format!("could not run pulsar: [Errno 8] Exec format error: '{}'", env.dir.join("pulsar").display()));
    std::fs::remove_file(env.dir.join("pulsar")).unwrap();
    let r = &env.rpc(None, &[&call(1, "status", "{}")])[0];
    assert_eq!(text(r), format!("could not run pulsar: [Errno 2] No such file or directory: '{}'", env.dir.join("pulsar").display()));
}

#[test]
fn output_that_is_not_utf8_is_an_internal_error_as_python_raised() {
    let env = Env::new("utf8");
    script(&env.dir.join("pulsar"), "#!/bin/sh\nprintf 'ok\\377'\n");
    let r = &env.rpc(None, &[&call(9, "status", "{}")])[0];
    assert_eq!(int(at(r, &["error", "code"])), -32603);
    assert_eq!(
        string(at(r, &["error", "message"])),
        "internal error: 'utf-8' codec can't decode byte 0xff in position 2: invalid start byte"
    );
}

#[test]
fn theme_set_passes_a_slug_and_no_flags_it_did_not_mean() {
    let env = Env::new("theme");
    let out = env.rpc(None, &[&call(5, "theme_set", r#"{"theme":"nord","variant":"dark"}"#), &call(6, "theme_set", r#"{"theme":"--help"}"#)]);
    let log = env.log();
    assert!(has_line(&log, "theme set nord --no-restart --variant dark"), "{log}");
    assert_eq!(log.matches("theme set").count(), 1, "{log}");
    assert!(is_error(&out[1]));
}

#[test]
fn the_guide_is_a_resource() {
    let env = Env::new("guide");
    let out = env.rpc(None, &[
        r#"{"jsonrpc":"2.0","id":8,"method":"resources/read","params":{"uri":"pulsar://guide"}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"resources/read","params":{"uri":"pulsar://nope"}}"#,
    ]);
    // read as Python's open() reads text: "\r\n" and "\r" are "\n"
    assert_eq!(string(at(&out[0], &["result", "contents", "0", "text"])), "# This machine runs Pulsar\nsecond line\nthird\n");
    assert_eq!(int(at(&out[1], &["error", "code"])), -32602);
    std::fs::remove_file(env.dir.join("AGENTS.md")).unwrap();
    let r = &env.rpc(None, &[r#"{"jsonrpc":"2.0","id":8,"method":"resources/read","params":{"uri":"pulsar://guide"}}"#])[0];
    assert_eq!(
        string(at(r, &["error", "message"])),
        format!("no guide in this image: [Errno 2] No such file or directory: '{}'", env.dir.join("AGENTS.md").display())
    );
}

#[test]
fn a_line_that_is_not_json_gets_a_parse_error_and_the_server_keeps_going() {
    let env = Env::new("parse");
    let out = env.rpc(None, &["not json", INIT]);
    assert_eq!(int(at(&out[0], &["error", "code"])), -32700);
    assert_eq!(string(at(&out[1], &["result", "serverInfo", "name"])), "pulsar");
}

/// The replies the Python original gave, byte for byte, to lines that never
/// reach the CLI: the JSON's spacing, escapes, key order and number forms,
/// the tool list, and the error texts.
#[test]
fn replies_are_byte_for_byte_the_originals() {
    let env = Env::new("golden");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let input = std::fs::read(fixtures.join("protocol.in")).unwrap();
    let want = std::fs::read_to_string(fixtures.join("protocol.out")).unwrap();
    let mut c = env.command(Path::new(BIN), None);
    c.env("PULSAR_CLI", "/nonexistent/pulsar").env("PULSAR_AGENTS_MD", "/nonexistent/AGENTS.md");
    let got = feed(c, &input);
    for (n, (g, w)) in got.lines().zip(want.lines()).enumerate() {
        assert_eq!(g, w, "reply {n}");
    }
    assert_eq!(got, want);
}

fn feed(mut c: Command, input: &[u8]) -> String {
    use std::io::Write;
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn the_release_is_the_files_stripped_text_or_dev() {
    let env = Env::new("release");
    std::fs::write(env.dir.join("release"), " 26.11.1\r\n").unwrap();
    let mut c = env.command(Path::new(BIN), None);
    c.env("PULSAR_RELEASE_FILE", env.dir.join("release"));
    let r = parse(feed(c, format!("{INIT}\n").as_bytes()).trim_end());
    assert_eq!(string(at(&r, &["result", "serverInfo", "version"])), "26.11.1");
    let r = &env.rpc(None, &[INIT])[0];
    assert_eq!(string(at(r, &["result", "serverInfo", "version"])), "dev");
}

#[test]
fn run_by_hand_in_a_terminal_it_says_what_it_is_and_ctrl_c_leaves_no_traceback() {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    let env = Env::new("pty");
    let (master, slave) = pty();
    let fd = |n| unsafe { Stdio::from(OwnedFd::from_raw_fd(libc::fcntl(n, libc::F_DUPFD_CLOEXEC, 0))) };
    let mut c = env.command(Path::new(BIN), None);
    c.stdin(fd(slave)).stdout(fd(slave)).stderr(fd(slave));
    // Ctrl-C as a terminal has it, whatever this test runner inherited
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
    let mut child = c.spawn().unwrap();
    unsafe { libc::close(slave) };
    let mut out = Vec::new();
    let drain = |out: &mut Vec<u8>, until: std::time::Instant, stop_at_banner: bool| {
        while std::time::Instant::now() < until {
            let mut p = libc::pollfd { fd: master, events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut p, 1, 200) } > 0 {
                let mut buf = [0u8; 4096];
                let n = unsafe { libc::read(master, buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    return;
                }
                out.extend_from_slice(&buf[..n as usize]);
            }
            if stop_at_banner && String::from_utf8_lossy(out).contains("waiting for JSON-RPC") {
                return;
            }
        }
    };
    drain(&mut out, std::time::Instant::now() + std::time::Duration::from_secs(20), true);
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    let status = child.wait().unwrap();
    drain(&mut out, std::time::Instant::now() + std::time::Duration::from_millis(500), false);
    unsafe { libc::close(master) };
    let out = String::from_utf8_lossy(&out);
    assert!(out.contains("waiting for JSON-RPC"), "{out}");
    assert!(!out.contains("Traceback") && !out.contains("panicked"), "{out}");
    assert_eq!(status.code(), Some(130), "{out}");
}

#[test]
fn sessions_this_machines_archived_left_out_and_which_one_is_calling() {
    let env = Env::new("sessions");
    let r = &env.rpc(Some("me"), &[&call(3, "sessions", "{}")])[0];
    let t = parse(&text(r));
    assert_eq!(string(at(&t, &["you"])), "me");
    let Value::Array(rows) = at(&t, &["sessions"]) else { panic!() };
    let names: Vec<String> = rows.iter().map(|r| string(at(r, &["name"]))).collect();
    assert_eq!(names, ["a"]);
    let Value::Object(first) = &rows[0] else { panic!() };
    assert!(first.get("usage").is_none());
    // the keys it keeps, in its order, nulls for what the row lacks
    assert_eq!(
        text(r),
        r#"{"you": "me", "sessions": [{"name": "a", "agent": "claude", "title": null, "state": "running", "waiting_for": null, "dir": "/p", "project": null, "worktree_of": null, "sandbox": null, "archived": null}]}"#
    );
}

#[test]
fn session_read_session_message_and_jobs_pass_names_that_cant_be_options_and_messages_say_who_sent_them() {
    let env = Env::new("names");
    let out = env.rpc(Some("me"), &[
        &call(1, "session_read", r#"{"name":"a","lines":20}"#),
        &call(2, "session_message", r#"{"name":"a","text":"--now hi"}"#),
        &call(3, "session_read", r#"{"name":"--now"}"#),
        &call(4, "job_start", r#"{"command":["python3","train.py","--epochs","3"],"dir":"/p","name":"train"}"#),
        &call(5, "job_start", r#"{"command":"rm -rf ~"}"#),
        &call(6, "job_log", r#"{"name":"train","lines":5}"#),
        &call(7, "job_stop", r#"{"name":"train"}"#),
    ]);
    let log = env.log();
    for line in [
        "--json agent read a --lines 20",
        "agent send a --from me -- --now hi",
        "job run --name train --dir /p --notify me -- python3 train.py --epochs 3",
        "job log train --lines 5",
        "job stop train",
    ] {
        assert!(has_line(&log, line), "{line} not in {log}");
    }
    assert!(!log.contains("read --now"), "{log}");
    assert_eq!(log.lines().filter(|l| l.starts_with("job run")).count(), 1, "{log}");
    assert!(is_error(&out[2]) && is_error(&out[4]));
    // outside a session: a message can't say who sent it, so it isn't sent; a job just isn't watched for you
    env.clear_log();
    let out = env.rpc(None, &[&call(1, "session_message", r#"{"name":"a","text":"x"}"#), &call(2, "job_start", r#"{"command":["make"],"notify_me":true}"#)]);
    let log = env.log();
    assert!(!log.contains("agent send"), "{log}");
    assert!(is_error(&out[0]));
    assert!(has_line(&log, "job run -- make"), "{log}");
}

#[test]
fn inbox_is_the_calling_sessions_replies_name_the_message_they_answer_and_only_an_id_can_be_one() {
    let env = Env::new("inbox");
    let out = env.rpc(Some("me"), &[
        &call(1, "inbox", r#"{"unread":true}"#),
        &call(2, "session_message", r#"{"name":"a","text":"done","reply_to":"m17-ab12"}"#),
        &call(3, "session_message", r#"{"name":"a","text":"x","reply_to":"--now"}"#),
    ]);
    let log = env.log();
    assert!(has_line(&log, "--json agent inbox me --unread"), "{log}");
    assert!(has_line(&log, "agent send a --from me --reply-to m17-ab12 -- done"), "{log}");
    assert_eq!(log.lines().filter(|l| l.starts_with("agent send")).count(), 1, "{log}");
    assert!(is_error(&out[2]));
    // outside a session there is no inbox to read
    env.clear_log();
    let r = &env.rpc(None, &[&call(1, "inbox", "{}")])[0];
    assert!(is_error(r));
    assert!(!env.log().contains("agent inbox"));
}

#[test]
fn machine_tools_send_work_only_with_names_that_cant_be_options_and_how_it_ends_to_this_session() {
    let env = Env::new("machines");
    let out = env.rpc(Some("me"), &[
        &call(1, "machines", "{}"),
        &call(2, "machine_job", r#"{"machine":"desk","command":["python3","train.py"],"name":"train"}"#),
        &call(3, "machine_run", r#"{"machine":"desk","agent":"claude","prompt":"--version please","sandbox":false}"#),
        &call(4, "machine_fetch", r#"{"machine":"desk","session":"s1","dir":"/p"}"#),
        &call(5, "machine_job", r#"{"machine":"-oProxyCommand=x","command":["true"]}"#),
        &call(6, "machine_job", r#"{"machine":"desk","command":"rm -rf ~"}"#),
        &call(7, "machine_run", r#"{"machine":"desk","agent":"--x","prompt":"p"}"#),
        &call(8, "machine_fetch", r#"{"machine":"desk","session":"-s"}"#),
        &call(9, "machine_job", r#"{"machine":"desk","command":["true"],"dir":"-x"}"#),
        &call(10, "machine_run", r#"{"machine":"desk","agent":"claude","prompt":"p","name":"a b"}"#),
    ]);
    let log = env.log();
    for line in [
        "--json machine check",
        "machine job desk --name train --notify me -- python3 train.py",
        "machine run desk claude --stage --prompt --version please",
        "machine fetch desk s1 --dir /p",
    ] {
        assert!(has_line(&log, line), "{line} not in {log}");
    }
    assert_eq!(log.lines().filter(|l| l.starts_with("machine ")).count(), 3, "{log}");
    assert!(out[4..10].iter().all(is_error));
}

#[test]
fn session_message_reaches_a_session_on_another_machine_by_session_at_machine_and_only_that_shape() {
    let env = Env::new("remote");
    env.rpc(Some("me"), &[
        &call(1, "session_message", r#"{"name":"train@desk","text":"done?"}"#),
        &call(2, "session_message", r#"{"name":"train@-o","text":"x"}"#),
        &call(3, "session_message", r#"{"name":"a@b@c","text":"x"}"#),
    ]);
    let log = env.log();
    assert!(has_line(&log, "agent send train@desk --from me -- done?"), "{log}");
    assert_eq!(log.lines().filter(|l| l.starts_with("agent send")).count(), 1, "{log}");
}

#[test]
fn an_argument_python_could_not_pass_is_an_internal_error_and_runs_nothing() {
    let env = Env::new("types");
    let out = env.rpc(Some("me"), &[
        &call(1, "doctor", r#"{"check":5}"#),
        &call(2, "machine_job", r#"{"machine":"desk","command":["t"],"name":5}"#),
        &call(3, "report", r#"{"lines":"abc"}"#),
        &call(4, "report", r#"{"crash":[1,"a'"],"lines":2.7}"#),
        &call(5, "theme_set", r#"{"theme":null}"#),
    ]);
    assert_eq!(string(at(&out[0], &["error", "message"])), "internal error: expected str, bytes or os.PathLike object, not int");
    assert_eq!(string(at(&out[1], &["error", "message"])), "internal error: expected str, bytes or os.PathLike object, not int");
    assert_eq!(string(at(&out[2], &["error", "message"])), "internal error: invalid literal for int() with base 10: 'abc'");
    let log = env.log();
    // str() and int() as Python applied them; a null theme is the slug "None"
    assert!(has_line(&log, "report --crash [1, \"a'\"] --lines 2"), "{log}");
    assert!(has_line(&log, "theme set None --no-restart"), "{log}");
    assert!(!log.contains("doctor") && !log.contains("machine job"), "{log}");
}

/// An agent in the agents toolbox, as the host sees it: the agent (its
/// record in its environment, or none) under conmon (the environment of
/// whoever ran toolbox run), and flatpak-spawn with a scrubbed environment
/// holding the pipe it handed over as stdin. The server runs under
/// flatpak-session-helper. Each part is a shell script named for it, so
/// /proc/<pid>/comm is that name.
fn boxed(env: &Env, helper: &str, record: Option<&str>) -> String {
    let t = &env.dir;
    script(
        &t.join("conmon"),
        "#!/bin/sh\nunset PULSAR_SESSION_RECORD\n[ -n \"$BOXED\" ] && export PULSAR_SESSION_RECORD=\"$BOXED\"\n\"$T/agent\"\nexit $?\n",
    );
    script(
        &t.join("agent"),
        "#!/bin/sh\nprintf '%s\\n' \"$REQ\" | {\n\
         exec 3<&0 </dev/null\n\
         env -i \"$T/bin/sleep\" 30 <&3 >/dev/null 2>&1 3<&- & spawn=$!\n\
         env -u PULSAR_SESSION_RECORD \"$HELPER\" \"$MCP\" <&3 3<&- & helper=$!\n\
         exec 3<&-\n\
         wait $helper; kill $spawn\n}\nexit 0\n",
    );
    script(&t.join(helper), "#!/bin/sh\n\"$@\" <&0 &\nexec 0<&-\nwait $!\n");
    let mut c = env.command(&t.join("conmon"), None);
    c.env("T", t)
        .env("HELPER", t.join(helper))
        .env("MCP", BIN)
        .env("REQ", call(1, "inbox", "{}"))
        .env("PULSAR_SESSION_RECORD", t.join("sessions/outer.session"))
        .env("BOXED", record.map(|r| t.join(r)).unwrap_or_default());
    String::from_utf8(c.output().unwrap().stdout).unwrap()
}

#[test]
fn an_agent_in_the_toolbox_is_known_by_its_session_though_flatpak_spawn_passes_on_nothing() {
    let env = Env::new("boxed");
    let out = boxed(&env, "flatpak-session-helper", Some("sessions/boxed.session"));
    let log = env.log();
    assert!(has_line(&log, "--json agent inbox boxed"), "{out}; {log}");
    assert!(!is_error(&parse(out.trim_end())), "{out}");
}

#[test]
fn only_under_flatpak_session_helper_and_never_by_the_shell_that_ran_toolbox_run() {
    let env = Env::new("unboxed");
    // not started through flatpak-spawn: the caller is its parent, which the CLI walks
    let out = boxed(&env, "other-helper", Some("sessions/boxed.session"));
    assert!(is_error(&parse(out.trim_end())), "{out}");
    // an agent in no session, started by toolbox run from one's shell
    env.clear_log();
    let out = boxed(&env, "flatpak-session-helper", None);
    assert!(is_error(&parse(out.trim_end())), "{out}");
    assert!(!env.log().contains("agent inbox"), "{}", env.log());
}

#[test]
fn the_cli_runs_with_no_color_set_whatever_the_server_was_given() {
    let env = Env::new("nocolor");
    script(&env.dir.join("pulsar"), "#!/bin/sh\necho \"NO_COLOR=${NO_COLOR-unset}\"\n");
    for given in [None, Some("0")] {
        let mut c = env.command(Path::new(BIN), None);
        match given {
            None => c.env_remove("NO_COLOR"),
            Some(v) => c.env("NO_COLOR", v),
        };
        let r = parse(feed(c, format!("{}\n", call(1, "status", "{}")).as_bytes()).trim_end());
        assert_eq!(text(&r), "NO_COLOR=1", "server given NO_COLOR={given:?}");
    }
}

/// The server's exit, stdout and stderr.
fn finish(child: std::process::Child) -> (Option<i32>, String, String) {
    let out = child.wait_with_output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_read_error_on_stdin_ends_the_server_as_pythons_oserror_did_and_the_line_it_cut_is_not_run() {
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    let env = Env::new("reset");
    // an agent on a socketpair that closes its end with the reply unread
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    let mut c = env.command(Path::new(BIN), None);
    c.stdin(Stdio::from(OwnedFd::from(theirs.try_clone().unwrap())))
        .stdout(Stdio::from(OwnedFd::from(theirs)))
        .stderr(Stdio::piped());
    let child = c.spawn().unwrap();
    drop(c);
    ours.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n").unwrap();
    ours.write_all(call(2, "status", "{}").as_bytes()).unwrap();
    // the reply has arrived, unread
    let mut p = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(&ours), events: libc::POLLIN, revents: 0 };
    assert_eq!(unsafe { libc::poll(&mut p, 1, 20_000) }, 1);
    drop(ours);
    let (code, _, err) = finish(child);
    assert_eq!(err, "ConnectionResetError: [Errno 104] Connection reset by peer\n");
    assert_eq!(code, Some(1));
    assert_eq!(env.log(), "", "the line the error cut off ran");
}

#[test]
fn a_terminal_that_goes_away_is_an_oserror_and_exit_1() {
    use std::io::{BufRead, Write};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    let env = Env::new("eio");
    let (master, slave) = pty();
    let mut c = env.command(Path::new(BIN), None);
    c.stdin(unsafe { Stdio::from(OwnedFd::from_raw_fd(slave)) }).stdout(Stdio::piped()).stderr(Stdio::piped());
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut child = c.spawn().unwrap();
    drop(c);
    let mut master = unsafe { std::fs::File::from_raw_fd(master) };
    master.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n").unwrap();
    let mut reply = String::new();
    std::io::BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut reply).unwrap();
    assert_eq!(reply, "{\"jsonrpc\": \"2.0\", \"id\": 1, \"result\": {}}\n");
    // Close the terminal only once the server is blocked in read() on it:
    // closed before that read starts, the hung-up terminal reads as end of
    // input (a clean exit, as Python's did then too), not EIO. Under load
    // that race failed this test 61 times in 400. A thread's
    // /proc/PID/task/TID/syscall starts with the syscall number (0, read)
    // and its first argument (the fd, 0); the server reads from a thread.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let reading = std::fs::read_dir(format!("/proc/{}/task", child.id()))
            .map(|d| {
                d.flatten().any(|t| {
                    let sc = std::fs::read_to_string(t.path().join("syscall")).unwrap_or_default();
                    let mut f = sc.split_whitespace();
                    f.next() == Some("0") && f.next() == Some("0x0")
                })
            })
            .unwrap_or(false);
        if reading {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the server never blocked reading its terminal");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    drop(master);
    let (code, _, err) = finish(child);
    assert_eq!(err.lines().last(), Some("OSError: [Errno 5] Input/output error"), "{err}");
    assert_eq!(code, Some(1));
}

#[test]
fn a_folder_as_stdin_stops_it_before_it_starts_as_python_did() {
    let env = Env::new("dirin");
    let mut c = env.command(Path::new(BIN), None);
    c.stdin(std::fs::File::open(&env.dir).unwrap()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let (code, out, err) = finish(c.spawn().unwrap());
    assert_eq!(err, "Fatal Python error: init_sys_streams: <stdin> is a directory, cannot continue\n");
    assert_eq!(out, "");
    assert_eq!(code, Some(1));
}

/// After a timeout the pipes are closed, as Popen's `with` closed them: a
/// grandchild that still holds one gets EPIPE on its next write, instead of
/// the server reading on for ever. A 1 s timeout here; run() passes 300.
#[test]
fn a_cli_that_times_out_is_killed_and_its_pipes_closed() {
    let env = Env::new("timeout");
    let cli = env.dir.join("pulsar");
    let (go, mark) = (env.dir.join("go"), env.dir.join("mark"));
    // the grandchild writes once the test says go (bounded at 60 s), so a
    // slow run_for on a loaded builder can't let it write too early
    script(
        &cli,
        &format!(
            "#!/bin/sh\n( trap '' PIPE; i=0; while [ ! -e '{g}' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done\n\
             echo late; echo $? > '{m}' ) &\nexec sleep 30\n",
            g = go.display(),
            m = mark.display()
        ),
    );
    // run in-process, so the stand-in gets the tests' PATH only by being given it
    let path = PyStr::from(format!("{}:{}", env.dir.display(), env.dir.join("bin").display()).as_str());
    let start = std::time::Instant::now();
    let (text, is_error) =
        pulsar_mcp::run::run_for(cli.as_os_str(), &[Value::Str(PyStr::from("status"))], &[0], Some(("PATH", &path)), 1).unwrap();
    std::fs::write(&go, "").unwrap();
    assert!(is_error);
    assert_eq!(text.lossy(), format!("could not run pulsar: Command '['{}', 'status']' timed out after 1 seconds", cli.display()));
    assert!(start.elapsed() < std::time::Duration::from_secs(25), "{:?}", start.elapsed());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::fs::read_to_string(&mark).map_or(true, |m| !m.ends_with('\n')) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let written = std::fs::read_to_string(&mark).unwrap();
    assert_ne!(written.trim(), "0", "the grandchild's write after the timeout succeeded");
}

/// The timeout covers the CLI's exit, not only its output: one that closes
/// stdout and stderr and keeps running ends the reading at once, and it is
/// the wait for its exit that times out, as communicate() raised
/// TimeoutExpired after its timeout.
#[test]
fn a_cli_that_closes_its_output_and_keeps_running_times_out_waiting_for_its_exit() {
    let env = Env::new("timeout-exit");
    let cli = env.dir.join("pulsar");
    script(&cli, "#!/bin/sh\nexec >&- 2>&-\nexec sleep 30\n");
    let path = PyStr::from(format!("{}:{}", env.dir.display(), env.dir.join("bin").display()).as_str());
    let start = std::time::Instant::now();
    let (text, is_error) =
        pulsar_mcp::run::run_for(cli.as_os_str(), &[Value::Str(PyStr::from("status"))], &[0], Some(("PATH", &path)), 1).unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(25), "waited for the exit: {:?}", start.elapsed());
    assert_eq!(text.lossy(), format!("could not run pulsar: Command '['{}', 'status']' timed out after 1 seconds", cli.display()));
    assert!(is_error);
}

/// A pipe, both ends close-on-exec (the tests run in parallel, and a server
/// another test spawns must not hold this one's ends open): (read, write).
fn pipe() -> (std::os::fd::OwnedFd, std::os::fd::OwnedFd) {
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    unsafe { (std::os::fd::OwnedFd::from_raw_fd(fds[0]), std::os::fd::OwnedFd::from_raw_fd(fds[1])) }
}

fn set_nonblocking(fd: &std::os::fd::OwnedFd) {
    use std::os::fd::AsRawFd;
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        assert_eq!(libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK), 0);
    }
}

/// No core file, whatever happens to the server.
fn no_core(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        c.pre_exec(|| {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            Ok(())
        });
    }
}

/// The server's exit, stdout and stderr, or None if it hasn't ended within
/// 20 s (then it is killed).
fn finish_within(mut child: std::process::Child) -> Option<(Option<i32>, String, String)> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Some(finish(child))
}

#[test]
fn a_non_blocking_stdin_that_runs_dry_ends_the_input_with_its_last_line_answered() {
    // Python 3.15 in the toolchain image, `for line in sys.stdin` over a
    // non-blocking pipe whose writer stays open: "a\nb\n" and "a\nb" both
    // give two lines, then the loop ends, exit 0
    use std::io::Write;
    let ping = |id: u32| format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"ping\"}}");
    for tail in ["\n", ""] {
        let env = Env::new(&format!("dry{}", tail.len()));
        let (read, write) = pipe();
        let mut writer = std::fs::File::from(write);
        writer.write_all(format!("{}\n{}{tail}", ping(1), ping(2)).as_bytes()).unwrap();
        set_nonblocking(&read);
        let mut c = env.command(Path::new(BIN), None);
        c.stdin(Stdio::from(read)).stdout(Stdio::piped()).stderr(Stdio::piped());
        no_core(&mut c);
        let child = c.spawn().unwrap();
        drop(c);
        // the writer stays open, so the end of the input is the read that
        // would block, never end-of-file
        let done = finish_within(child);
        drop(writer);
        let (code, out, err) = done.unwrap_or_else(|| panic!("tail {tail:?}: still reading after 20 s"));
        assert_eq!(
            out,
            "{\"jsonrpc\": \"2.0\", \"id\": 1, \"result\": {}}\n{\"jsonrpc\": \"2.0\", \"id\": 2, \"result\": {}}\n",
            "tail {tail:?}: {err}"
        );
        assert_eq!((code, err.as_str()), (Some(0), ""), "tail {tail:?}");
    }
}

#[test]
fn a_full_non_blocking_stdout_is_pythons_blocking_io_error_and_exit_120() {
    // Python 3.15: sys.stdout.flush() on a full non-blocking pipe raises
    // "BlockingIOError: [Errno 11] write could not complete without
    // blocking", and the flush at exit fails again: status 120
    use std::io::Write;
    let env = Env::new("full");
    let (read, write) = pipe();
    set_nonblocking(&write);
    let mut filler = std::fs::File::from(write.try_clone().unwrap());
    let chunk = [b'x'; 4096];
    while filler.write(&chunk).is_ok() {}
    drop(filler);
    let mut c = env.command(Path::new(BIN), None);
    c.stdin(Stdio::piped()).stdout(Stdio::from(write)).stderr(Stdio::piped());
    no_core(&mut c);
    let mut child = c.spawn().unwrap();
    drop(c);
    child.stdin.take().unwrap().write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n").unwrap();
    let done = finish_within(child);
    drop(read);
    let (code, _, err) = done.expect("still running after 20 s");
    assert_eq!(err, "BlockingIOError: [Errno 11] write could not complete without blocking\n");
    assert_eq!(code, Some(120));
}
