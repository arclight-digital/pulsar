//! tests/agents-app.bats' tests of what pulsar_gui.py decides, by name,
//! with the same inputs and the same answers. (The ones that need an
//! environment, HOME, TZ, PULSAR_CLI, are in env.rs, in a binary of
//! their own.)

use pulsar_gui::json::{self, Dict, Value, D, J};
use pulsar_gui::*;
use std::collections::{BTreeSet, HashSet};

fn v(s: &str) -> Value {
    json::from_str::<Value>(s).unwrap_or_else(|_| panic!("bad fixture {s}"))
}
fn taken(xs: &[&str]) -> HashSet<String> {
    xs.iter().map(|s| s.to_string()).collect()
}
fn dict(s: &str) -> Dict {
    v(s).as_object().unwrap().clone()
}

#[test]
fn a_new_sessions_name_comes_from_its_folder_made_a_valid_session_name_and_never_one_that_is_taken() {
    assert_eq!(session_name_for(Some("/home/u/code/my app"), &taken(&[])), "my-app");
    assert_eq!(session_name_for(Some("/home/u/code/my app/"), &taken(&["my-app"])), "my-app-2");
    assert_eq!(session_name_for(Some("/home/u/code/my app"), &taken(&["my-app", "my-app-2"])), "my-app-3");
    assert_eq!(session_name_for(Some("/home/u/-x.y"), &taken(&[])), "x-y");
    assert_eq!(session_name_for(Some("/"), &taken(&[])), "session");
    let ok: Vec<bool> = ["ok_1-a", "-no", "a b", ""].iter().map(|s| NAME_OK.is_match(s)).collect();
    assert_eq!(ok, [true, false, false, false]);
}

#[test]
fn a_session_started_with_a_prompt_is_named_and_titled_from_it_without_one_from_its_folder() {
    assert_eq!(slug_name("Fix the flaky login test!", &taken(&[]), 4), "fix-the-flaky-login");
    assert_eq!(slug_name("Fix the flaky login test", &taken(&["fix-the-flaky-login"]), 4), "fix-the-flaky-login-2");
    assert_eq!(slug_name("!!", &taken(&[]), 4), "");
    assert_eq!(
        title_from_prompt("Fix the flaky login test in auth so that it passes on CI every single time", 48),
        "Fix the flaky login test in auth so that it…"
    );
    assert_eq!(title_from_prompt("  short one\nsecond line", 48), "short one");
    assert_eq!(
        format!("{} {}", session_title(&v(r#"{"name": "n", "title": null}"#)), session_title(&v(r#"{"name": "n", "title": "T"}"#))),
        "n T"
    );
}

fn show(ss: &[Value], order: Option<&Value>) -> String {
    project_groups(ss.iter(), order)
        .into_iter()
        .map(|(p, g)| format!("{p} {}", g.iter().map(|s| s.get_str("name").unwrap()).collect::<Vec<_>>().join(",")))
        .collect::<Vec<_>>()
        .join(" | ")
}

#[test]
fn the_sidebar_groups_sessions_by_project_newest_started_first_archived_ones_left_out_a_turn_moves_nothing() {
    let now = 1_000_000i64;
    let mut ss = vec![
        pulsar_gui::json::json!({"name": "b", "project": "/p/two", "state": "running", "started": now - 100, "last_active": now - 5}),
        pulsar_gui::json::json!({"name": "a", "project": "/p/one", "state": "ended", "last_active": now - 50}),
        pulsar_gui::json::json!({"name": "c", "project": "/p/one", "state": "waiting", "started": now - 300, "last_active": now - 2}),
        pulsar_gui::json::json!({"name": "d", "worktree_of": "/p/two", "dir": "/p/two/.worktrees/d", "state": "ended", "last_active": now - 9}),
        pulsar_gui::json::json!({"name": "e", "project": "/p/three", "state": "ended", "archived": now - 10, "last_active": now}),
    ];
    assert_eq!(show(&ss, None), "/p/two d,b | /p/one a,c");
    // turns end and start, activity ticks: the same order
    let before = show(&ss, None);
    ss[0].set("state", Value::from("waiting"));
    ss[0].set("last_active", Value::from(now + 50));
    ss[2].set("state", Value::from("running"));
    ss[2].set("last_active", Value::from(now + 60));
    assert_eq!(show(&ss, None), before);
    // a session started again goes to the top of its project, and takes its project up
    ss[2].set("started", Value::from(now + 70));
    assert_eq!(show(&ss, None), "/p/one c,a | /p/two d,b");
    let ps = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        format!("{} {}", project_label("/a/x/app", &ps(&["/a/x/app", "/b/y/app"])), project_label("/a/x/web", &ps(&["/a/x/web"]))),
        "app (x) web"
    );
}

#[test]
fn a_session_lights_up_when_it_stops_or_waits_while_another_one_is_on_screen() {
    let before = dict(r#"{"a": {"state": "running"}, "b": {"state": "running"}, "c": {"state": "waiting"}, "d": {"state": "running"}, "g": {"state": "waiting"}}"#);
    let after = dict(r#"{"a": {"state": "waiting"}, "b": {"state": "running"}, "c": {"state": "waiting"}, "d": {"state": "ended"}, "e": {"state": "waiting"}, "g": {"state": "running"}}"#);
    let s = |x: BTreeSet<String>| x.into_iter().collect::<Vec<_>>();
    assert_eq!(s(newly_unseen(&before, &after, None)), ["a", "d"]);
    assert_eq!(s(newly_unseen(&before, &after, Some("a"))), ["d"]);
}

#[test]
fn a_comment_on_a_diff_line_names_the_file_and_the_line_on_its_side_for_the_agents_own_prompt() {
    let d = [
        "diff --git a/x.py b/x.py", "index 1..2 100644", "--- a/x.py", "+++ b/x.py", "@@ -3,4 +5,5 @@ def f():", " a", "-b", "+c", "+d", " e",
        "diff --git a/n.txt b/n.txt", "new file mode 100644", "--- /dev/null", "+++ b/n.txt", "@@ -0,0 +1,2 @@", "+one", "+two",
    ]
    .join("\n")
        + "\n";
    let got: Vec<Option<(String, i64)>> = (0..17).map(|i| diff_line_ref(&d, i)).collect();
    let x = |p: &str, n: i64| Some((p.to_string(), n));
    assert_eq!(
        got,
        vec![None, None, None, None, x("x.py", 5), x("x.py", 5), x("x.py", 4), x("x.py", 6), x("x.py", 7), x("x.py", 8), None, None, None, None,
             x("n.txt", 1), x("n.txt", 1), x("n.txt", 2)]
    );
    let d2 = "--- /dev/null\n+++ b/z.txt\n@@ -0,0 +1 @@\n+z\n";
    assert_eq!((diff_line_ref(&d, 99), diff_line_ref(d2, 3)), (None, x("z.txt", 1)));
    assert_eq!(comment_line("x.py", 4, "  why\n not  this? "), "x.py:4: why not this? ");
}

#[test]
fn an_archived_session_says_when_it_will_be_deleted() {
    let now = 10 * 86400;
    let got: Vec<String> =
        [now, now - 86400, now - 5 * 86400 - 10, now - 6 * 86400, now - 7 * 86400, now - 30 * 86400].iter().map(|a| deleted_in(&Value::from(*a), now, 7)).collect();
    assert_eq!(got, ["deleted in 7 days", "deleted in 6 days", "deleted in 2 days", "deleted tomorrow", "deleted today", "deleted today"]);
    // kept for good: nothing to say
    assert_eq!(deleted_in(&Value::from(0), 10 * 86400, 0), "");
}

#[test]
fn meters_claudes_context_against_its_models_window_a_whole_million_reads_1m() {
    let w: Vec<Option<i64>> = ["claude-opus-5-5", "claude-fable-5-2", "claude-sonnet-4-6", "claude-sonnet-4-6[1m]", "gpt-5"].iter().map(|m| context_window(Some(m))).collect();
    assert_eq!(w, [Some(1000000), Some(1000000), Some(200000), Some(1000000), None]);
    let m = session_meter(&v(r#"{"agent": "claude", "usage": {"context": 142310, "model": "claude-opus-5-5"}}"#)).unwrap();
    assert_eq!(m.get("context"), Some(&Value::from(142310)));
    assert_eq!(m.get("window"), Some(&Value::from(1000000)));
    assert_eq!((m.get("percent").unwrap().as_f64().unwrap() * 10.0).round() / 10.0, 14.2);
    assert_eq!(session_meter(&v(r#"{"agent": "claude", "usage": null}"#)), None);
    assert_eq!(session_meter(&v(r#"{"agent": "claude", "usage": {"context": 0}}"#)), None);
}

// (meters: Antigravity's conversation database ... and opencode's are in
// env.rs: they set HOME)

#[test]
fn a_sessions_icon_comes_from_its_name_alone_and_only_from_the_reviewed_list_of_shapes() {
    let a = session_icon("fix-the-flaky-login");
    assert!(a == session_icon("fix-the-flaky-login") && a != session_icon("gui"));
    let pairs = icon_pairs();
    let mut seen = HashSet::new();
    for k in 0..4000 {
        let (o, i, t, h1, h2) = session_icon(&format!("s{k}"));
        assert!(pairs.contains(&(o, i)), "{o} {i}");
        assert!(t < icon_turns(i), "{i} {t}");
        let d = (h2 as i64 - h1 as i64).rem_euclid(360);
        assert!(h1 < 360 && (60..=150).contains(&d), "{h1} {h2}");
        seen.insert((o, i));
    }
    assert_eq!((seen.len() == pairs.len(), pairs.len()), (true, 22));
    let mut o = ICON_OUTLINES.to_vec();
    o.sort();
    let mut i = ICON_INSIDES.to_vec();
    i.sort();
    // the reviewed list: no triangle or octagon, nothing long and round-ended, no pair of dots
    assert_eq!((o, i), (vec!["circle", "diamond", "hexagon", "squircle"], vec!["dot", "grid", "half", "orbit", "quarter", "ring"]));
    let circles: Vec<(&str, &str)> = pairs.iter().filter(|p| p.0 == "circle").cloned().collect();
    assert_eq!(circles, [("circle", "half"), ("circle", "quarter"), ("circle", "orbit"), ("circle", "grid")]);
    // pinned: the same name keeps its icon across versions
    assert_eq!(session_icon("gui"), ("hexagon", "orbit", 7, 108, 184));
}

#[test]
fn disk_sizes_read_as_files_says_them_amber_when_tight_red_when_suspend_wont_fit() {
    let sizes: Vec<String> = ["0", "999", "1536", "43459411968", "85094682624", "1200000000000", "null"].iter().map(|b| human_bytes(Some(&v(b)))).collect();
    assert_eq!(sizes, ["0 B", "999 B", "1.5 KB", "43 GB", "85 GB", "1.2 TB", "0 B"]);
    let need = Some(17_094_934_528.0);
    let got = [
        disk_level(Some(85e9), need),
        disk_level(Some(30e9), need),
        disk_level(Some(17e9), need),
        disk_level(Some(4e9), None),
        disk_level(Some(19e9), None),
        disk_level(Some(21e9), None),
        disk_level(None, need),
    ];
    assert_eq!(got, ["ok", "low", "critical", "critical", "low", "ok", "ok"]);
}

fn names(ss: &Dict) -> Vec<&str> {
    ss.keys().map(String::as_str).collect()
}

#[test]
fn other_machines_sessions_join_the_list_renamed_name_at_machine_their_commands_go_through_pulsar_machine_exec_there() {
    let local = vec![v(r#"{"name": "fix", "dir": "/p"}"#)];
    let remote = v(r#"{"machines": [{"name": "mag", "ok": true}], "sessions": [{"name": "fix", "machine": "mag", "dir": "/p", "title": null}, {"name": "x"}]}"#);
    let m = merge_machine_sessions(&local, Some(&remote), None, None);
    let got: Vec<(String, String, String)> =
        m.iter().map(|s| (s.get_str("name").unwrap_or_default().to_string(), s.get_str("real_name").unwrap_or_default().to_string(), s.get_str("machine").unwrap_or_default().to_string())).collect();
    let t = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    assert_eq!(got, [t("fix", "", ""), t("fix@mag", "fix", "mag")]);
    let mut ss = Dict::new();
    for s in &m {
        ss.set(s.get_str("name").unwrap_or_default(), s.clone());
    }
    let a = |ss: &Dict, args: &[&str]| agent_argv(ss, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>())[1..].join(" ");
    assert_eq!(a(&ss, &["attach", "fix@mag"]), "machine --no-connect exec mag -- agent attach fix");
    assert_eq!(a(&ss, &["sessions", "--title", "fix@mag", "t"]), "machine --no-connect exec mag -- agent sessions --title fix t");
    assert_eq!(a(&ss, &["attach", "fix"]), "agent attach fix");
    assert_eq!(session_title(ss.get("fix@mag").unwrap()), "fix");
    assert_eq!(merge_machine_sessions(&local, None, None, None), local);
    // a session here named like a subcommand: the subcommand is never taken for it
    ss.set("diff", v(r#"{"name": "diff"}"#));
    assert_eq!(a(&ss, &["diff", "fix@mag", "--files"]), "machine --no-connect exec mag -- agent diff fix --files");
    assert_eq!(names(&ss), ["fix", "fix@mag", "diff"]);
}

#[test]
fn a_project_on_another_machine_is_its_own_group_headed_with_the_machines_name() {
    let a = v(r#"{"project": "/home/n/rl", "machine": "mag"}"#);
    let b = v(r#"{"project": "/home/n/rl"}"#);
    assert_eq!(session_project(&a), "mag:/home/n/rl");
    assert_eq!(session_project(&b), "/home/n/rl");
    assert_eq!(split_project("mag:/home/n/rl"), (Some("mag"), "/home/n/rl"));
    assert_eq!(split_project("/x"), (None, "/x"));
    assert_eq!(split_project("/srv/a:b"), (None, "/srv/a:b"));
    let ps: Vec<String> = ["mag:/home/n/rl", "/home/n/rl", "box:/srv/a/app", "box:/srv/b/app"].iter().map(|s| s.to_string()).collect();
    let labels: Vec<String> = ps.iter().map(|p| project_label(p, &ps)).collect();
    assert_eq!(labels, ["rl · mag", "rl", "app (a) · box", "app (b) · box"]);
    let groups: Vec<String> = project_groups([&a, &b], None).into_iter().map(|(p, _)| p).collect();
    assert!(groups == ["/home/n/rl", "mag:/home/n/rl"] || groups == ["mag:/home/n/rl", "/home/n/rl"], "{groups:?}");
}

#[test]
fn a_machine_that_didnt_answer_says_why_no_connection_or_the_key() {
    let seen = v(r#"{"t": {"at": 50, "sessions": [{"name": "s"}]}}"#);
    let mut out = vec![];
    for why in ["\"closed\"", "\"refused\"", "\"unreachable\"", "null"] {
        let remote = v(&format!(r#"{{"machines": [{{"name": "t", "ok": false, "why": {why}}}], "sessions": []}}"#));
        let s = merge_machine_sessions(&[], Some(&remote), Some(&seen), Some(&["t".to_string()]))[0].clone();
        out.push(format!("{}: {}", s.get_str("offline").unwrap_or_default().to_string(), session_status(&s, 60, false)));
    }
    assert_eq!(out[0], "closed: Not connected to t");
    assert_eq!(out[1], "refused: t didn't get your SSH key");
    assert!(out[2].starts_with("unreachable: t isn't answering"));
    assert!(out[3].starts_with("unreachable: t isn't answering"));
}

#[test]
fn a_machine_answering_again_isnt_news_no_unseen_dot_for_what_its_sessions_were_doing_meanwhile() {
    let before = dict(r#"{"a@m": {"state": "offline"}, "b": {"state": "running"}}"#);
    let after = dict(r#"{"a@m": {"state": "waiting"}, "b": {"state": "waiting"}}"#);
    assert_eq!(newly_unseen(&before, &after, None).into_iter().collect::<Vec<_>>(), ["b"]);
}

#[test]
fn agent_argv_the_first_session_named_decides_where_a_command_runs_a_title_after_it_cant_move_it() {
    let ss = dict(r#"{"here": {"name": "here"}, "bar@m": {"name": "bar@m", "machine": "m", "real_name": "bar"}}"#);
    let a = |args: &[&str]| agent_argv(&ss, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>())[1..].to_vec();
    assert_eq!(a(&["sessions", "--title", "here", "bar@m"]), ["agent", "sessions", "--title", "here", "bar@m"]);
    assert_eq!(a(&["sessions", "--title", "bar@m", "here"]), ["machine", "--no-connect", "exec", "m", "--", "agent", "sessions", "--title", "bar", "here"]);
    assert_eq!(a(&["diff", "nobody"]), ["agent", "diff", "nobody"]);
}

#[test]
fn ports_the_servers_working_in_a_folder_by_their_sockets_port_not_the_agents_own_not_elsewhere_not_a_worktrees_in_the_projects() {
    use std::os::unix::fs::symlink;
    let t = std::env::temp_dir().join(format!("pulsar-gui-ports.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    let p = t.join("proc");
    std::fs::create_dir_all(p.join("net")).unwrap();
    // listening (0A) on 5173 (v4) and 4321 (v6), a connection (01) on 9999
    let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:1435 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 111 1\n\
   1: 0100007F:270F 0100007F:9999 01 00000000:00000000 00:00000000 00000000  1000        0 333 1\n\
   2: 0100007F:A7B3 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 444 1\n\
   3: 0100007F:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 555 1\n\
   4: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 666 1\n";
    std::fs::write(p.join("net/tcp"), tcp).unwrap();
    let tcp6 = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 00000000000000000000000001000000:10E1 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 222 1\n";
    std::fs::write(p.join("net/tcp6"), tcp6).unwrap();
    let f = t.join("proj");
    for d in [f.join("web"), f.join(".worktrees/fix"), t.join("elsewhere"), t.join("proj-two")] {
        std::fs::create_dir_all(d).unwrap();
    }
    // proc <pid> <comm> <cwd> <socket inode>...
    let proc_ = |pid: &str, comm: &str, cwd: &std::path::Path, socks: &[&str]| {
        let d = p.join(pid);
        std::fs::create_dir_all(d.join("fd")).unwrap();
        std::fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
        symlink(cwd, d.join("cwd")).unwrap();
        for (i, n) in socks.iter().enumerate() {
            symlink(format!("socket:[{n}]"), d.join("fd").join((i + 3).to_string())).unwrap();
        }
        symlink("/dev/null", d.join("fd/0")).unwrap();
    };
    proc_("10", "node", &f.join("web"), &["111", "333"]); // a dev server below the folder, and a connection
    proc_("11", "MainThread", &f, &["222"]); // another, in the folder itself, on v6
    proc_("12", "agy", &f, &["444"]); // the agent's own port
    proc_("13", "python3", &f.join(".worktrees/fix"), &["555"]); // a worktree session's server
    proc_("14", "node", &t.join("elsewhere"), &["555"]);
    proc_("15", "node", &t.join("proj-two"), &["666"]); // a folder whose name only starts the same
    let (ps, fs) = (p.to_str().unwrap(), f.to_str().unwrap());
    assert_eq!(folder_ports(fs, &[format!("{fs}/.worktrees")], ps), [(4321, 11, "MainThread".to_string()), (5173, 10, "node".to_string())]);
    assert_eq!(folder_ports(fs, &[], ps).iter().map(|x| x.0).collect::<Vec<_>>(), [80, 4321, 5173]);
    assert_eq!(folder_ports(&format!("{fs}/.worktrees/fix"), &[], ps).iter().map(|x| x.0).collect::<Vec<_>>(), [80]);
    assert_eq!(folder_ports(&format!("{fs}-other"), &[], ps), []);
    assert_eq!(folder_ports("", &[], ps), []);
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn the_sidebars_order_groups_and_sessions_where_you_put_them_new_ones_on_top_a_session_stays_in_its_own_group() {
    let now = 1000i64;
    let mut ss = vec![
        pulsar_gui::json::json!({"name": "a1", "project": "/a", "started": now - 1}),
        pulsar_gui::json::json!({"name": "a2", "project": "/a", "started": now - 2}),
        pulsar_gui::json::json!({"name": "a3", "project": "/a", "started": now - 3}),
        pulsar_gui::json::json!({"name": "b1", "project": "/b", "started": now - 10}),
        pulsar_gui::json::json!({"name": "c1", "project": "/c", "started": now - 20}),
    ];
    assert_eq!(show(&ss, None), "/a a1,a2,a3 | /b b1 | /c c1");
    let order = v(r#"{"projects": ["/c", "/a", "/gone"], "sessions": {"/a": ["a3", "a1", "a2"]}}"#);
    assert_eq!(show(&ss, Some(&order)), "/b b1 | /c c1 | /a a3,a1,a2");
    // a new session and a new project, not in the order yet: on top
    ss.push(pulsar_gui::json::json!({"name": "a4", "project": "/a", "started": now}));
    ss.push(pulsar_gui::json::json!({"name": "d1", "project": "/d", "started": now}));
    assert_eq!(show(&ss, Some(&order)), "/d d1 | /b b1 | /c c1 | /a a4,a3,a1,a2");
    assert_eq!(show(&ss, Some(&v(r#"{"projects": "junk", "sessions": ["junk"]}"#))), show(&ss, None));
    let k = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let xyz = k(&["x", "y", "z"]);
    assert_eq!(moved(&xyz, "z", Some(-1), None, None), k(&["x", "z", "y"]));
    assert_eq!(moved(&xyz, "x", Some(-1), None, None), k(&["x", "y", "z"]));
    assert_eq!(moved(&xyz, "x", Some(9), None, None), k(&["y", "z", "x"]));
    assert_eq!(moved(&xyz, "z", None, Some("x"), None), k(&["z", "x", "y"]));
    assert_eq!(moved(&xyz, "x", None, None, Some("z")), k(&["y", "z", "x"]));
    assert_eq!(moved(&k(&["x", "y"]), "q", Some(1), None, None), k(&["x", "y"]));
}

/// The pure half of the drag test: the order a drop makes, read off the list.
#[test]
fn a_dragged_row_leaves_the_list_and_a_placeholder_its_size_holds_its_place_the_drop_puts_it_where_the_placeholder_is() {
    use RowDesc::*;
    let s = |n: &str, p: &str| Session(n.into(), p.into());
    let r = vec![Project("/a".into()), s("a1", "/a"), Gap, s("a2", "/a"), s("a3", "/a"), Project("/b".into()), s("b1", "/b")];
    assert_eq!(order_from_rows(&r, "session", "a3"), ["a1", "a3", "a2"]);
    assert_eq!(order_from_rows(&r, "session", "a1"), ["a1", "a2", "a3"]);
    let g = vec![Gap, Project("/a".into()), s("a1", "/a"), Project("/b".into()), s("b1", "/b"), Project("/c".into())];
    assert_eq!(order_from_rows(&g, "project", "/b"), ["/b", "/a", "/c"]);
}

#[test]
fn a_meter_never_opens_what_an_agent_could_leave_in_its_home_instead_of_a_file_a_fifo_transcript_or_database_is_skipped_a_query_that_runs_on_is_stopped() {
    let t = std::env::temp_dir().join(format!("pulsar-gui-fifo.{}", std::process::id()));
    std::fs::create_dir_all(&t).unwrap();
    let fifo = t.join("fifo.jsonl");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let me = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs");
    assert_eq!((regular(&fifo), regular(&me)), (false, true));
    // and opening it refuses at once, rather than hang
    assert!(safe_fs::open_regular(&fifo).is_err());
    assert!(safe_fs::open_regular(&me).is_ok());
    // nor a link, even to a plain file
    let link = t.join("link.jsonl");
    std::os::unix::fs::symlink(&me, &link).unwrap();
    assert!(!regular(&link));
    assert!(safe_fs::open_regular(&link).is_err());
    // a FIFO database is refused before SQLite opens it (and its -wal or -shm)
    let fdb = t.join("fifo.db");
    let c = std::ffi::CString::new(fdb.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert!(sqlite_ro(&fdb).is_err(), "opened");
    let wdb = t.join("w.db");
    rusqlite::Connection::open(&wdb).unwrap().execute_batch("create table x (a)").unwrap();
    let c = std::ffi::CString::new(t.join("w.db-wal").to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert!(sqlite_ro(&wdb).is_err(), "opened beside a FIFO -wal");
    // a query that runs on is stopped, in about a second
    let db = t.join("loop.db");
    let w = rusqlite::Connection::open(&db).unwrap();
    w.execute_batch("create view gen_metadata as with recursive r(n) as (select 1 union all select n + 1 from r) select n as data, n as idx from r").unwrap();
    drop(w);
    let t0 = std::time::Instant::now();
    let c = sqlite_ro(&db).unwrap();
    let r = c.query_row("select data from gen_metadata order by idx desc limit 1", [], |r| r.get::<_, i64>(0));
    let e = r.expect_err("finished");
    assert!(matches!(e, rusqlite::Error::SqliteFailure(ref f, _) if f.code == rusqlite::ErrorCode::OperationInterrupted), "{e}");
    assert!(t0.elapsed() < std::time::Duration::from_secs(5));
    // and read-only: a write is refused
    assert!(c.execute_batch("create table y (a)").is_err());
    let _ = std::fs::remove_dir_all(&t);
}
