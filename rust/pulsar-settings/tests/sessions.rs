//! The Agents page: a session's line, its details and its dialogs (the
//! words are pulsar-gui's, the same the Agents app shows), the order of
//! the rows, and what Open runs.

use pulsar_gui::json::{self, Value};
use pulsar_settings::settings::{self, SessionInfo, Sessions};

/// HOME is /home/u for every test here: the first one sets it before any reads it
fn j(s: &str) -> Value {
    static HOME: std::sync::Once = std::sync::Once::new();
    HOME.call_once(|| std::env::set_var("HOME", "/home/u"));
    json::from_str::<Value>(s).unwrap()
}

fn rows(out: &str, now: i64) -> Vec<(String, settings::SessionView)> {
    j("null");
    match settings::sessions(true, out, false, now) {
        Sessions::Rows(r) => r,
        other => panic!("{other:?}"),
    }
}

fn order(list: &str) -> String {
    rows(list, 0).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(" ")
}

#[test]
fn a_sessions_line_its_details_and_waiting_ones_first() {
    let now = 1_000_000;
    let w = j(r#"{"name": "fix", "agent": "claude", "state": "waiting", "waiting_for": "Stop", "started": 999940,
        "dir": "/home/u/p/.worktrees/fix", "worktree_of": "/home/u/p",
        "usage": {"model": "claude-opus-5-5", "context": 142310, "read": 4210000, "read_cached": 3980000,
                  "written": 38200, "requests": 41, "subagent_requests": 6}}"#);
    let w_note = j(r#"{"name": "fix", "agent": "claude", "state": "waiting", "waiting_for": "Notification"}"#);
    let r = j(r#"{"name": "a", "agent": "codex", "state": "running", "started": 992500, "dir": "/srv/x", "usage": null}"#);
    let e = j(r#"{"name": "b", "agent": null, "state": "ended"}"#);
    let sub = |s: &Value| settings::session_view("n", s, now).subtitle;
    assert_eq!(sub(&w), "Claude Code · Waiting for you");
    assert_eq!(sub(&w_note), "Claude Code · Needs you");
    assert_eq!(sub(&r), "Codex CLI · Running for 2 h 5 min");
    assert_eq!(sub(&e), "Started by hand · Ended");
    let lines: Vec<String> = settings::session_view("fix", &w, now).rows.into_iter().map(|(t, s)| format!("{t}: {s}")).collect();
    assert_eq!(
        lines,
        [
            "Folder: ~/p/.worktrees/fix (worktree of ~/p, branch fix)",
            "Context: 142k tokens now · claude-opus-5-5",
            "Tokens: 4.2M read (4.0M from the cache) · 38k written · 41 requests, and 6 by subagents",
        ]
    );
    assert_eq!(settings::session_view("a", &r, now).rows, [("Folder".to_string(), "/srv/x".to_string())]);
    assert_eq!(
        order(r#"[{"name": "b", "agent": null, "state": "ended"}, {"name": "a", "state": "running"}, {"name": "fix", "state": "waiting"}]"#),
        "fix a b"
    );
}

#[test]
fn forget_says_a_conversation_is_lost_only_for_claude_code() {
    let body = |s: &str| settings::session_view("n", &j(s), 0).info.forget_dialog().1;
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

/// Lines of the shape `agent sessions --forget --json` writes, read as
/// Settings reads them: the last line
#[test]
fn forget_says_when_the_worktree_or_the_undo_snapshots_stayed_behind() {
    j("null");
    let proj = "/home/u/code/proj";
    assert_eq!(
        settings::forget_done(&format!(r#"{{"name":"fix","snapshots":"dropped","worktree":"removed","dir":"{proj}/.worktrees/fix","reason":"","scratch_freed":0}}"#)),
        None
    );
    let (head, body) = settings::forget_done(&format!(
        "{{\"name\":\"dirty\",\"snapshots\":\"dropped\",\"worktree\":\"kept\",\"dir\":\"{proj}/.worktrees/dirty\",\"reason\":\"contains modified or untracked files\",\"scratch_freed\":0}}\n"
    ))
    .unwrap();
    assert_eq!(
        format!("{head}|{body}"),
        format!("Worktree kept|dirty is forgotten. Its worktree ~/code/proj/.worktrees/dirty is still there: git won't remove a worktree with uncommitted changes. In a terminal, git worktree remove {proj}/.worktrees/dirty says why.")
    );
    let (head, body) =
        settings::forget_done("removing\n{\"name\": \"side\", \"snapshots\": \"left\", \"worktree\": \"none\", \"dir\": \"/gone/sub\"}").unwrap();
    assert_eq!(
        format!("{head}|{body}"),
        "Undo snapshots kept|side is forgotten. /gone/sub is gone, so its undo snapshots couldn't be deleted. If it was in a git repository, git for-each-ref refs/pulsar/undo/side/ there lists them."
    );
    // not an object, or not JSON: nothing to say
    assert_eq!(settings::forget_done("[1]"), None);
    assert_eq!(settings::forget_done("not json"), None);
}

#[test]
fn sessions_sort_waiting_then_running_then_by_name() {
    assert_eq!(
        order(r#"[{"name": "c", "state": "running"}, {"name": "b"}, {"name": "a", "state": "running"}, {"name": "z", "state": "waiting"}]"#),
        "z a c b"
    );
    // a session with no name, or one that is not text, has no row
    assert_eq!(order(r#"[{"name": "a"}, {"state": "ended"}, {"name": null}, {"name": 5}, {"name": ["x"]}, {"name": ""}, 7]"#), "a");
}

#[test]
fn the_agents_app_row_counts_what_is_live() {
    let app = |out: &str| settings::sessions(true, out, true, 0);
    let out = r#"[{"name": "a", "state": "waiting"}, {"name": "b", "state": "running"}, {"name": "c", "state": "running"},
                 {"name": "d", "state": "ended", "archived": 1796446365}, {"name": "e", "state": "ended"}]"#;
    assert_eq!(app(out), Sessions::AppRow("1 needs you · 2 working · 4 sessions".into()));
    let out = r#"[{"name": "a", "state": "waiting"}, {"name": "b", "state": "waiting"}]"#;
    assert_eq!(app(out), Sessions::AppRow("2 need you · 2 sessions".into()));
    assert_eq!(app(r#"[{"name": "e", "state": "ended"}]"#), Sessions::AppRow("1 session".into()));
    assert_eq!(app("[]"), Sessions::AppRow("No sessions yet".into()));
    // a failed listing, or one that is not a list: nothing changes
    assert_eq!(settings::sessions(false, "[]", true, 0), Sessions::Nothing);
    assert_eq!(settings::sessions(true, "{}", false, 0), Sessions::Nothing);
    assert_eq!(settings::sessions(true, "not json", false, 0), Sessions::Nothing);
}

#[test]
fn the_session_rows_without_the_agents_app() {
    let out = r#"[{"name": "old", "agent": "claude", "state": "ended", "snapshots": 2, "dir": "/home/u/p"},
                 {"name": "new", "agent": "codex", "state": "waiting", "snapshots": 0},
                 {"name": "hand", "state": "ended"}]"#;
    let r = rows(out, 100);
    assert_eq!(r.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["new", "hand", "old"]);
    let (_, v) = &r[2];
    assert_eq!(v.subtitle, "Claude Code · Ended");
    assert!(!v.live && v.go_visible);
    assert_eq!(v.rows, [("Folder".to_string(), "~/p".to_string())]);
    assert!(v.snapshots);
    assert!(v.info.ended() && v.info.agent() == Some("claude"));
    assert_eq!(v.info.end_dialog().0, "End old?");
    assert_eq!(v.info.end_dialog().1, "The agent stops, and the session closes. Starting it again resumes the conversation.");
    let (_, v) = &r[0];
    assert!(v.live && v.go_visible && !v.snapshots);
    assert_eq!(v.info.end_dialog().1, "The agent stops, and the session closes.");
    // ended and started by hand: nothing to open or start
    let (_, v) = &r[1];
    assert!(!v.live && !v.go_visible && !v.snapshots);
    // a count that is not a number is no snapshots
    assert!(!rows(r#"[{"name": "s", "snapshots": "some"}]"#, 0)[0].1.snapshots);
}

#[test]
fn open_runs_the_agents_app_or_a_terminal() {
    let cli = std::ffi::OsStr::new("/usr/bin/pulsar");
    let s = |agent: &str| SessionInfo { name: "work".into(), s: j(&format!(r#"{{"name": "work", "agent": {agent}}}"#)) };
    let words = |v: Vec<std::ffi::OsString>| v.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
    assert_eq!(
        words(settings::open_session_argv(cli, Some(std::ffi::OsStr::new("/x/pulsar-agents")), &s("\"claude\""))),
        "/x/pulsar-agents work"
    );
    assert_eq!(
        words(settings::open_session_argv(cli, None, &s("\"claude\""))),
        "ptyxis -s --new-window -- /usr/bin/pulsar agent run claude --tmux work"
    );
    // an agent that is not a name is a session started by hand: tests/env.rs has its command
    for odd in ["null", "\"\"", "7"] {
        assert!(words(settings::open_session_argv(cli, None, &s(odd))).contains(" tmux -L "), "{odd}");
    }
}
