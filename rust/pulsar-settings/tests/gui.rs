//! The session wording Settings took from pulsar_gui.py. The first three
//! tests are tests/pulsar.bats' Settings tests, which loaded the Python
//! app as a module and called these functions; same inputs, same lines.

use pulsar_settings::gui;
use pulsar_settings::settings::{SessionInfo, NameKey, Sessions};
use pulsar_settings::{py, settings};
use pulsar_theme::json::Value;

fn j(s: &str) -> Value {
    py::loads(s).unwrap().unwrap()
}

fn order(list: &str) -> String {
    let mut v = match j(list) {
        Value::Array(a) => a,
        _ => panic!(),
    };
    gui::sort_sessions(&mut v).unwrap();
    v.iter().map(|s| py::str_of(py::get(s, "name").unwrap())).collect::<Vec<_>>().join(" ")
}

/// pulsar.bats: "Settings' Agents page: a session's line, its details, and waiting ones first"
#[test]
fn settings_agents_page_a_sessions_line_its_details_and_waiting_ones_first() {
    let now = 1_000_000;
    let w = j(r#"{"name": "fix", "agent": "claude", "state": "waiting", "waiting_for": "Stop", "started": 999940,
        "dir": "/home/u/p/.worktrees/fix", "worktree_of": "/home/u/p",
        "usage": {"model": "claude-opus-5-5", "context": 142310, "read": 4210000, "read_cached": 3980000,
                  "written": 38200, "requests": 41, "subagent_requests": 6}}"#);
    let w_note = j(r#"{"name": "fix", "agent": "claude", "state": "waiting", "waiting_for": "Notification"}"#);
    let r = j(r#"{"name": "a", "agent": "codex", "state": "running", "started": 992500, "dir": "/srv/x", "usage": null}"#);
    let e = j(r#"{"name": "b", "agent": null, "state": "ended"}"#);
    let h = "/home/u";
    assert_eq!(gui::session_subtitle(&w, now).unwrap(), "Claude Code · Waiting for you");
    assert_eq!(gui::session_subtitle(&w_note, now).unwrap(), "Claude Code · Needs you");
    assert_eq!(gui::session_subtitle(&r, now).unwrap(), "Codex CLI · Running for 2 h 5 min");
    assert_eq!(gui::session_subtitle(&e, now).unwrap(), "Started by hand · Ended");
    let rows: Vec<String> = gui::session_rows(&w, h).unwrap().into_iter().map(|(t, s)| format!("{t}: {s}")).collect();
    assert_eq!(
        rows,
        [
            "Folder: ~/p/.worktrees/fix (worktree of ~/p, branch fix)",
            "Context: 142k tokens now · claude-opus-5-5",
            "Tokens: 4.2M read (4.0M from the cache) · 38k written · 41 requests, and 6 by subagents",
        ]
    );
    assert_eq!(gui::session_rows(&r, h).unwrap(), [("Folder".to_string(), "/srv/x".to_string())]);
    assert_eq!(
        order(r#"[{"name": "b", "agent": null, "state": "ended"}, {"name": "a", "state": "running"}, {"name": "fix", "state": "waiting"}]"#),
        "fix a b"
    );
    let t = |n: &str| gui::tokens(Some(&j(n))).unwrap();
    assert_eq!(
        format!("{} {} {} {} {} {}", gui::ago(59), gui::ago(3600), gui::ago(2 * 86400 + 5), t("950"), t("2500"), t("3250000")),
        "0 min 1 h 2 days 950 3k 3.2M"
    );
}

/// pulsar.bats: "Settings' Forget says a conversation is lost only for Claude Code, the one agent Start resumes"
#[test]
fn settings_forget_says_a_conversation_is_lost_only_for_claude_code() {
    let body = |s: &str| {
        let v = settings::session_view(&j(s), 0, "/home/u");
        v.info.unwrap().forget_dialog().1
    };
    assert_eq!(
        body(r#"{"name": "a", "agent": "claude"}"#),
        "Start can no longer bring its conversation back, and its undo snapshots are deleted."
    );
    assert_eq!(body(r#"{"name": "b", "agent": "codex"}"#), "Its undo snapshots are deleted.");
    assert_eq!(body(r#"{"name": "c", "agent": null}"#), "Its undo snapshots are deleted.");
    assert_eq!(
        body(r#"{"name": "d", "agent": "gemini", "worktree_of": "/home/u/p"}"#),
        "Its undo snapshots are deleted. Its worktree is removed if it has no uncommitted changes. The branch is kept."
    );
}

/// pulsar.bats: "Settings' Forget says when the worktree or the undo snapshots stayed behind"
/// (the bats test feeds it `agent sessions --forget --json` from the real
/// CLI; these are lines of the shape cli/lib/sessions.sh writes there, jq
/// -c's one line, read as Settings reads them: the last line)
#[test]
fn settings_forget_says_when_the_worktree_or_the_undo_snapshots_stayed_behind() {
    let h = "/home/u";
    let proj = "/home/u/code/proj";
    assert_eq!(
        settings::forget_done(&format!(r#"{{"name":"fix","snapshots":"dropped","worktree":"removed","dir":"{proj}/.worktrees/fix","reason":"","scratch_freed":0}}"#), h).unwrap(),
        None
    );
    let (head, body) = settings::forget_done(
        &format!("{{\"name\":\"dirty\",\"snapshots\":\"dropped\",\"worktree\":\"kept\",\"dir\":\"{proj}/.worktrees/dirty\",\"reason\":\"contains modified or untracked files\",\"scratch_freed\":0}}\n"),
        h,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        format!("{head}|{body}"),
        format!("Worktree kept|dirty is forgotten. Its worktree ~/code/proj/.worktrees/dirty is still there: git won't remove a worktree with uncommitted changes. In a terminal, git worktree remove {proj}/.worktrees/dirty says why.")
    );
    let (head, body) =
        gui::forget_left(Some(&j(r#"{"name": "side", "snapshots": "left", "worktree": "none", "dir": "/gone/sub"}"#)), h).unwrap().unwrap();
    assert_eq!(
        format!("{head}|{body}"),
        "Undo snapshots kept|side is forgotten. /gone/sub is gone, so its undo snapshots couldn't be deleted. If it was in a git repository, git for-each-ref refs/pulsar/undo/side/ there lists them."
    );
    // not a dict, or not JSON: nothing to say
    assert_eq!(gui::forget_left(Some(&j("[1]")), h).unwrap(), None);
    assert_eq!(settings::forget_done("not json", h).unwrap(), None);
}

#[test]
fn home_is_the_home_folder_as_tilde() {
    let h = "/home/u";
    assert_eq!(gui::home(Some(&j("\"/home/u\"")), h).unwrap(), "~");
    assert_eq!(gui::home(Some(&j("\"/home/u/x\"")), h).unwrap(), "~/x");
    assert_eq!(gui::home(Some(&j("\"/home/uu\"")), h).unwrap(), "/home/uu");
    assert_eq!(gui::home(Some(&j("null")), h).unwrap(), "");
    assert_eq!(gui::home(Some(&j("0")), h).unwrap(), "");
    assert_eq!(gui::home(None, h).unwrap(), "");
    assert_eq!(gui::home(Some(&j("5")), h).unwrap_err().0, "AttributeError: 'int' object has no attribute 'startswith'");
}

#[test]
fn ago_and_tokens_round_as_python() {
    assert_eq!(gui::ago(-5), "0 min");
    assert_eq!(gui::ago(3599), "59 min");
    assert_eq!(gui::ago(3660), "1 h 1 min");
    assert_eq!(gui::ago(86399), "23 h 59 min");
    assert_eq!(gui::ago(86400), "1 day");
    let t = |n: &str| gui::tokens(Some(&j(n)));
    assert_eq!(t("null").unwrap(), "0");
    assert_eq!(t("999").unwrap(), "999");
    assert_eq!(t("1000").unwrap(), "1k");
    assert_eq!(t("1499").unwrap(), "1k");
    assert_eq!(t("1500").unwrap(), "2k");
    assert_eq!(t("999499").unwrap(), "999k");
    // int(999.5 + 0.5) = 1000
    assert_eq!(t("999500").unwrap(), "1000k");
    assert_eq!(t("1000000").unwrap(), "1.0M");
    assert_eq!(t("1050000").unwrap(), "1.1M");
    assert_eq!(t("1250000").unwrap(), "1.2M");
    assert_eq!(t("\"2500\"").unwrap(), "3k");
    assert_eq!(t("2500.9").unwrap(), "3k");
    assert_eq!(t("-5").unwrap(), "-5");
    assert!(t("\"lots\"").is_err());
    assert!(t("[1]").is_err());
}

#[test]
fn a_running_session_with_a_bad_start_is_the_type_error() {
    let s = j(r#"{"name": "x", "state": "running", "started": "soon"}"#);
    assert_eq!(gui::session_subtitle(&s, 10).unwrap_err().0, "TypeError: unsupported operand type(s) for -: 'int' and 'str'");
    let s = j(r#"{"name": "x", "state": "running", "started": 0}"#);
    assert_eq!(gui::session_subtitle(&s, 10).unwrap(), "Started by hand · Running");
    let s = j(r#"{"name": "x", "agent": 7, "state": "running", "started": 9.5}"#);
    assert_eq!(gui::session_subtitle(&s, 70).unwrap(), "7 · Running for 1 min");
    let s = j(r#"{"name": "x", "agent": ["a"]}"#);
    assert!(gui::session_subtitle(&s, 70).unwrap_err().0.starts_with("TypeError: "));
}

#[test]
fn usage_rows_take_what_is_there() {
    let s = j(r#"{"name": "x", "usage": {"context": 950}}"#);
    assert_eq!(
        gui::session_rows(&s, "/h").unwrap(),
        [
            ("Context".to_string(), "950 tokens now".to_string()),
            ("Tokens".to_string(), "0 read (0 from the cache) · 0 written · 0 requests".to_string())
        ]
    );
    let s = j(r#"{"name": "x", "usage": {"requests": null}}"#);
    assert_eq!(gui::session_rows(&s, "/h").unwrap()[1].1, "0 read (0 from the cache) · 0 written · None requests");
    let s = j(r#"{"name": "x", "usage": [1]}"#);
    assert_eq!(gui::session_rows(&s, "/h").unwrap_err().0, "AttributeError: 'list' object has no attribute 'get'");
}

#[test]
fn sessions_sort_waiting_then_running_then_by_name() {
    assert_eq!(
        order(r#"[{"name": "c", "state": "running"}, {"name": "b"}, {"name": "a", "state": "running"}, {"name": "z", "state": "waiting"}]"#),
        "z a c b"
    );
    // a session with no name sorts as ""
    assert_eq!(order(r#"[{"name": "a"}, {"state": "ended"}]"#), "None a");
    let mut v = match j(r#"[{"name": "a"}, {"name": 5}]"#) {
        Value::Array(a) => a,
        _ => panic!(),
    };
    assert_eq!(gui::sort_sessions(&mut v).unwrap_err().0, "TypeError: '<' not supported between instances of 'int' and 'str'");
}

#[test]
fn the_agents_app_row_counts_what_is_live() {
    let out = r#"[{"name": "a", "state": "waiting"}, {"name": "b", "state": "running"}, {"name": "c", "state": "running"},
                 {"name": "d", "state": "ended", "archived": true}, {"name": "e", "state": "ended"}]"#;
    assert_eq!(settings::sessions(true, out, true, 0, "/h").unwrap(), Sessions::AppRow("1 needs you · 2 working · 4 sessions".into()));
    let out = r#"[{"name": "a", "state": "waiting"}, {"name": "b", "state": "waiting"}]"#;
    assert_eq!(settings::sessions(true, out, true, 0, "/h").unwrap(), Sessions::AppRow("2 need you · 2 sessions".into()));
    let out = r#"[{"name": "e", "state": "ended"}]"#;
    assert_eq!(settings::sessions(true, out, true, 0, "/h").unwrap(), Sessions::AppRow("1 session".into()));
    assert_eq!(settings::sessions(true, "[]", true, 0, "/h").unwrap(), Sessions::AppRow("No sessions yet".into()));
    // a failed listing, or one that is not a list: nothing changes
    assert_eq!(settings::sessions(false, "[]", true, 0, "/h").unwrap(), Sessions::Nothing);
    assert_eq!(settings::sessions(true, "{}", false, 0, "/h").unwrap(), Sessions::Nothing);
}

#[test]
fn the_session_rows_without_the_agents_app() {
    let out = r#"[{"name": "old", "agent": "claude", "state": "ended", "snapshots": 2, "dir": "/h/p"},
                 {"name": "new", "agent": "codex", "state": "waiting", "snapshots": 0}]"#;
    let Sessions::Rows { names, views } = settings::sessions(true, out, false, 100, "/h").unwrap() else { panic!() };
    assert_eq!(names, [NameKey::Str("new".into()), NameKey::Str("old".into())]);
    let (n, v) = &views[1];
    assert_eq!(n.as_deref(), Some("old"));
    assert_eq!(v.subtitle.as_deref(), Some("Claude Code · Ended"));
    assert!(!v.live && v.go_visible);
    assert_eq!(v.rows.as_ref().unwrap(), &[("Folder".to_string(), "~/p".to_string())]);
    assert_eq!(v.snapshots, Some(true));
    let info = v.info.as_ref().unwrap();
    assert!(info.ended && info.is_claude());
    assert_eq!(info.end_dialog().0, "End old?");
    assert_eq!(info.end_dialog().1, "The agent stops, and the session closes. Starting it again resumes the conversation.");
    let (_, v) = &views[0];
    assert!(v.live && v.go_visible);
    assert_eq!(v.snapshots, Some(false));
    // a name that is not a str, and one missing
    let Sessions::Rows { names, .. } = settings::sessions(true, r#"[{"name": 3}]"#, false, 0, "/h").unwrap() else { panic!() };
    assert!(matches!(&names[0], NameKey::Other(_)));
    assert_eq!(settings::sessions(true, r#"[{"state": "x"}]"#, false, 0, "/h").unwrap_err().0, "KeyError: 'name'");
    // a session row's snapshots count that isn't a number stops the update there
    let Sessions::Rows { views, .. } = settings::sessions(true, r#"[{"name": "s", "snapshots": "2"}]"#, false, 0, "/h").unwrap() else {
        panic!()
    };
    assert!(views[0].1.rows.is_some() && views[0].1.snapshots.is_none());
    assert_eq!(views[0].1.error.as_ref().unwrap().0, "TypeError: '>' not supported between instances of 'str' and 'int'");
}

#[test]
fn a_session_named_null_gets_its_row_as_the_others_do() {
    // the original keyed it None and made its row (title=None); the others
    // came too, and nothing was printed
    let out = r#"[{"name": null, "agent": "codex", "state": "running"}, {"name": "ok", "agent": "codex", "state": "ended"}]"#;
    let Sessions::Rows { names, views } = settings::sessions(true, out, false, 0, "/h").unwrap() else { panic!() };
    assert_eq!(names, [NameKey::Null, NameKey::Str("ok".into())]);
    assert_eq!(names.iter().map(|k| k.key().unwrap()).collect::<Vec<_>>(), [None, Some("ok".to_string())]);
    assert_eq!(views.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(), [None, Some("ok".to_string())]);
    assert_eq!(views[0].1.subtitle.as_deref(), Some("Codex CLI \u{b7} Running"));
    assert!(views[0].1.error.is_none());
    // a number is still PyGObject's TypeError when its row is made
    let Sessions::Rows { names, .. } = settings::sessions(true, r#"[{"name": 3}]"#, false, 0, "/h").unwrap() else { panic!() };
    assert_eq!(names[0].key().unwrap_err().0, "TypeError: Must be string, not int");
}

#[test]
fn names_that_are_lists_sort_as_python_compares_lists_then_their_rows_raise() {
    // two running sessions named ["b"] and ["a"]: the sort compares the
    // lists (no TypeError there), and making their rows is the dict key's
    let out = r#"[{"name": "s1", "state": "ended"}, {"name": ["b"], "state": "running"}, {"name": ["a"], "state": "running"}]"#;
    let Sessions::Rows { names, .. } = settings::sessions(true, out, false, 0, "/h").unwrap() else { panic!() };
    let unhashable = "TypeError: cannot use 'list' as a dict key (unhashable type: 'list')";
    assert_eq!(names[0].key().unwrap_err().0, unhashable);
    assert_eq!(names[1].key().unwrap_err().0, unhashable);
    assert_eq!(names[2], NameKey::Str("s1".into()));
    // ["a"] before ["b"]: compared item by item
    assert_eq!(
        order(r#"[{"name": ["a", 2], "state": "running"}, {"name": ["a", 1, 0], "state": "running"}, {"name": ["a"], "state": "running"}]"#),
        "['a'] ['a', 1, 0] ['a', 2]"
    );
    // a list and a str still don't compare
    let out = r#"[{"name": ["a"], "state": "running"}, {"name": "b", "state": "running"}]"#;
    assert!(settings::sessions(true, out, false, 0, "/h").unwrap_err().0.starts_with("TypeError: '<' not supported between instances of "));
}

#[test]
fn open_runs_the_agents_app_or_a_terminal() {
    let cli = std::ffi::OsStr::new("/usr/bin/pulsar");
    let s = |agent: Option<&str>| SessionInfo {
        name: "work".into(),
        agent: agent.map(String::from),
        agent_truthy: agent.is_some_and(|a| !a.is_empty()),
        agent_type: "str",
        ..Default::default()
    };
    let words = |v: Vec<std::ffi::OsString>| v.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
    assert_eq!(
        words(settings::open_session_argv(cli, Some(std::ffi::OsStr::new("/x/pulsar-agents")), &s(Some("claude"))).unwrap()),
        "/x/pulsar-agents work"
    );
    assert_eq!(
        words(settings::open_session_argv(cli, None, &s(Some("claude"))).unwrap()),
        "ptyxis -s --new-window -- /usr/bin/pulsar agent run claude --tmux work"
    );
    // the tmux branch reads PULSAR_AGENT_TMUX_SOCKET: tests/env.rs
}

/// The TypeErrors PyGObject raised for a value that isn't a str, as the
/// Python app printed them in the side-by-side run
#[test]
fn a_value_that_is_not_a_str_is_pygobjects_type_error() {
    let Sessions::Rows { names, .. } = settings::sessions(true, r#"[{"name": 5}]"#, false, 0, "/h").unwrap() else { panic!() };
    assert_eq!(names, [NameKey::Other(py::Raised("TypeError: Must be string, not int".into()))]);
    let m = settings::manifest(r#"{"release": 5}"#);
    assert_eq!(m.error.unwrap().0, "TypeError: Must be string, not int");
    let s = SessionInfo { name: "s".into(), agent_truthy: true, agent_type: "int", ..Default::default() };
    assert_eq!(
        settings::open_session_argv(std::ffi::OsStr::new("/p"), None, &s).unwrap_err().0,
        "TypeError: expected str, bytes or os.PathLike object, not int"
    );
}
