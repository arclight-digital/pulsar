//! tests/agents-app.bats' tests of pulsar_gui.py that set the environment
//! (HOME, TZ, PULSAR_CLI, PULSAR_SANDBOX_HOMES, CODEX_HOME, PATH), by name.
//! They share this process's environment, so each holds ENV while it runs;
//! TZ is set once, before any local time is read (MST7: the bats tests'
//! days fall the same in it as in the zones they ran in, and it needs no
//! tzdata).

use pulsar_gui::json::{self, loads, Value};
use pulsar_gui::*;
use std::sync::{Mutex, MutexGuard, Once};

static ENV: Mutex<()> = Mutex::new(());
static FIRST: Once = Once::new();

fn env() -> MutexGuard<'static, ()> {
    let g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    FIRST.call_once(|| {
        std::env::set_var("TZ", "MST7");
        std::env::set_var("PULSAR_CLI", "/usr/bin/pulsar");
        std::env::set_var("PULSAR_SANDBOX_HOMES", "/box");
        std::env::remove_var("CODEX_HOME");
    });
    g
}

fn v(s: &str) -> Value {
    loads(s).unwrap_or_else(|| panic!("bad fixture {s}"))
}

fn tmp(name: &str) -> std::path::PathBuf {
    let t = std::env::temp_dir().join(format!("pulsar-gui-env-{name}.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    std::fs::create_dir_all(&t).unwrap();
    t
}

#[test]
fn a_new_session_starts_with_agent_run_tmux_new_in_its_folder_worktree_sandbox_title_and_prompt_only_when_asked() {
    let _g = env();
    assert_eq!(run_argv("claude", "fix", "/home/u/p", false, None, None, None).join(" "), "/usr/bin/pulsar agent run claude --tmux fix --new --dir /home/u/p");
    assert_eq!(
        run_argv("agy", "fix", "/home/u/p", true, Some(true), None, None).join(" "),
        "/usr/bin/pulsar agent run agy --sandbox --tmux fix --new --dir /home/u/p --worktree"
    );
    assert_eq!(
        run_argv("codex", "fix", "/home/u/p", false, Some(false), None, None).join(" "),
        "/usr/bin/pulsar agent run codex --no-sandbox --tmux fix --new --dir /home/u/p"
    );
    let a = run_argv("claude", "fix", "/p", false, None, Some("Fix it"), Some("fix the tests"));
    assert_eq!(a[a.len() - 4..], ["--title", "Fix it", "--prompt", "fix the tests"]);
}

#[test]
fn a_row_says_what_a_session_is_doing_and_since_when_a_stopped_one_says_so_only_when_it_may_come_back_on_another_conversation() {
    let _g = env();
    let now = 1_000_000;
    let st = |s: String| session_status(&v(&s), now, false);
    assert_eq!(st(format!(r#"{{"state": "waiting", "waiting_for": "Notification", "last_active": {}}}"#, now - 120)), "Needs you · 2 min ago");
    assert_eq!(st(format!(r#"{{"state": "waiting", "waiting_for": "Stop", "last_active": {}}}"#, now - 10)), "Your turn");
    assert_eq!(st(format!(r#"{{"state": "running", "started": {}}}"#, now - 840)), "Working · 14 min");
    assert_eq!(st(format!(r#"{{"state": "ended", "last_active": {}}}"#, now - 90000)), "Stopped · yesterday");
    assert_eq!(st(r#"{"state": "ended"}"#.into()), "Stopped");
    let notes: Vec<&str> = [
        r#"{"agent": "claude"}"#,
        r#"{"agent": "opencode"}"#,
        r#"{"agent": "agy", "conversation": "u"}"#,
        r#"{"agent": "agy"}"#,
        r#"{"agent": "codex", "worktree_of": "/r"}"#,
        r#"{"agent": "codex"}"#,
        r#"{"agent": null}"#,
    ]
    .iter()
    .map(|s| resume_note(&v(s)))
    .collect();
    assert_eq!(
        notes,
        [
            "Resuming",
            "Resuming",
            "Resuming",
            "Resuming this folder's latest conversation",
            "Resuming",
            "Resuming this folder's latest conversation",
            "Starting"
        ]
    );
}

#[test]
fn meters_codexs_last_token_count_gives_the_context_its_window_and_both_limits_by_their_length() {
    let _g = env();
    let t = tmp("codex");
    let (h, d, d2) = (t.join("h"), t.join("proj"), t.join("proj2"));
    for x in [h.join(".codex/sessions/2026/11/18"), h.join(".codex/sessions/2026/11/17"), d.clone(), d2.clone(), h.join("zero/.codex/sessions/2026/11/18")] {
        std::fs::create_dir_all(x).unwrap();
    }
    let ds = d.to_str().unwrap();
    let a = [
        format!(r#"{{"type":"session_meta","payload":{{"cwd":"{ds}"}}}}"#),
        r#"{"type":"turn_context","payload":{"approval_policy":"untrusted","sandbox_policy":{"type":"read-only"}}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":10},"model_context_window":100},"rate_limits":null}}"#.into(),
        r#"{"type":"turn_context","payload":{"approval_policy":"never","sandbox_policy":{"type":"danger-full-access"}}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"agent_message"}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":96000},"model_context_window":272000},"rate_limits":{"primary":{"used_percent":23.5,"window_minutes":300,"resets_at":5},"secondary":{"used_percent":41,"window_minutes":10080,"resets_at":9}}}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":null}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"agent_message","message":"token_count","info":{"last_token_usage":{"total_tokens":1}}}}"#.into(),
        // a new turn under way, its settings changed twice, nothing counted yet: the newest settings
        r#"{"type":"turn_context","payload":{"approval_policy":"untrusted","sandbox_policy":{"type":"read-only"}}}"#.into(),
        r#"{"type":"turn_context","payload":{"approval_policy":"on-request","sandbox_policy":{"type":"workspace-write"}}}"#.into(),
    ];
    std::fs::write(h.join(".codex/sessions/2026/11/18/rollout-a.jsonl"), a.join("\n") + "\n").unwrap();
    let z = [
        format!(r#"{{"type":"session_meta","payload":{{"cwd":"{ds}"}}}}"#),
        r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":0},"model_context_window":9},"rate_limits":null}}"#.into(),
    ];
    std::fs::write(h.join("zero/.codex/sessions/2026/11/18/rollout-z.jsonl"), z.join("\n") + "\n").unwrap();
    std::fs::write(
        h.join(".codex/sessions/2026/11/17/rollout-b.jsonl"),
        "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/elsewhere\"}}\n{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"last_token_usage\":{\"total_tokens\":1},\"model_context_window\":2}}}\n",
    )
    .unwrap();
    // the usual order: a turn's settings, then its count
    let c = [
        format!(r#"{{"type":"session_meta","payload":{{"cwd":"{}"}}}}"#, d2.to_str().unwrap()),
        r#"{"type":"turn_context","payload":{"approval_policy":"never","sandbox_policy":{"type":"danger-full-access"}}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":7},"model_context_window":70},"rate_limits":null}}"#.into(),
    ];
    std::fs::write(h.join(".codex/sessions/2026/11/17/rollout-c.jsonl"), c.join("\n") + "\n").unwrap();
    std::env::set_var("HOME", &h);
    let s = |dir: &str| session_meter(&v(&format!(r#"{{"agent": "codex", "dir": "{dir}", "sandbox": "off"}}"#)));
    let m = s(ds).unwrap();
    assert_eq!((m.get("context"), m.get("window")), (Some(&Value::Int(96000)), Some(&Value::Int(272000))));
    assert_eq!(py::round(m.get("percent").unwrap().as_f64().unwrap()), 35);
    let lims: Vec<String> = m
        .get("limits")
        .unwrap()
        .as_list()
        .unwrap()
        .iter()
        .map(|l| format!("({}, {}, {})", json::repr(l.get("label").unwrap()), json::repr(l.get("percent").unwrap()), json::repr(l.get("resets_at").unwrap())))
        .collect();
    assert_eq!(format!("[{}] {}", lims.join(", "), json::repr(m.get("mode").unwrap())), "[('5-hour', 23.5, 5), ('Weekly', 41.0, 9)] {'approval': 'on-request', 'sandbox': 'workspace-write'}");
    assert_eq!(
        format!("{} {} {}", window_label(Some(&Value::Int(60))), window_label(Some(&Value::Int(2880))), json::repr(s(d2.to_str().unwrap()).unwrap().get("mode").unwrap())),
        "1-hour 2-day {'approval': 'never', 'sandbox': 'danger-full-access'}"
    );
    assert_eq!(s("/nowhere"), None);
    std::env::set_var("CODEX_HOME", h.join("zero/.codex"));
    assert_eq!(s(ds), None);
    std::env::remove_var("CODEX_HOME");
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn meters_a_sandboxed_sessions_agent_files_are_read_from_its_sandbox_home_first() {
    let _g = env();
    std::env::set_var("HOME", "/home/u");
    let homes = |sb: &str| agent_homes(&v(&format!(r#"{{"agent": "codex", "sandbox": "{sb}"}}"#))).iter().map(|p| p.display().to_string()).collect::<Vec<_>>();
    assert_eq!(homes("on"), ["/box/codex", "/home/u"]);
    assert_eq!(homes("off"), ["/home/u", "/box/codex"]);
    assert_eq!(
        format!("{} {}", resets_in(Some(&Value::Int(1000 + 7500)), 1000).unwrap(), resets_in(Some(&Value::Int(10)), 1000).unwrap()),
        "resets in 2 h 5 min resets now"
    );
}

#[test]
fn another_machines_sessions_are_remembered_as_it_last_listed_them_and_shown_dimmed_while_it_doesnt_answer() {
    let _g = env();
    let remote = v(r#"{"machines": [{"name": "talos", "ok": true}, {"name": "mag", "ok": false, "error": "No route to host"}],
          "sessions": [{"name": "train", "machine": "talos", "agent": "claude", "state": "running", "dir": "/h/rl",
                        "usage": {"context": 5}, "account": "n@work.example"}, {"name": "old", "machine": "talos", "archived": 7}]}"#);
    let seen0 = v(r#"{"mag": {"at": 50, "sessions": [{"name": "fix", "agent": "codex", "dir": "/h/p"}]}}"#);
    let seen = Value::Dict(remember_machines(Some(&seen0), Some(&remote), 100));
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Dict(d) => {
                let mut kv: Vec<(String, Value)> = d.iter().map(|(k, v)| (k.to_string(), sorted(v))).collect();
                kv.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Dict(json::Dict(kv))
            }
            Value::List(l) => Value::List(l.iter().map(sorted).collect()),
            x => x.clone(),
        }
    }
    assert_eq!(
        json::dumps(&sorted(&seen)),
        r#"{"mag": {"at": 50, "sessions": [{"agent": "codex", "dir": "/h/p", "name": "fix"}]}, "talos": {"at": 100, "sessions": [{"account": "n@work.example", "agent": "claude", "dir": "/h/rl", "last_active": null, "name": "train", "project": null, "sandbox": null, "started": null, "title": null, "usage": {"context": 5}, "worktree_of": null}]}}"#
    );
    // talos answers again without its session: what it says now is what is kept
    let again = remember_machines(Some(&seen), Some(&v(r#"{"machines": [{"name": "talos", "ok": true}], "sessions": []}"#)), 200);
    assert_eq!(json::dumps(again.get("talos").unwrap()), r#"{"at": 200, "sessions": []}"#);
    // a failed answer changes nothing
    assert_eq!(Value::Dict(remember_machines(Some(&seen), None, 300)), seen);
    let ms = ["talos".to_string(), "mag".to_string()];
    let out = merge_machine_sessions(&[v(r#"{"name": "here"}"#)], Some(&remote), Some(&seen), Some(&ms));
    let rows: Vec<Value> = out
        .iter()
        .map(|s| Value::List(vec![s.get("name").cloned().unwrap(), s.get("state").cloned().unwrap_or(Value::Null), s.get("offline").cloned().unwrap_or(Value::Null), s.get("seen_at").cloned().unwrap_or(Value::Null)]))
        .collect();
    assert_eq!(
        json::dumps(&Value::List(rows)),
        r#"[["here", null, null, null], ["train@talos", "running", null, null], ["old@talos", null, null, null], ["fix@mag", "offline", "unreachable", 50]]"#
    );
    // before the first answer: checking; a machine no longer set up: gone
    let out = merge_machine_sessions(&[], None, Some(&seen), Some(&["mag".to_string()]));
    let rows: Vec<Value> = out.iter().map(|s| Value::List(vec![s.get("name").cloned().unwrap(), s.get("offline").cloned().unwrap()])).collect();
    assert_eq!(json::dumps(&Value::List(rows)), r#"[["fix@mag", "checking"]]"#);
    assert_eq!(session_status(&out[0], 50 + 7200 + 10, false), "Checking mag…");
    let mut o = out[0].clone();
    o.set("offline", Value::str("unreachable"));
    assert_eq!(session_status(&o, 50 + 7200 + 10, false), "mag isn't answering · seen 2 h ago");
}

/// With a stand-in git on PATH (it answers as the bats test's repository
/// would: its common dir, and the branches fix-the-login and other).
#[test]
fn a_new_sessions_name_avoids_the_repositorys_branches_and_worktrees_which_worktree_would_reuse() {
    let _g = env();
    let t = tmp("repo");
    let r = t.join("repo");
    std::fs::create_dir_all(r.join(".worktrees/old-one")).unwrap();
    std::fs::create_dir_all(r.join("sub")).unwrap();
    let bin = t.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let rs = r.to_str().unwrap();
    let git = format!(
        "#!/bin/sh\ncase \"$*\" in\n\
         \"-C {rs} rev-parse --path-format=absolute --git-common-dir\"|\"-C {rs}/sub rev-parse --path-format=absolute --git-common-dir\") echo \"{rs}/.git\" ;;\n\
         \"-C {rs} for-each-ref --format=%(refname:lstrip=2) refs/heads\"|\"-C {rs}/sub for-each-ref --format=%(refname:lstrip=2) refs/heads\") printf 'fix-the-login\\nother\\nmain\\n' ;;\n\
         *\" rev-parse \"*) echo 'fatal: not a git repository' >&2; exit 128 ;;\n\
         *) echo \"unexpected: $*\" >&2; exit 2 ;;\nesac\n"
    );
    std::fs::write(bin.join("git"), git).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let old = std::env::var_os("PATH");
    std::env::set_var("PATH", &bin);
    let sorted = |s: std::collections::HashSet<String>| {
        let mut v: Vec<String> = s.into_iter().collect();
        v.sort();
        v
    };
    let a = sorted(repo_names(rs));
    let b = sorted(repo_names(&format!("{rs}/sub")));
    let c = slug_name("Fix the login", &repo_names(rs), 4);
    let d = sorted(repo_names(t.to_str().unwrap()));
    match old {
        Some(p) => std::env::set_var("PATH", p),
        None => std::env::remove_var("PATH"),
    }
    assert_eq!(a, ["fix-the-login", "main", "old-one", "other"]);
    assert_eq!(b, a);
    assert_eq!(c, "fix-the-login-2");
    assert!(d.is_empty(), "{d:?}");
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn what_waits_on_you_the_sidebars_line_is_short_a_folded_group_and_a_row_show_messages_with_the_neutral_dot_the_stopped_page_says_what_continue_does_and_what_waits() {
    let _g = env();
    assert_eq!(session_status(&v(r#"{"state": "ended", "staged": 3, "last_active": 400}"#), 1000, true), "Stopped · 10 min ago · 3 messages");
    assert_eq!(session_status(&v(r#"{"state": "ended", "staged": 1, "last_active": 400}"#), 1000, false), "Stopped · 10 min ago · 1 message for you to pass on");
    assert_eq!(stopped_title(&v(&format!(r#"{{"last_active": {}}}"#, 1000 - 3 * 3600)), 1000), "Stopped 3 h ago");
    assert_eq!(
        stopped_text(&v(r#"{"agent": "claude", "staged": 2}"#)),
        "Continue starts the agent again where it left off.\n2 messages from other sessions wait for you in the Inbox.\nWhat it changed is in Changes, and History can take the files back (Ctrl+Shift+D)."
    );
    assert!(stopped_text(&v(r#"{"agent": "codex", "dir": "/p"}"#))
        .contains("Continue starts the agent on this folder's latest conversation, which may be another session's."));
}

// tests/pulsar.bats' three tests of what Pulsar Settings takes from
// pulsar_gui.py, by name (Settings imports these; its port carries a copy).

#[test]
fn settings_agents_page_a_sessions_line_its_details_and_waiting_ones_first() {
    let _g = env();
    std::env::set_var("HOME", "/home/u");
    let now = 1_000_000;
    let w = v(r#"{"name": "fix", "agent": "claude", "state": "waiting", "waiting_for": "Stop", "started": 999940,
     "dir": "/home/u/p/.worktrees/fix", "worktree_of": "/home/u/p",
     "usage": {"model": "claude-opus-5-5", "context": 142310, "read": 4210000, "read_cached": 3980000,
               "written": 38200, "requests": 41, "subagent_requests": 6}}"#);
    let r = v(r#"{"name": "a", "agent": "codex", "state": "running", "started": 992500, "dir": "/srv/x", "usage": null}"#);
    let e = v(r#"{"name": "b", "agent": null, "state": "ended"}"#);
    let mut wn = w.clone();
    wn.set("waiting_for", Value::str("Notification"));
    assert_eq!(session_subtitle(&w, now), "Claude Code · Waiting for you");
    assert_eq!(session_subtitle(&wn, now), "Claude Code · Needs you");
    assert_eq!(session_subtitle(&r, now), "Codex CLI · Running for 2 h 5 min");
    assert_eq!(session_subtitle(&e, now), "Started by hand · Ended");
    let rows: Vec<String> = session_rows(&w).into_iter().map(|(t, s)| format!("{t}: {s}")).collect();
    assert_eq!(
        rows,
        [
            "Folder: ~/p/.worktrees/fix (worktree of ~/p, branch fix)",
            "Context: 142k tokens now · claude-opus-5-5",
            "Tokens: 4.2M read (4.0M from the cache) · 38k written · 41 requests, and 6 by subagents"
        ]
    );
    assert_eq!(session_rows(&r), [("Folder".to_string(), "/srv/x".to_string())]);
    let mut all = [e.clone(), r.clone(), w.clone()];
    all.sort_by_key(session_order);
    assert_eq!(all.iter().map(|s| s.get_str("name").unwrap()).collect::<Vec<_>>().join(" "), "fix a b");
    let t = |n: i64| tokens(Some(&Value::Int(n)));
    assert_eq!(format!("{} {} {} {} {} {}", ago(59), ago(3600), ago(2 * 86400 + 5), t(950), t(2500), t(3_250_000)), "0 min 1 h 2 days 950 3k 3.2M");
}

#[test]
fn settings_forget_says_a_conversation_is_lost_only_for_claude_code_the_one_agent_start_resumes() {
    let _g = env();
    assert_eq!(forget_body(&v(r#"{"name": "a", "agent": "claude"}"#)), "Start can no longer bring its conversation back, and its undo snapshots are deleted.");
    assert_eq!(forget_body(&v(r#"{"name": "b", "agent": "codex"}"#)), "Its undo snapshots are deleted.");
    assert_eq!(forget_body(&v(r#"{"name": "c", "agent": null}"#)), "Its undo snapshots are deleted.");
    assert_eq!(
        forget_body(&v(r#"{"name": "d", "agent": "gemini", "worktree_of": "/home/u/p"}"#)),
        "Its undo snapshots are deleted. Its worktree is removed if it has no uncommitted changes. The branch is kept."
    );
}

/// With what `agent sessions --forget --json` answered in the bats test
/// (its CLI run there; here the answers it gave, as fixtures).
#[test]
fn settings_forget_says_when_the_worktree_or_the_undo_snapshots_stayed_behind() {
    let _g = env();
    std::env::set_var("HOME", "/home/u");
    let proj = "/home/u/code/proj";
    assert_eq!(forget_left(Some(&v(&format!(r#"{{"name": "fix", "dir": "{proj}/.worktrees/fix", "worktree": "removed", "snapshots": "deleted"}}"#)))), None);
    let (h, b) = forget_left(Some(&v(&format!(r#"{{"name": "dirty", "dir": "{proj}/.worktrees/dirty", "worktree": "kept", "snapshots": "deleted"}}"#)))).unwrap();
    let want = format!("Worktree kept|dirty is forgotten. Its worktree ~/code/proj/.worktrees/dirty is still there: {} won't remove a worktree with uncommitted changes. In a terminal, {} worktree remove {proj}/.worktrees/dirty says why.", "git", "git");
    assert_eq!(format!("{h}|{b}"), want);
    let (h, b) = forget_left(Some(&v(r#"{"name": "side", "snapshots": "left", "worktree": "none", "dir": "/gone/sub"}"#))).unwrap();
    let want = format!("Undo snapshots kept|side is forgotten. /gone/sub is gone, so its undo snapshots couldn't be deleted. If it was in a {} repository, {} for-each-ref refs/pulsar/undo/side/ there lists them.", "git", "git");
    assert_eq!(format!("{h}|{b}"), want);
}

fn vi(mut n: u64) -> Vec<u8> {
    let mut b = vec![];
    loop {
        let c = (n & 0x7f) as u8;
        n >>= 7;
        b.push(c | if n != 0 { 0x80 } else { 0 });
        if n == 0 {
            return b;
        }
    }
}
fn ld(f: u64, b: &[u8]) -> Vec<u8> {
    [vi(f << 3 | 2), vi(b.len() as u64), b.to_vec()].concat()
}
fn iv(f: u64, n: u64) -> Vec<u8> {
    [vi(f << 3), vi(n)].concat()
}

#[test]
fn meters_antigravitys_conversation_database_holds_the_tokens_in_context_and_the_window_as_protobuf() {
    let _g = env();
    let t = tmp("agy");
    let h = t.join("h");
    let d = h.join(".gemini/antigravity-cli/conversations");
    std::fs::create_dir_all(&d).unwrap();
    let cw = [iv(1, 402012), iv(4, 512000)].concat();
    let blob = ld(1, &[iv(2, 7), ld(9, &[iv(3, 1), ld(10, &cw)].concat())].concat());
    let c = rusqlite::Connection::open(d.join("c1.db")).unwrap();
    c.execute_batch("create table gen_metadata (idx integer primary key, data blob)").unwrap();
    c.execute("insert into gen_metadata values (1, ?)", [ld(1, &ld(9, &ld(10, &[iv(1, 5), iv(4, 10)].concat())))]).unwrap();
    c.execute("insert into gen_metadata values (2, ?)", [&blob]).unwrap();
    drop(c);
    std::env::set_var("HOME", &h);
    assert_eq!(pb_get(&blob, &[1, 9, 10]), Some(Pb::Bytes(cw.clone())));
    assert_eq!(pb_fields(&[iv(1, 300), ld(2, b"hi")].concat()), Some(vec![(1, Pb::Int(300)), (2, Pb::Bytes(b"hi".to_vec()))]));
    let m = session_meter(&v(r#"{"agent": "agy", "conversation": "c1", "sandbox": "off"}"#)).unwrap();
    assert_eq!(
        (m.get("context"), m.get("window"), py::round(m.get("percent").unwrap().as_f64().unwrap())),
        (Some(&Value::Int(402012)), Some(&Value::Int(512000)), 79)
    );
    assert_eq!(session_meter(&v(r#"{"agent": "agy", "conversation": "nope", "sandbox": "off"}"#)), None);
    assert_eq!(session_meter(&v(r#"{"agent": "agy"}"#)), None);
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn meters_opencodes_last_assistant_message_with_tokens_input_plus_the_cache_read_and_written() {
    let _g = env();
    let t = tmp("opencode");
    let h = t.join("h");
    let d = h.join(".local/share/opencode");
    std::fs::create_dir_all(&d).unwrap();
    let c = rusqlite::Connection::open(d.join("opencode.db")).unwrap();
    c.execute_batch("create table session_message (id text, session_id text, type text, data text)").unwrap();
    for (a, b, ty, data) in [
        ("m1", "ses_a", "assistant", r#"{"tokens": {"input": 5, "output": 1, "cache": {"read": 0, "write": 0}}}"#),
        ("m2", "ses_b", "assistant", r#"{"tokens": {"input": 999, "output": 1}}"#),
        ("m3", "ses_a", "assistant", r#"{"tokens": {"input": 1200, "output": 300, "cache": {"read": 40000, "write": 800}}}"#),
        ("m4", "ses_a", "user", r#"{"text": "hi"}"#),
    ] {
        c.execute("insert into session_message values (?, ?, ?, ?)", [a, b, ty, data]).unwrap();
    }
    drop(c);
    std::env::set_var("HOME", &h);
    let m = session_meter(&v(r#"{"agent": "opencode", "conversation": "ses_a", "sandbox": "off"}"#)).unwrap();
    assert_eq!(
        format!("{} {} {}", json::repr(m.get("context").unwrap()), json::repr(m.get("window").unwrap()), json::repr(m.get("percent").unwrap())),
        "42000 None None"
    );
    // opencode's other column name; then a message that isn't JSON: the read gives up
    let c = rusqlite::Connection::open(d.join("opencode.db")).unwrap();
    c.execute_batch("alter table session_message rename column session_id to sessionID").unwrap();
    drop(c);
    let m = session_meter(&v(r#"{"agent": "opencode", "conversation": "ses_a", "sandbox": "off"}"#)).unwrap();
    assert_eq!(json::repr(m.get("context").unwrap()), "42000");
    let c = rusqlite::Connection::open(d.join("opencode.db")).unwrap();
    c.execute("insert into session_message values (?, ?, ?, ?)", ["m5", "ses_a", "assistant", "{not json"]).unwrap();
    drop(c);
    assert_eq!(session_meter(&v(r#"{"agent": "opencode", "conversation": "ses_a", "sandbox": "off"}"#)), None);
    assert_eq!(session_meter(&v(r#"{"agent": "opencode", "sandbox": "off"}"#)), None);
    let _ = std::fs::remove_dir_all(&t);
}
