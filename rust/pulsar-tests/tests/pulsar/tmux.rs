// tests/pulsar.bats's cases 273 to 300: agent run --tmux, the sessions,
// attach, diff and undo, and Claude's notify hooks (a module of tests/pulsar.rs).
//
// Each runs as its bats case did, against PULSAR_CLI, with the bats file's
// tmux stand-in (tmux_env: sessions as files, every call logged). The one
// case that also asks real tmux does so only where /usr/bin/tmux is, on a
// server of its own that goes with the case.

use crate::agents::pulsar_2::*;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// The pane's exact argv (NUL-separated), as `mapfile -d ''` reads it.
fn argv(t: &Ctx, s: &str) -> Vec<String> {
    let raw = std::fs::read(t.p("TMUX_LIVE").join(format!(".{s}.argv"))).unwrap_or_default();
    let mut v: Vec<String> = raw.split(|b| *b == 0).map(|x| String::from_utf8_lossy(x).into_owned()).collect();
    if v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    v
}

/// agent_args: what the agent itself is handed, from the -- that `agent run`
/// ends its own options with; the --settings JSON shown as {settings}.
fn agent_args(t: &Ctx, s: &str) -> Vec<String> {
    let p = argv(t, s);
    let at = p.iter().position(|a| a == "--").unwrap_or_else(|| panic!("no -- in the pane: {}", p.join(" ")));
    let mut out = Vec::new();
    let mut prev = String::new();
    for a in &p[at + 1..] {
        out.push(if prev == "--settings" { "{settings}".to_string() } else { a.clone() });
        prev = a.clone();
    }
    out
}

/// `agent_args <s> | paste -sd' ' -`
fn args_line(t: &Ctx, s: &str) -> String {
    agent_args(t, s).join(" ")
}

/// pane: the pane command of a live session, one argument per line
fn pane_lines(t: &Ctx, s: &str) -> Vec<String> {
    t.pane(s).lines().map(String::from).collect()
}

/// `pane <s> | grep -qx -- <line>`
fn pane_has(t: &Ctx, s: &str, line: &str) -> bool {
    pane_lines(t, s).iter().any(|l| l == line)
}

fn rec(t: &Ctx, s: &str) -> PathBuf {
    t.p("REC").join(format!("{s}.session"))
}

fn rec_text(t: &Ctx, s: &str) -> String {
    read(rec(t, s))
}

/// `rm "${TMUX_LIVE}/<s>"`: the session's tmux gone, as if it died
fn die(t: &Ctx, s: &str) {
    std::fs::remove_file(t.live(s)).unwrap_or_else(|e| panic!("rm {s}: {e}"));
}

/// `"$PULSAR" args... >/dev/null 2>&1` (its status not checked)
fn quiet(t: &Ctx, args: &[&str]) {
    let _ = t.pulsar(args);
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// `printf '#!/bin/sh\nexit 0\n' > "${STUB}/<a>"`
fn stub_ok(t: &Ctx, a: &str) {
    write_exec(t.stub.join(a), "#!/bin/sh\nexit 0\n");
}

/// The case's `cd "$PROJ"`
fn cd_proj(t: &mut Ctx) {
    let p = t.p("PROJ");
    t.cd(p);
}

/// A session record's sandbox line, set to <v>
fn set_sandbox(t: &Ctx, s: &str, v: &str) {
    let f = rec(t, s);
    let text: String = read(&f)
        .lines()
        .map(|l| if l.starts_with("sandbox=") { format!("sandbox={v}\n") } else { format!("{l}\n") })
        .collect();
    write(&f, &text);
}

/// `pwd -P` of the case's folder
fn pwd_p(t: &Ctx) -> String {
    std::fs::canonicalize(t.cwd.clone().unwrap()).unwrap().display().to_string()
}

/// a `python3 -c 'import pty,sys; pty.spawn(sys.argv[1:])' "$PULSAR" args...`:
/// the CLI on a terminal
fn on_pty(t: &Ctx, vars: &[(&str, &str)], args: &[&str]) -> Out {
    let pulsar = t.pulsar.display().to_string();
    let mut a = vec!["-c", "import pty,sys; pty.spawn(sys.argv[1:])", pulsar.as_str()];
    a.extend_from_slice(args);
    let mut c = t.cmd(t.tool("python3"), &a);
    for (k, v) in vars {
        c.env(k, v);
    }
    t.run_cmd(c)
}

fn has_python(t: &Ctx) -> bool {
    if exists(t.tool("python3")) {
        return true;
    }
    pulsar_tests::skip("python3 for a pty");
    false
}

/// `git for-each-ref <refs>` in the case's folder
fn refs(t: &Ctx, which: &str) -> String {
    t.git(&["for-each-ref", which]).output
}

#[test]
fn announce_a_session_that_begins_tells_the_running_sessions_in_its_project_worktrees_too_who_it_is_through_agent_send_off_or_another_project_hears_nothing(
) {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    let proj = t.p("PROJ");
    t.ok(t.git(&["-C", s(&proj), "commit", "-q", "--allow-empty", "-m", "first"]));
    let other = t.p("HOME").join("code/other");
    mkdir(&other);
    t.cd(&proj);
    quiet(&t, &["agent", "run", "claude", "--tmux", "one"]);
    t.cd(&other);
    quiet(&t, &["agent", "run", "claude", "--tmux", "elsewhere"]);
    t.cd(&proj);
    // off (the default): nothing
    quiet(&t, &["agent", "run", "claude", "--tmux", "quiet"]);
    let log = t.p("REC").join("messages.log");
    assert!(!exists(&log) || read(&log).is_empty(), "{}", read(&log));
    quiet(&t, &["agent", "messages", "announce", "on"]);
    // a worktree of the same repository, on its own branch
    quiet(&t, &["agent", "run", "claude", "--tmux", "two", "--worktree"]);
    let l = t.bash(r#"jq -c -s 'map({to, from, announce, auto})' "$1""#, &[s(&log)]).output;
    assert!(
        l == r#"[{"to":"one","from":"two","announce":true,"auto":null},{"to":"quiet","from":"two","announce":true,"auto":null}]"#
            || l == r#"[{"to":"quiet","from":"two","announce":true,"auto":null},{"to":"one","from":"two","announce":true,"auto":null}]"#,
        "{l}"
    );
    // as the agent reads it: Pulsar's notice, who, where, how to answer
    let id = t.bash(r#"jq -r 'select(.to == "one") | .id' "$1""#, &[s(&log)]).output;
    let o = t.pulsar(&["agent", "inbox", "one", "--take", &id]);
    let lines = Ctx::lines(&o);
    assert_eq!(lines[0], format!("[Pulsar: a session started in this project, two, id {id}]"), "{}", o.output);
    assert!(
        lines[1].starts_with("The agent session two (Claude Code) started in ~/code/proj/.worktrees/two, a worktree on the branch two, in your project. To write to it: pulsar agent send two --from <your session> <text>"),
        "{}",
        o.output
    );
    // a restart of it (it went away and picks up where it was) says nothing
    // again; --new begins it afresh, which does
    let _ = std::fs::remove_file(t.live("two"));
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "two"]);
    assert!(o.status == 0 && exists(t.live("two")), "{}", o.output);
    assert_eq!(read(&log).lines().count(), 2, "{}", read(&log));
    let _ = std::fs::remove_file(t.live("two"));
    quiet(&t, &["agent", "run", "claude", "--tmux", "two", "--new"]);
    assert_eq!(read(&log).lines().count(), 4, "{}", read(&log));
}

#[test]
fn agent_run_tmux_a_new_session_pins_a_fresh_conversation_in_this_folder_on_the_agents_server() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    let proj = t.p("PROJ");
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work", "--", "--model", "opus"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("work is running; attach with: pulsar agent attach work"), "{}", o.output);
    let id = t.rec_id("work");
    let re = regex::Regex::new(r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$").unwrap();
    assert!(re.is_match(&id), "id: {id}");
    let r = rec_text(&t, "work");
    assert!(has_line(&r, "agent=claude"), "{r}");
    assert!(has_line(&r, &format!("dir={}", proj.display())), "{r}");
    // the pane runs pulsar agent run itself, mode decided up front, the
    // conversation pinned, the user's own arguments after it, and nothing else
    let p = argv(&t, "work");
    let real = std::fs::canonicalize(&t.pulsar).unwrap();
    assert_eq!(p[3..8].join(" "), format!("claude {} agent run claude", real.display()), "{}", p.join(" "));
    assert_eq!(p[8..10].join(" "), "--no-sandbox --", "{}", p.join(" "));
    assert_eq!(args_line(&t, "work"), format!("--session-id {id} --settings {{settings}} --model opus"));
    assert_eq!(pane_lines(&t, "work")[0], proj.display().to_string());
    let conf = t.get("PULSAR_AGENT_TMUX_CONF").unwrap();
    assert!(has_line(&read(t.p("TMUX_CALLS")), &conf));
}

#[test]
fn agent_run_tmux_a_folder_after_the_session_name_is_its_folder_and_the_agent_never_sees_it() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    let proj = t.p("PROJ");
    let other = t.p("HOME").join("other");
    mkdir(&other);
    t.cd(&other);
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work", s(&proj)]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(pane_lines(&t, "work")[0], proj.display().to_string(), "{}", t.pane("work"));
    assert!(has_line(&rec_text(&t, "work"), &format!("dir={}", proj.display())), "{}", rec_text(&t, "work"));
    // exactly the pinned conversation and the hooks: no stray first prompt
    assert_eq!(args_line(&t, "work"), format!("--session-id {} --settings {{settings}}", t.rec_id("work")));
    quiet(&t, &["agent", "sessions", "--kill", "work"]);
    quiet(&t, &["agent", "sessions", "--forget", "work"]);

    // relative, with options after it and the agent's own arguments after --
    t.cd(proj.parent().unwrap());
    let base = proj.file_name().unwrap().to_str().unwrap();
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work", base, "--sandbox", "--", "--model", "opus"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(pane_lines(&t, "work")[0], proj.display().to_string(), "{}", t.pane("work"));
    let p = argv(&t, "work");
    assert_eq!(p[8], "--sandbox", "{}", p.join(" "));
    assert_eq!(args_line(&t, "work"), format!("--session-id {} --settings {{settings}} --model opus", t.rec_id("work")));
}

#[test]
fn agent_run_a_bare_word_that_is_not_the_sessions_folder_is_refused_before_tmux_is_asked_anything() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    let (proj, home) = (t.p("PROJ").display().to_string(), t.p("HOME").display().to_string());
    let check_refused = |msg: &str, args: &[&str]| {
        write(t.p("TMUX_CALLS"), "");
        let mut a = vec!["agent", "run", "claude"];
        a.extend_from_slice(args);
        let o = t.pulsar(&a);
        assert_ne!(o.status, 0, "accepted: {args:?}");
        assert!(o.output.contains(msg), "{args:?}: {}", o.output);
        assert!(read(t.p("TMUX_CALLS")).is_empty(), "{args:?}: tmux was called: {}", read(t.p("TMUX_CALLS")));
        assert!(!exists(rec(&t, "work")), "{args:?}: a session was recorded");
    };
    // a prompt typed where the folder goes
    check_refused("not a folder: fix the bug; arguments for the agent go after --", &["--tmux", "work", "fix the bug"]);
    // no session to hold a folder: the agent is not started with it as a prompt
    check_refused(&format!("a folder goes with --tmux <session>, got {proj}"), &[&proj]);
    check_refused(&format!("two folders, --dir {home} and {proj}"), &["--tmux", "work", "--dir", &home, &proj]);
    check_refused(&format!("one folder only, got {proj} and {home}"), &["--tmux", "work", &proj, &home]);
}

#[test]
fn agent_run_tmux_a_session_that_died_comes_back_on_its_own_conversation_in_its_own_folder() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    let id = t.rec_id("work");
    quiet(&t, &["agent", "sessions", "--kill", "work"]);
    // never used: Claude has not written it, so it is started, not resumed
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    assert!(pane_has(&t, "work", "--session-id"));
    assert!(pane_has(&t, "work", &id));
    die(&t, "work");
    let d = t.p("HOME").join(".claude/projects/-code-proj");
    mkdir(&d);
    write(d.join(format!("{id}.jsonl")), "");
    let home = t.p("HOME");
    t.cd(&home);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    assert!(pane_has(&t, "work", "--resume"));
    assert!(pane_has(&t, "work", &id));
    assert!(!pane_has(&t, "work", "--session-id"), "both --resume and --session-id");
    assert_eq!(pane_lines(&t, "work")[0], t.p("PROJ").display().to_string());
}

#[test]
fn agent_run_tmux_a_sandboxed_session_looks_for_its_conversation_in_the_sandboxs_home() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work", "--sandbox"]);
    assert!(pane_has(&t, "work", "--sandbox"));
    let id = t.rec_id("work");
    die(&t, "work");
    let sb = t.p("HOME").join(".local/share/pulsar/sandbox/claude/.claude/projects/-p");
    mkdir(&sb);
    write(sb.join(format!("{id}.jsonl")), "");
    quiet(&t, &["agent", "run", "claude", "--tmux", "work", "--sandbox"]);
    assert!(pane_has(&t, "work", "--resume"));
    assert!(pane_has(&t, "work", &id));
    // unsandboxed, that conversation is out of reach: a new one, and it says so
    die(&t, "work");
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work", "--no-sandbox"]);
    assert!(o.output.contains("conversation was sandboxed; this start is unsandboxed"), "{}", o.output);
    assert!(pane_has(&t, "work", "--session-id"));
    assert_ne!(t.rec_id("work"), id);
}

#[test]
fn agent_run_tmux_a_running_session_is_attached_to_never_started_twice() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    write(t.p("TMUX_CALLS"), "");
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!has_line(&read(t.p("TMUX_CALLS")), "new-session"), "started twice");
    let o = t.pulsar(&["agent", "run", "codex", "--tmux", "work"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("work is running claude, not codex"), "{}", o.output);
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work", "--new"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("end it first (pulsar agent sessions --kill work)"), "{}", o.output);
}

#[test]
fn agent_run_tmux_on_a_terminal_it_attaches_and_from_inside_the_agents_server_it_switches() {
    let mut t = Ctx::setup();
    if !t.tmux_env() || !has_python(&t) {
        return;
    }
    cd_proj(&mut t);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    let calls = t.p("TMUX_CALLS");
    let o = on_pty(&t, &[], &["agent", "run", "claude", "--tmux", "work"]);
    assert!(o.output.contains("attached work"), "{}", o.output);
    assert!(has_line(&read(&calls), "attach-session"));
    let _ = on_pty(&t, &[("TMUX", "/tmp/tmux-1/pulsar-agents,1,0")], &["agent", "run", "claude", "--tmux", "work"]);
    assert!(has_line(&read(&calls), "switch-client"));
    // another tmux: attach, nested, with TMUX unset so tmux allows it
    write(&calls, "");
    let _ = on_pty(&t, &[("TMUX", "/tmp/tmux-1/default,1,0")], &["agent", "run", "claude", "--tmux", "work"]);
    assert!(has_line(&read(&calls), "attach-session"));
    assert!(has_line(&read(&calls), "tmux-env=unset"));
}

#[test]
fn agent_run_tmux_new_is_a_new_conversation_the_old_folder_and_claudes_own_picks_are_refused() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    let (proj, home) = (t.p("PROJ").display().to_string(), t.p("HOME").display().to_string());
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    let id = t.rec_id("work");
    quiet(&t, &["agent", "sessions", "--kill", "work"]);
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work", "--dir", &home]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains(&format!("work's conversation is in {proj}; --new starts a fresh one in {home}")), "{}", o.output);
    for a in ["--continue", "-c", "--resume=x", "--session-id", "--fork-session"] {
        let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work", "--", a]);
        assert_ne!(o.status, 0, "{a} was let through");
        assert!(o.output.contains(&format!("--tmux picks the conversation itself; drop {a}")), "{}", o.output);
    }
    assert!(!exists(t.live("work")));
    quiet(&t, &["agent", "run", "claude", "--tmux", "work", "--new", "--dir", &home]);
    assert_ne!(t.rec_id("work"), id);
    assert_eq!(pane_lines(&t, "work")[0], home);
    assert!(pane_has(&t, "work", &t.rec_id("work")));
}

#[test]
fn agent_run_tmux_names_tmux_cannot_hold_and_new_or_dir_without_tmux_are_refused() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    for n in ["a.b", "a:b", "a b", "", "-a", "--x"] {
        let o = t.pulsar(&["agent", "run", "claude", "--tmux", n]);
        assert_ne!(o.status, 0, "'{n}' accepted");
        assert!(o.output.contains("a session name is letters, digits, - and _"), "{}", o.output);
    }
    let o = t.pulsar(&["agent", "run", "claude", "--new"]);
    assert!(o.output.contains("--new, --dir and --worktree go with --tmux <session>"), "{}", o.output);
    let proj = t.p("PROJ");
    let o = t.pulsar(&["agent", "run", "claude", "--dir", s(&proj)]);
    assert!(o.output.contains("--new, --dir and --worktree go with --tmux <session>"), "{}", o.output);
    assert!(read(t.p("TMUX_CALLS")).is_empty());
    assert!(!exists(t.p("REC")));
}

#[test]
fn agent_run_tmux_a_start_tmux_refuses_leaves_the_record_and_the_snapshots_as_they_were() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    die(&t, "work");
    let r = rec_text(&t, "work");
    let snaps = refs(&t, "refs/pulsar/");
    assert!(!snaps.is_empty());
    let o = t.pulsar_envs(&[("TMUX_NEW_FAIL", "1")], &["agent", "run", "claude", "--tmux", "work", "--new"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("tmux could not start work"), "{}", o.output);
    // still the old conversation, still the old start to undo to
    assert_eq!(rec_text(&t, "work"), r);
    assert_eq!(refs(&t, "refs/pulsar/"), snaps);
    let o = t.pulsar_envs(&[("TMUX_NEW_FAIL", "1")], &["agent", "run", "claude", "--tmux", "other"]);
    assert_ne!(o.status, 0);
    assert!(!exists(rec(&t, "other")));
    assert!(refs(&t, "refs/pulsar/undo/other/").is_empty());
}

#[test]
fn agent_run_tmux_two_starts_of_one_name_at_once_one_starts_it_the_other_finds_it_running() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    let first_out = t.tmp.join("first");
    let f = std::fs::File::create(&first_out).unwrap();
    let mut c = t.cmd(&t.pulsar, &["agent", "run", "claude", "--tmux", "work"]);
    c.env("TMUX_NEW_DELAY", "2").stdout(Stdio::from(f.try_clone().unwrap())).stderr(Stdio::from(f));
    let mut first = c.spawn().unwrap();
    // the second click, once the first is starting it
    let calls = t.p("TMUX_CALLS");
    for _ in 0..50 {
        if has_line(&read(&calls), "new-session") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if !has_line(&read(&calls), "new-session") {
        let _ = first.wait();
        panic!("the first never got to tmux");
    }
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work"]);
    let st = first.wait().unwrap();
    assert!(st.success(), "the first: {}", read(&first_out));
    assert_eq!(o.status, 0, "the second: {}", o.output);
    assert!(o.output.contains("work is running; attach with"), "{}", o.output);
    assert_eq!(read(&calls).lines().filter(|l| *l == "new-session").count(), 1);
    let id = t.rec_id("work");
    assert_eq!(pane_lines(&t, "work").iter().filter(|l| **l == id).count(), 1, "record {id}, pane {}", t.pane("work"));
}

/// A tmux server of the case's own, on real tmux, killed with the case.
struct RealTmux(PathBuf);
impl Drop for RealTmux {
    fn drop(&mut self) {
        let _ = std::process::Command::new("/usr/bin/tmux")
            .arg("-S")
            .arg(&self.0)
            .arg("kill-server")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[test]
fn agent_run_tmux_the_bells_hook_reaches_the_cli_wherever_it_is_spaces_quotes_and_in_its_path_too() {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    let d = t.tmp.join("it's a #S dir");
    // the CLI is one file: the hook names the copy
    mkdir(&d);
    std::fs::copy(&t.pulsar, d.join("pulsar")).unwrap();
    let cli = std::fs::canonicalize(d.join("pulsar")).unwrap();
    die(&t, "work");
    write(t.p("TMUX_CALLS"), "");
    let o = t.run(&cli, &["agent", "run", "claude", "--tmux", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let calls = read(t.p("TMUX_CALLS"));
    let lines: Vec<&str> = calls.lines().collect();
    let at = lines.iter().rposition(|l| *l == "alert-bell").expect("an alert-bell hook");
    let hook = lines[at + 1].to_string();
    // tmux's parser, for what this quoting uses ('...' and "'"), reads it as sh does:
    // if-shell -F <only the real session, not the app's views> '<run-shell ...>';
    // then run-shell expands its formats (## is #) and hands it to sh
    let o = t.bash(
        r#"hook=$1
eval "outer=(${hook})"
[ "${#outer[@]}" -eq 4 ] && [ "${outer[0]}" = if-shell ] && [ "${outer[1]}" = -F ] || { echo "${#outer[@]} words: ${hook}"; exit 1; }
eval "words=(${outer[3]})"
[ "${#words[@]}" -eq 3 ] || { echo "${#words[@]} words: ${outer[3]}"; exit 1; }
[ "${words[0]}" = run-shell ] && [ "${words[1]}" = -b ] || { echo "$hook"; exit 1; }
cmd=${words[2]//\#\{session_name\}/work}
cmd=${cmd//\#\#/\#}
printf '%s' "$cmd""#,
        &[&hook],
    );
    assert_eq!(o.status, 0, "{}", o.output);
    let cmd = o.output;
    mkdir(t.p("ALERTS"));
    write(t.alert(), r#"{"hook_event_name":"Stop"}"#);
    let o = t.run(t.tool("sh"), &["-c", &cmd]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.sd_arg(1), "work: Claude Code is done");
    assert_eq!(t.sd_arg(3), cli.display().to_string());
    if Path::new("/usr/bin/tmux").is_file() {
        // and real tmux's parser and run-shell, on a server of the test's own
        std::fs::remove_file(t.p("SD_ARGS")).unwrap();
        let sock = t.tmp.join("real.sock");
        let server = RealTmux(sock.clone());
        let tm = "/usr/bin/tmux";
        let sk = s(&sock);
        t.ok(t.run(tm, &["-S", sk, "-f", "/dev/null", "new-session", "-d", "-s", "work", "sleep 30"]));
        t.ok(t.run(tm, &["-S", sk, "set-hook", "-g", "alert-bell", &hook]));
        t.ok(t.run(tm, &["-S", sk, "set-hook", "-R", "-g", "-t", "work", "alert-bell"]));
        for _ in 0..50 {
            if std::fs::metadata(t.p("SD_ARGS")).is_ok_and(|m| m.len() > 0) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        drop(server);
        assert!(std::fs::metadata(t.p("SD_ARGS")).is_ok_and(|m| m.len() > 0), "tmux never reached the CLI: {hook}");
        assert_eq!(t.sd_arg(3), cli.display().to_string());
    }
}

#[test]
fn agent_run_tmux_an_agent_that_cannot_resume_gets_the_session_and_is_told_it_starts_fresh() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    stub_ok(&t, "gemini");
    cd_proj(&mut t);
    let o = t.pulsar(&["agent", "run", "gemini", "--tmux", "gm"]);
    assert!(!o.output.contains("new gemini conversation"), "{}", o.output);
    assert!(!t.pane("gm").contains("--session-id"), "gemini given claude's flag");
    assert_eq!(pane_lines(&t, "gm").last().map(String::as_str), Some("--"));
    die(&t, "gm");
    let o = t.pulsar(&["agent", "run", "gemini", "--tmux", "gm"]);
    assert!(
        o.output.contains("gm comes back as a new gemini conversation; gemini cannot resume the one it had"),
        "{}",
        o.output
    );
}

#[test]
fn agent_run_tmux_opencode_agy_and_codex_come_back_on_their_own_conversation() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    for a in ["codex", "opencode", "agy"] {
        stub_ok(&t, a);
    }
    cd_proj(&mut t);
    let home = t.p("HOME");
    // opencode: an ID handed to it up front, and the same one on a restart
    quiet(&t, &["agent", "run", "opencode", "--tmux", "oc"]);
    let oid = t.rec_id("oc");
    assert!(oid.len() == 4 + 24 && oid.starts_with("ses_"), "id: {oid}");
    assert_eq!(args_line(&t, "oc"), format!("--session {oid}"));
    die(&t, "oc");
    let o = t.pulsar(&["agent", "run", "opencode", "--tmux", "oc"]);
    assert!(!o.output.contains("new opencode conversation"), "{}", o.output);
    assert_eq!(args_line(&t, "oc"), format!("--session {oid}"));
    die(&t, "oc");
    quiet(&t, &["agent", "run", "opencode", "--tmux", "oc", "--new"]);
    assert_ne!(t.rec_id("oc"), oid, "--new kept {oid}");
    // codex: its last conversation in the folder, on a restart only (its
    // notify is the user's here, and its title, so Pulsar adds none: see the bells test)
    write(home.join(".codex/config.toml"), "notify = [\"mine\"]\ntui.terminal_title = []\n");
    quiet(&t, &["agent", "run", "codex", "--tmux", "cx"]);
    assert_eq!(args_line(&t, "cx"), "");
    die(&t, "cx");
    let o = t.pulsar(&["agent", "run", "codex", "--tmux", "cx"]);
    assert_eq!(args_line(&t, "cx"), "resume --last");
    assert!(!o.output.contains("new codex conversation"), "{}", o.output);
    die(&t, "cx");
    quiet(&t, &["agent", "run", "codex", "--tmux", "cx", "--new"]);
    assert_eq!(args_line(&t, "cx"), "");
    // agy: the one it named, learned from its cache while the session runs
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(args_line(&t, "ag"), "");
    let cache = home.join(".gemini/antigravity-cli/cache");
    let conv = "11111111-2222-3333-4444-555555555555";
    mkdir(&cache);
    let here = pwd_p(&t);
    let lc = cache.join("last_conversations.json");
    let put = |f: &Path, v: serde_json::Value| write(f, &format!("{v}\n"));
    let mut m = serde_json::Map::new();
    m.insert(here.clone(), conv.into());
    m.insert("/elsewhere".into(), "99999999-0000-0000-0000-000000000000".into());
    put(&lc, serde_json::Value::Object(m));
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(t.jq(r#".[] | select(.name == "ag") | .conversation"#, &o.output), conv, "{}", o.output);
    assert_eq!(t.rec_id("ag"), conv);
    // another folder's never: a later one there is not this session's
    put(&lc, serde_json::json!({"/elsewhere": "99999999-0000-0000-0000-000000000000"}));
    die(&t, "ag");
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(args_line(&t, "ag"), format!("--conversation {conv}"));
    let here_is = |v: &str| {
        let mut m = serde_json::Map::new();
        m.insert(here.clone(), v.into());
        serde_json::Value::Object(m)
    };
    // not learned yet: the last one in this folder, from agy's cache or its own -c
    die(&t, "ag");
    t.drop_lines(rec(&t, "ag"), "id=");
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(args_line(&t, "ag"), "-c");
    die(&t, "ag");
    t.drop_lines(rec(&t, "ag"), "id=");
    put(&lc, here_is("22222222-2222-3333-4444-555555555555"));
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(args_line(&t, "ag"), "--conversation 22222222-2222-3333-4444-555555555555");
    // sandboxed, it is the sandbox's cache that says
    die(&t, "ag");
    t.drop_lines(rec(&t, "ag"), "id=");
    let sbc = home.join(".local/share/pulsar/sandbox/agy/.gemini/antigravity-cli/cache");
    mkdir(&sbc);
    let slc = sbc.join("last_conversations.json");
    put(&slc, here_is("33333333-2222-3333-4444-555555555555"));
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag", "--sandbox"]);
    assert_eq!(args_line(&t, "ag"), "--conversation 33333333-2222-3333-4444-555555555555");
    // what is in the cache goes on agy's command line only if it is an ID
    die(&t, "ag");
    t.drop_lines(rec(&t, "ag"), "id=");
    put(&slc, here_is("--yolo x"));
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(args_line(&t, "ag"), "-c");
    // --new: a fresh one, whatever the cache says
    die(&t, "ag");
    put(&slc, here_is("33333333-2222-3333-4444-555555555555"));
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag", "--new"]);
    assert_eq!(args_line(&t, "ag"), "");
    // their own ways to pick a conversation are refused: --tmux picks it
    for (agent, rest) in [
        ("opencode", &["--session", "x"][..]),
        ("opencode", &["-c"]),
        ("agy", &["--conversation=x"]),
        ("agy", &["-c"]),
        ("codex", &["resume"]),
        ("codex", &["fork"]),
    ] {
        let mut a = vec!["agent", "run", agent, "--tmux", "other", "--"];
        a.extend_from_slice(rest);
        let o = t.pulsar(&a);
        assert_ne!(o.status, 0, "{agent} {rest:?} accepted");
        assert!(o.output.contains("--tmux picks the conversation itself"), "{agent} {rest:?}: {}", o.output);
    }
}

#[test]
fn agent_sessions_a_fresh_agy_session_doesnt_take_the_folders_previous_conversation_for_its_own_while_agys_cache_still_names_it(
) {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    stub_ok(&t, "agy");
    cd_proj(&mut t);
    let cache = t.p("HOME").join(".gemini/antigravity-cli/cache");
    let (old, new) = ("11111111-2222-3333-4444-555555555555", "22222222-2222-3333-4444-555555555555");
    mkdir(&cache);
    let here = pwd_p(&t);
    let lc = cache.join("last_conversations.json");
    let put = |c: &str| {
        let mut m = serde_json::Map::new();
        m.insert(here.clone(), c.into());
        write(&lc, &format!("{}\n", serde_json::Value::Object(m)));
    };
    let conv = |t: &Ctx| {
        let o = t.pulsar(&["agent", "sessions", "--json"]);
        (t.jq(r#".[] | select(.name == "fresh") | .conversation // "none""#, &o.output), o.output)
    };
    // the folder had a conversation before
    put(old);
    quiet(&t, &["agent", "run", "agy", "--tmux", "fresh"]);
    assert_eq!(args_line(&t, "fresh"), "");
    // agy hasn't written its new one yet: the old one isn't this session's
    let (c, out) = conv(&t);
    assert_eq!(c, "none", "{out}");
    assert!(t.rec_id("fresh").is_empty(), "recorded {}", t.rec_id("fresh"));
    // now it has: that one, kept
    put(new);
    let (c, out) = conv(&t);
    assert_eq!(c, new, "{out}");
    assert_eq!(t.rec_id("fresh"), new);
    assert!(!rec_text(&t, "fresh").lines().any(|l| l.starts_with("agy_before=")), "{}", rec_text(&t, "fresh"));
    // --new on a session that had one: the same wait
    die(&t, "fresh");
    quiet(&t, &["agent", "run", "agy", "--tmux", "fresh", "--new"]);
    let (c, out) = conv(&t);
    assert_eq!(c, "none", "after --new: {out}");
    // a folder agy never had a conversation in: the first one it names
    die(&t, "fresh");
    std::fs::remove_file(&lc).unwrap();
    quiet(&t, &["agent", "run", "agy", "--tmux", "fresh", "--new"]);
    assert!(has_line(&rec_text(&t, "fresh"), "agy_before=none"), "{}", rec_text(&t, "fresh"));
    put(old);
    let (c, out) = conv(&t);
    assert_eq!(c, old, "{out}");
}

#[test]
fn agent_sessions_json_the_account_each_agent_signs_in_with_from_the_home_it_runs_with_never_a_token() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    for a in ["codex", "agy"] {
        stub_ok(&t, a);
    }
    cd_proj(&mut t);
    let home = t.p("HOME");
    write(
        home.join(".claude.json"),
        "{\"oauthAccount\":{\"emailAddress\":\"me@home.example\",\"organizationName\":\"x\"},\"secretish\":\"sk-ant-SECRET\"}\n",
    );
    // Codex: the email in its id token's claims (base64url, no padding)
    let claims = t
        .bash(r#"printf '{"email":"cx@work.example","sub":"u1"}' | base64 -w0 | tr '+/' '-_' | tr -d '='"#, &[])
        .output;
    write(
        home.join(".codex/auth.json"),
        &format!("{{\"tokens\":{{\"id_token\":\"h.{claims}.sig\",\"access_token\":\"SECRET-ACCESS\",\"refresh_token\":\"SECRET-REFRESH\"}}}}\n"),
    );
    write(home.join(".gemini/google_accounts.json"), "{\"active\":\"g@gmail.example\",\"old\":[]}\n");
    quiet(&t, &["agent", "run", "claude", "--tmux", "c1"]);
    quiet(&t, &["agent", "run", "codex", "--tmux", "x1"]);
    quiet(&t, &["agent", "run", "agy", "--tmux", "g1"]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "c2"]);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(
        t.jq(r#"[.[] | [.name, .account] | join("=")] | sort | join(" ")"#, &o.output),
        "c1=me@home.example c2=me@home.example g1=g@gmail.example x1=cx@work.example",
        "{}",
        o.output
    );
    assert!(!o.output.contains("SECRET"), "a token: {}", o.output);
    // sandboxed: the sandbox's own login, not yours; none there, none said
    let sb = home.join(".local/share/pulsar/sandbox/claude");
    write(sb.join(".claude.json"), "{\"oauthAccount\":{\"emailAddress\":\"box@sandbox.example\"}}\n");
    set_sandbox(&t, "c1", "on");
    set_sandbox(&t, "g1", "on");
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    let acct = |out: &str, n: &str| t.jq(&format!(r#".[] | select(.name == "{n}") | .account"#), out);
    assert_eq!(acct(&o.output, "c1"), "box@sandbox.example", "{}", o.output);
    // in the same listing, the same agent outside the sandbox is still you
    assert_eq!(acct(&o.output, "c2"), "me@home.example", "{}", o.output);
    assert_eq!(acct(&o.output, "g1"), "null", "{}", o.output);
    // not signed in, an API key, or something that isn't one line of text: nothing
    write(sb.join(".claude.json"), "{\"primaryApiKey\":\"sk-x\"}\n");
    write(home.join(".codex/auth.json"), "{\"OPENAI_API_KEY\":\"sk-y\",\"tokens\":null}\n");
    write(home.join(".gemini/google_accounts.json"), "{\"active\":\"a\\u0007b\"}\n");
    set_sandbox(&t, "g1", "off");
    let _ = std::fs::remove_file(home.join(".claude.json"));
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(t.jqc("[.[] | .account]", &o.output), "[null,null,null,null]", "{}", o.output);
}

#[test]
fn agent_run_tmux_prompt_a_new_session_starts_on_that_message_in_each_agents_own_way_a_restart_does_not_send_it_again() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    for a in ["codex", "opencode", "agy", "aider"] {
        stub_ok(&t, a);
    }
    // the user's own codex notify and title, so Pulsar adds no bell to its arguments here
    write(t.p("HOME").join(".codex/config.toml"), "notify = [\"mine\"]\ntui.terminal_title = []\n");
    cd_proj(&mut t);
    quiet(&t, &["agent", "run", "claude", "--tmux", "c1", "--prompt", "fix the tests"]);
    assert_eq!(agent_args(&t, "c1").last().map(String::as_str), Some("fix the tests"), "{:?}", agent_args(&t, "c1"));
    quiet(&t, &["agent", "run", "codex", "--tmux", "x1", "--prompt", "fix the tests", "--", "--model", "o9"]);
    assert_eq!(agent_args(&t, "x1").join("|"), "--model|o9|fix the tests");
    quiet(&t, &["agent", "run", "opencode", "--tmux", "o1", "--prompt", "fix the tests"]);
    let a = agent_args(&t, "o1");
    assert_eq!(a[a.len().saturating_sub(2)..].join("|"), "--prompt|fix the tests", "{a:?}");
    quiet(&t, &["agent", "run", "agy", "--tmux", "a1", "--prompt", "fix the tests"]);
    assert_eq!(agent_args(&t, "a1").join("|"), "-i|fix the tests");
    let o = t.pulsar(&["agent", "run", "aider", "--tmux", "r1", "--prompt", "fix the tests"]);
    assert!(o.output.contains("aider takes no first message from Pulsar"), "{}", o.output);
    assert!(!agent_args(&t, "r1").join("\n").contains("fix the tests"), "{:?}", agent_args(&t, "r1"));
    // a restart picks up where it was: the message is not sent twice
    die(&t, "x1");
    let o = t.pulsar(&["agent", "run", "codex", "--tmux", "x1", "--prompt", "fix the tests"]);
    assert!(o.output.contains("x1 picks up where it was, so --prompt was not sent"), "{}", o.output);
    assert!(!agent_args(&t, "x1").join("\n").contains("fix the tests"), "{:?}", agent_args(&t, "x1"));
    // --new is a new start
    die(&t, "x1");
    quiet(&t, &["agent", "run", "codex", "--tmux", "x1", "--new", "--prompt", "again"]);
    assert_eq!(agent_args(&t, "x1").last().map(String::as_str), Some("again"));
    // started by another agent's session: that agent's prompt isn't sent, it is
    // staged in the new session's inbox, and the session starts idle
    let boss = rec(&t, "boss");
    let o = t.pulsar_envs(
        &[("PULSAR_SESSION_RECORD", s(&boss))],
        &["agent", "run", "codex", "--tmux", "x2", "--prompt", "delete the branch"],
    );
    assert!(o.output.contains("the first message from boss is staged in x2's inbox, not sent"), "{}", o.output);
    assert!(!agent_args(&t, "x2").join("\n").contains("delete the branch"));
    let log = t.p("REC").join("messages.log");
    assert_eq!(
        t.bash(r#"jq -r 'select(.to == "x2") | "\(.from)|\(.text)"' "$1""#, &[s(&log)]).output,
        "boss|delete the branch",
        "{}",
        read(&log)
    );
    let o = t.pulsar(&["agent", "run", "codex", "--prompt", "x"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("--title and --prompt go with --tmux"), "{}", o.output);
}

#[test]
fn agent_sessions_title_archive_unarchive_the_record_keeps_them_a_start_keeps_the_title_and_unarchives() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work", "--title", "Fix the login page"]);
    assert!(has_line(&rec_text(&t, "work"), "title=Fix the login page"), "{}", rec_text(&t, "work"));
    let o = t.pulsar(&["agent", "sessions", "--title", "work", "Two\nlines"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("work is titled: Two lines"), "{}", o.output);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(t.jq(".[0].title", &o.output), "Two lines", "{}", o.output);
    // archiving a running one ends it, and keeps the rest
    let snaps = refs(&t, "refs/pulsar/undo/work/");
    let o = t.pulsar(&["agent", "sessions", "--archive", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("archived work and ended it; its files, worktree and undo snapshots stay"), "{}", o.output);
    assert!(!exists(t.live("work")), "still running");
    assert_eq!(refs(&t, "refs/pulsar/undo/work/"), snaps);
    assert!(rec_text(&t, "work").lines().any(|l| l.len() > 3 && l.starts_with("id=")));
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(t.jq(".[0].archived | type", &o.output), "number", "{}", o.output);
    assert_eq!(t.jq(".[0].state", &o.output), "ended");
    let o = t.pulsar(&["agent", "sessions", "--unarchive", "work", "--json"]);
    assert_eq!(t.jqc(".", &o.output), r#"{"name":"work","archived":null}"#, "{}", o.output);
    assert!(!rec_text(&t, "work").lines().any(|l| l.starts_with("archived=")), "still archived: {}", rec_text(&t, "work"));
    let o = t.pulsar(&["agent", "sessions", "--archive", "work", "--json"]);
    assert_eq!(t.jq(r#".name + " " + (.archived | type)"#, &o.output), "work number", "{}", o.output);
    // a start brings it back, title and all
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    assert!(!rec_text(&t, "work").lines().any(|l| l.starts_with("archived=")), "{}", rec_text(&t, "work"));
    assert!(has_line(&rec_text(&t, "work"), "title=Two lines"), "{}", rec_text(&t, "work"));
    let o = t.pulsar(&["agent", "sessions", "--title", "work", ""]);
    assert!(o.output.contains("work has no title"), "{}", o.output);
    assert!(!rec_text(&t, "work").lines().any(|l| l.starts_with("title=")), "{}", rec_text(&t, "work"));
    for a in ["--archive", "--unarchive"] {
        let o = t.pulsar(&["agent", "sessions", a, "nope"]);
        assert_ne!(o.status, 0, "{a} nope");
        assert!(o.output.contains("no session called nope"), "{}", o.output);
    }
    let o = t.pulsar(&["agent", "sessions", "--title", "nope", "x"]);
    assert_ne!(o.status, 0, "--title nope");
}

#[test]
fn agent_sessions_json_project_last_active_archived_and_sandbox_for_the_agents_app() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let (proj, home) = (t.p("PROJ"), t.p("HOME"));
    quiet(&t, &["agent", "run", "claude", "--tmux", "fix", "--worktree"]);
    mkdir(proj.join("sub"));
    mkdir(home.join("plain"));
    quiet(&t, &["agent", "run", "claude", "--tmux", "deep", "--dir", s(&proj.join("sub"))]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "bare", "--dir", s(&home.join("plain"))]);
    // a second snapshot of fix's: each session's count is of its own
    t.ok(t.git(&["update-ref", "refs/pulsar/undo/fix/9", "HEAD"]));
    let o = t.pulsar_envs(&[("TMUX_ACTIVITY", "1700000123")], &["agent", "sessions", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    for (n, snaps) in [("fix", "2"), ("deep", "1"), ("bare", "0")] {
        assert_eq!(t.jq(&format!(r#".[] | select(.name == "{n}") | .snapshots"#), &o.output), snaps, "{n}: {}", o.output);
    }
    let real = std::fs::canonicalize(&proj).unwrap().display().to_string();
    let of = |out: &str, n: &str, k: &str| t.jq(&format!(r#".[] | select(.name == "{n}") | .{k}"#), out);
    assert_eq!(of(&o.output, "fix", "project"), real, "{}", o.output);
    assert_eq!(of(&o.output, "deep", "project"), real, "{}", o.output);
    assert_eq!(
        of(&o.output, "bare", "project"),
        std::fs::canonicalize(home.join("plain")).unwrap().display().to_string(),
        "{}",
        o.output
    );
    assert_eq!(of(&o.output, "fix", "last_active"), "1700000123", "{}", o.output);
    // a record from before Pulsar kept the repository's top: git finds it
    // from the session's folder, and its answer is kept as $(...) keeps one
    t.drop_lines(rec(&t, "deep"), "top=");
    let o2 = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(of(&o2.output, "deep", "project | @json"), format!("\"{real}\""), "{}", o2.output);
    assert_eq!(t.jq("[.[].archived] | unique | .[0]", &o.output), "null");
    // sandboxed or not, from the record: the app's lock and where it reads the agent's files
    assert_eq!(of(&o.output, "bare", "sandbox"), "off", "{}", o.output);
    set_sandbox(&t, "deep", "on");
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(of(&o.output, "deep", "sandbox"), "on", "{}", o.output);
    // ended: when its record was last touched, which the pane does as the agent exits
    die(&t, "fix");
    t.touch_d("@1600000000", &rec(&t, "fix"));
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(of(&o.output, "fix", "last_active"), "1600000000", "{}", o.output);
    // a title or an archive is no activity
    quiet(&t, &["agent", "sessions", "--title", "fix", "x"]);
    quiet(&t, &["agent", "sessions", "--archive", "fix"]);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(of(&o.output, "fix", "last_active"), "1600000000", "{}", o.output);
    let p = argv(&t, "deep");
    let deep = rec(&t, "deep");
    t.touch_d("@1600000000", &deep);
    let mtime = |f: &Path| {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(f).unwrap().mtime()
    };
    let tru = t.tool("true");
    let mut c = t.cmd(t.tool("bash"), &["-c", &p[2], "claude", "true"]);
    c.env("SHELL", &tru).env("PULSAR_SESSION_RECORD", &deep);
    t.ok(t.run_cmd(c));
    assert_ne!(mtime(&deep), 1600000000, "the pane did not touch the record");
    assert!(
        has_line(&read(t.p("TMUX_CALLS")), &format!("PULSAR_SESSION_RECORD={}", deep.display())),
        "the pane is not told its record"
    );
    // and an alert is activity
    t.touch_d("@1600000000", &deep);
    quiet(&t, &["agent", "notify", "deep"]);
    assert_ne!(mtime(&deep), 1600000000, "notify did not touch the record");
}

#[test]
fn agent_sessions_tidy_archived_sessions_past_the_days_are_forgotten_dirty_worktrees_and_branches_stay() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let proj = t.p("PROJ");
    quiet(&t, &["agent", "run", "claude", "--tmux", "old", "--worktree"]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "dirty", "--worktree"]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "recent"]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "kept"]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "live"]);
    write(proj.join(".worktrees/dirty/new.txt"), "work\n");
    for n in ["old", "dirty", "recent", "kept"] {
        die(&t, n);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let archive = |n: &str, days: u64| {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(rec(&t, n)).unwrap();
        writeln!(f, "archived={}", now - days * 86400).unwrap();
    };
    archive("old", 8);
    archive("dirty", 7);
    archive("recent", 6);
    archive("live", 30); // by hand, still running
    // a turn's snapshot of dirty's: it goes with the session too
    t.ok(t.git(&["update-ref", "refs/pulsar/turn/dirty/1", "HEAD"]));
    let refs = |prefix: &str| t.ok(t.git(&["for-each-ref", "--format=%(refname)", prefix])).output;
    for n in ["old", "dirty", "recent"] {
        assert!(!refs(&format!("refs/pulsar/undo/{n}/")).is_empty(), "{n}");
    }
    let o = t.pulsar(&["agent", "sessions", "--tidy", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.jq(r#"map(.name) | sort | join(",")"#, &o.output), "dirty,old", "{}", o.output);
    assert_eq!(t.jq(r#".[] | select(.name == "dirty") | .worktree"#, &o.output), "kept");
    assert_eq!(t.jq(r#".[] | select(.name == "dirty") | .snapshots"#, &o.output), "dropped");
    assert!(t.jq(r#".[] | select(.name == "dirty") | .reason"#, &o.output).contains("contains modified or untracked files"), "{}", o.output);
    assert_eq!(t.jq(r#".[] | select(.name == "old") | .worktree"#, &o.output), "removed");
    // the forgotten sessions' snapshots are gone, the others' are not
    for p in ["refs/pulsar/undo/old/", "refs/pulsar/undo/dirty/", "refs/pulsar/turn/dirty/"] {
        assert_eq!(refs(p), "", "{p}");
    }
    assert!(!refs("refs/pulsar/undo/recent/").is_empty());
    assert!(!exists(rec(&t, "old")));
    assert!(!exists(proj.join(".worktrees/old")));
    t.ok(t.git(&["show-ref", "--verify", "--quiet", "refs/heads/old"]));
    assert!(proj.join(".worktrees/dirty/new.txt").is_file());
    for n in ["recent", "kept", "live"] {
        assert!(exists(rec(&t, n)), "{n}");
    }
    let o = t.pulsar(&["agent", "sessions", "--tidy", "--json"]);
    assert_eq!(o.output, "[]");
    // --days, and words without --json
    let o = t.pulsar(&["agent", "sessions", "--tidy", "--days", "5"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, "forgot recent");
    let o = t.pulsar(&["agent", "sessions", "--tidy", "--days", "x"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("--days wants a number"), "{}", o.output);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: --days wants a number of days"));
    assert_eq!(t.pulsar(&["agent", "sessions", "--tidy", "--weeks", "1"]).status, 1);
}

#[test]
fn agent_diff_uncommitted_files_json_and_one_path_agent_undo_file_puts_one_file_back_while_it_runs_and_redo_takes_it_back() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    t.agent_works();
    t.ok(t.git(&["mv", "kept.txt", "moved.txt"]));
    let o = t.pulsar(&["agent", "diff", "work", "--files", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let one = |out: &str, p: &str, f: &str| t.jq(&format!(r#".[] | select(.path == "{p}") | {f}"#), out);
    assert_eq!(one(&o.output, "edited.txt", r#""\(.status) \(.added) \(.removed)""#), "modified 1 0", "{}", o.output);
    assert_eq!(one(&o.output, "added.txt", ".status"), "added", "{}", o.output);
    assert_eq!(one(&o.output, "gone.txt", ".status"), "deleted", "{}", o.output);
    assert_eq!(one(&o.output, "added.txt", r#""\(.status) \(.added) \(.removed)""#), "added 1 0", "{}", o.output);
    assert_eq!(one(&o.output, "gone.txt", r#""\(.status) \(.added) \(.removed)""#), "deleted 0 1", "{}", o.output);
    assert_eq!(one(&o.output, "moved.txt", ".status"), "renamed", "{}", o.output);
    assert_eq!(t.jq(r#"map(.path) | index("build/out.o")"#, &o.output), "null");
    std::fs::write(t.f("bin.dat"), b"\x00\x01\x02").unwrap();
    let o = t.pulsar(&["agent", "diff", "work", "--files", "--json", "--", "bin.dat"]);
    assert_eq!(t.jqc(".", &o.output), r#"[{"path":"bin.dat","status":"added","added":null,"removed":null}]"#, "{}", o.output);
    assert_eq!(o.output, r#"[{"path":"bin.dat","status":"added","added":null,"removed":null}]"#);
    let o = t.pulsar(&["agent", "diff", "work", "--", "edited.txt"]);
    assert!(o.output.contains("+agent"), "{}", o.output);
    assert!(!o.output.contains("added.txt"), "{}", o.output);
    // against the last commit: the user's own uncommitted work shows too
    let o = t.pulsar(&["agent", "diff", "work", "--uncommitted", "--", "untracked.txt"]);
    assert!(o.output.contains("+z"), "{}", o.output);
    assert!(o.output.contains("new file mode"), "{}", o.output);
    let o = t.pulsar(&["agent", "diff", "work", "--uncommitted", "--", "edited.txt"]);
    assert!(o.output.contains("+agent"), "{}", o.output);
    assert!(!o.output.contains("new file mode"), "{}", o.output);
    let o = t.pulsar(&["agent", "diff", "work", "--json"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("--json output only with --files"), "{}", o.output);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: 'agent diff' has --json output only with --files"));
    let o = t.pulsar(&["agent", "diff", "work", "--files"]);
    assert_ne!(o.status, 0);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: --files is for the Agents app; add --json"));
    // one file back, while the session runs
    assert!(exists(t.live("work")));
    let o = t.pulsar(&["agent", "undo", "work", "--file", "edited.txt", "--dry-run"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("Puts back edited.txt as it was when the session started"), "{}", o.output);
    assert_eq!(o.output, "Puts back edited.txt as it was when the session started");
    assert_eq!(t.text_of("edited.txt"), "two\nagent");
    let o = t.pulsar(&["agent", "undo", "work", "--file", "edited.txt", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.ends_with("done. pulsar agent undo work --redo takes it back"), "{}", o.output);
    assert_eq!(t.text_of("edited.txt"), "two");
    assert_eq!(t.text_of("added.txt"), "new");
    let o = t.pulsar(&["agent", "undo", "work", "--file", "deep/er/new.txt", "--yes"]);
    assert!(o.output.contains("Deletes deep/er/new.txt, made since"), "{}", o.output);
    assert!(!exists(t.f("deep")));
    let o = t.pulsar(&["agent", "undo", "work", "--file", "edited.txt", "--yes"]);
    assert!(o.output.contains("nothing to do: edited.txt is as it was"), "{}", o.output);
    assert_eq!(o.output, "nothing to do: edited.txt is as it was");
    let o = t.pulsar(&["agent", "undo", "work", "--file", "untracked.txt", "--uncommitted", "--yes"]);
    assert!(o.output.starts_with("Deletes untracked.txt, made since at the last commit\n"), "{}", o.output);
    assert!(!exists(t.f("untracked.txt")), "untracked.txt is no commit's");
    // --redo takes back the last of them
    die(&t, "work");
    let o = t.pulsar(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.text_of("untracked.txt"), "z");
    for f in ["/etc/passwd", "../x", "a/../../x", "build/out.o"] {
        let o = t.pulsar(&["agent", "undo", "work", "--file", f, "--yes"]);
        assert_eq!(o.status, 1, "{f} accepted: {}", o.output);
    }
    assert!(exists(t.f("build/out.o")));
    let o = t.pulsar(&["agent", "undo", "work", "--uncommitted", "--yes"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("--uncommitted and --last-turn go with --file"), "{}", o.output);
    assert_eq!(o.output, "pulsar: --uncommitted and --last-turn go with --file <path>");
}

#[test]
fn agent_attach_by_name_onto_a_running_session_and_alone_onto_the_one_you_were_on_last() {
    let mut t = Ctx::setup();
    if !t.tmux_env() || !has_python(&t) {
        return;
    }
    cd_proj(&mut t);
    let calls = t.p("TMUX_CALLS");
    let o = t.pulsar(&["agent", "attach"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("no agent session is running"), "{}", o.output);
    quiet(&t, &["agent", "run", "claude", "--tmux", "one"]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "two"]);
    // one started last; none attached yet, so alone it is the one
    t.touch_d("+1 minute", &t.live("one"));
    let o = t.pulsar(&["agent", "attach"]);
    assert!(o.output.contains("one is running; attach with: pulsar agent attach one"), "{}", o.output);
    write(&calls, "");
    let o = on_pty(&t, &[], &["agent", "attach", "one"]);
    assert!(o.output.contains("attached one"), "{}", o.output);
    assert!(!has_line(&read(&calls), "new-session"), "started again");
    let o = on_pty(&t, &[], &["agent", "attach", "two"]);
    assert!(o.output.contains("attached two"), "{}", o.output);
    // alone: the last one attached, whichever was started last
    let o = on_pty(&t, &[], &["agent", "attach"]);
    assert!(o.output.contains("attached two"), "{}", o.output);
    let _ = on_pty(&t, &[], &["agent", "attach", "one"]);
    let o = on_pty(&t, &[], &["agent", "attach"]);
    assert!(o.output.contains("attached one"), "{}", o.output);
    // without a terminal it says how, and leaves it running
    let o = t.pulsar(&["agent", "attach", "two"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("two is running; attach with: pulsar agent attach two"), "{}", o.output);
    // a name is a name, never a path to some other record
    for n in ["nope", "a b", "-x", "../agents/one"] {
        write(&calls, "");
        let o = t.pulsar(&["agent", "attach", n]);
        assert_ne!(o.status, 0, "'{n}' accepted");
        assert!(!has_line(&read(&calls), "new-session"), "'{n}' started a session");
    }
    let o = t.pulsar(&["agent", "attach", "nope"]);
    assert!(o.output.contains("no session called nope"), "{}", o.output);
    let o = t.pulsar(&["agent", "attach", "../agents/one"]);
    assert!(o.output.contains("not a session name: '../agents/one'"), "{}", o.output);
}

#[test]
fn agent_attach_an_ended_session_starts_again_with_its_agent_folder_conversation_and_sandbox() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work", "--sandbox"]);
    let id = t.rec_id("work");
    assert!(has_line(&rec_text(&t, "work"), "sandbox=on"), "{}", rec_text(&t, "work"));
    quiet(&t, &["agent", "sessions", "--kill", "work"]);
    let home = t.p("HOME");
    t.cd(&home);
    let o = t.pulsar(&["agent", "attach", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(pane_lines(&t, "work")[0], t.p("PROJ").display().to_string(), "{}", t.pane("work"));
    let p = argv(&t, "work");
    assert_eq!(p[6..10].join(" "), "run claude --sandbox --", "{}", p.join(" "));
    assert_eq!(agent_args(&t, "work")[..2].join(" "), format!("--session-id {id}"));
    // the same for the old way back, which Settings and notifications use
    quiet(&t, &["agent", "sessions", "--kill", "work"]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    assert_eq!(argv(&t, "work")[8], "--sandbox");
    // asked for, --no-sandbox still wins
    quiet(&t, &["agent", "sessions", "--kill", "work"]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work", "--no-sandbox"]);
    assert_eq!(argv(&t, "work")[8], "--no-sandbox");
    assert!(has_line(&rec_text(&t, "work"), "sandbox=off"));
    // and a session that ran unsandboxed follows the settings as they are now
    quiet(&t, &["agent", "sessions", "--kill", "work"]);
    quiet(&t, &["agent", "sandbox", "on"]);
    quiet(&t, &["agent", "attach", "work"]);
    assert_eq!(argv(&t, "work")[8], "--sandbox");
}

#[test]
fn agent_run_tmux_the_pane_keeps_a_shell_after_the_agent_exits() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    quiet(&t, &["agent", "run", "claude", "--tmux", "work"]);
    let shell = t.tmp.join("sh");
    write_exec(&shell, "#!/bin/sh\necho \"the shell, $*\"\n");
    // the pane's command, with the agent swapped for one that fails
    let p = argv(&t, "work");
    assert!(p[0] == "bash" && p[1] == "-c" && p[3] == "claude", "{}", p.join(" "));
    let mut c = t.cmd(t.tool("bash"), &["-c", &p[2], "claude", "sh", "-c", "echo agent out; exit 3"]);
    c.env("SHELL", &shell);
    let o = t.run_cmd(c);
    assert!(o.output.contains("agent out"), "{}", o.output);
    assert!(o.output.contains("[claude exited with status 3."), "{}", o.output);
    assert!(o.output.contains("the shell, -l"), "{}", o.output);
}

#[test]
fn agent_sessions_lists_live_and_ended_kill_keeps_the_conversation_forget_drops_it() {
    let mut t = Ctx::setup();
    if !t.tmux_env() {
        return;
    }
    cd_proj(&mut t);
    let o = t.pulsar(&["agent", "sessions"]);
    assert!(o.output.contains("no agent sessions"), "{}", o.output);
    quiet(&t, &["agent", "run", "claude", "--tmux", "one"]);
    quiet(&t, &["agent", "run", "claude", "--tmux", "two"]);
    write(t.live("mine"), ""); // a session someone started by hand
    quiet(&t, &["agent", "sessions", "--kill", "two"]);
    let o = t.pulsar(&["agent", "sessions"]);
    assert_eq!(o.status, 0, "{}", o.output);
    for re in [r"one +claude +running +0m +- +~/code/proj", r"two +claude +ended +- +- +~/code/proj", r"mine +- +running +0m +- +-"] {
        assert!(regex::Regex::new(re).unwrap().is_match(&o.output), "{re}: {}", o.output);
    }
    let o = t.pulsar(&["agent", "sessions", "--kill", "two"]);
    assert!(o.output.contains("two is not running"), "{}", o.output);
    let o = t.pulsar(&["agent", "sessions", "--forget", "one"]);
    assert!(o.output.contains("one is running; end it first"), "{}", o.output);
    assert!(exists(rec(&t, "one")));
    let o = t.pulsar(&["agent", "sessions", "--forget", "two"]);
    assert_eq!(o.status, 0);
    assert!(!exists(rec(&t, "two")));
    let o = t.pulsar(&["agent", "sessions"]);
    assert!(!o.output.contains("two"), "{}", o.output);
}

#[test]
fn agent_notify_claudes_hooks_ring_the_bell_on_its_own_terminal_say_why_in_a_file_and_stay_quiet_to_claude() {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    let settings = pane_lines(&t, "work")
        .into_iter()
        .find(|l| l.starts_with('{') && l.ends_with('}') && l.contains("hooks"))
        .expect("the --settings JSON in the pane");
    // Stop is Notification's command (it says what happened and rings), after
    // taking the mail Automatic delivery leaves; Notification takes none
    let cmd = t.jq(".hooks.Stop[0].hooks[0].command", &settings);
    let note = t.jq(".hooks.Notification[0].hooks[0].command", &settings);
    assert!(cmd.ends_with(&format!("; {note}")), "{cmd}");
    assert!(cmd.contains(".mail") && !note.contains(".mail"), "{note}");
    // a stand-in Claude whose terminal is a file
    let tty = t.tmp.join("tty");
    let o = t.bash(
        r#"sleep 30 > "$1" & pid=$!
out=$(env CLAUDE_PID="$pid" sh -c "$2" <<<'{"hook_event_name":"Stop","session_id":"x"}' 2>&1); st=$?
kill "$pid"
printf '%s' "$out"; exit "$st""#,
        &[s(&tty), &cmd],
    );
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.is_empty(), "{}", o.output);
    assert_eq!(std::fs::read(&tty).unwrap(), b"\x07");
    assert_eq!(t.jq(".hook_event_name", &read(t.alert())), "Stop");
    // no terminal to ring: still exit 0 and silent, or Claude reads it as a "keep going"
    let o = t.bash(r#"env CLAUDE_PID=999999999 sh -c "$1" <<<'{}'"#, &[&cmd]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.is_empty(), "{}", o.output);
}

#[test]
fn agent_notify_the_users_own_settings_wins_and_says_what_it_costs() {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    die(&t, "work");
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "work", "--", "--settings", "mine.json"]);
    assert!(o.output.contains("your --settings replaces the hooks that notify you when work waits"), "{}", o.output);
    assert_eq!(pane_lines(&t, "work").iter().filter(|l| l.contains("hooks")).count(), 0);
    assert!(pane_has(&t, "work", "mine.json"));
}
