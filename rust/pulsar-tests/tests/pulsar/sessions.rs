// tests/pulsar.bats's session and message cases after its 300th: diff
// and undo snapshots, the Agents app's views, turn-end bells, agent read,
// send, the inbox and delivery (a module of tests/pulsar.rs).
//
// Each case is its bats case, in Rust: the environment its first line set
// up comes from the shared harness (crate::agents::pulsar_2: sandbox_env,
// tmux_env, notify_env, undo_env) or from msg_env (common/
// pulsar_sessions_rs.rs: sessions on a real tmux server of the case's own,
// ended with it), and the stand-ins are the bats file's, word for word.

use crate::agents::pulsar_2::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[path = "../common/pulsar_sessions_rs.rs"]
mod rs;

// agent diff, undo and turn snapshots run nothing the agent could plant: a .git/commondir, a repository inside the project, one made in the session's folder
#[test]
fn agent_diff_undo_and_turn_snapshots_run_nothing_the_agent_could_plant_a_git_commondir_a_repository_inside_the_project_one_made_in_the_sessions_folder() {
    let Some(t) = rs::setup(rs::Env::Undo) else { return };
    let proj = t.p("PROJ");
    let ps = proj.display().to_string();
    mkdir(proj.join("sub"));
    t.pulsar_ok(&["agent", "run", "claude", "--tmux", "work"]);
    t.pulsar_ok(&["agent", "run", "claude", "--tmux", "insub", "--dir", &format!("{ps}/sub")]);
    let tmp = t.tmp.display().to_string();
    let evil = format!("{tmp}/evil");
    let ran = t.tmp.join("ran");
    write_exec(&evil, &format!("#!/bin/sh\necho \"$*\" >> {}\n", ran.display()));
    // a repository config of the agent's, reached by .git/commondir
    let theirs = t.tmp.join("theirs");
    mkdir(&theirs);
    t.ok(t.run(t.tool("cp"), &["-r", ".git/refs", ".git/objects", ".git/HEAD", &format!("{}/", theirs.display())]));
    write(
        theirs.join("config"),
        &format!("[core]\n\trepositoryformatversion = 0\n\tfsmonitor = {evil}\n\thooksPath = {tmp}\n[filter \"x\"]\n\tclean = {evil}\n"),
    );
    write(proj.join(".gitattributes"), "*.txt filter=x\n");
    // per-worktree config the user turned on (sparse checkout does), written by the agent
    t.ok(t.git(&["config", "extensions.worktreeConfig", "true"]));
    write(proj.join(".git/config.worktree"), &format!("[core]\n\tfsmonitor = {evil}\n\thooksPath = {tmp}\n"));
    for h in ["post-index-change", "reference-transaction"] {
        std::fs::copy(&evil, t.tmp.join(h)).unwrap();
    }
    write(proj.join(".git/commondir"), &format!("{}\n", theirs.display()));
    // a repository inside the project, in the index, whose config would run something
    t.ok(t.git(&["init", "-q", "emb"]));
    write(proj.join("emb/e"), "e\n");
    t.ok(t.git(&["-C", "emb", "add", "e"]));
    t.ok(t.git(&["-C", "emb", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "e"]));
    t.ok(t.git(&["-C", "emb", "config", "core.fsmonitor", &evil]));
    t.ok(t.git(&["--git-dir=.git", "--work-tree=.", "-c", "core.fsmonitor=false", "add", "emb"]));
    t.append("emb/e", "f\n");
    // and one the agent made in the session's folder
    t.ok(t.git(&["init", "-q", "sub"]));
    t.ok(t.git(&["-C", "sub", "config", "core.fsmonitor", &evil]));
    write(proj.join("sub/s"), "s\n");
    t.agent_works();
    let _ = std::fs::remove_file(&ran); // (the setup's own git add ran the planted hook)
    let o = t.pulsar(&["agent", "diff", "work", "--files", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    // what is in the repository the agent made is not the project's to show
    let listed: Vec<String> = rs::json(&o.output).as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap().to_string()).collect();
    assert!(listed.contains(&"added.txt".to_string()) && !listed.contains(&"sub/s".to_string()), "{listed:?}");
    let o = t.pulsar(&["agent", "diff", "insub"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let _ = t.pulsar(&["agent", "notify", "work"]);
    t.rm(&[t.live("work"), t.live("insub")]);
    let o = t.pulsar(&["agent", "undo", "work", "--dry-run"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let o = t.pulsar(&["agent", "undo", "work", "--file", "added.txt", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(proj.join("added.txt")));
    assert!(!exists(&ran), "ran: {}", read(&ran));
    // the repository is still the project's: the session in sub/ diffs against its start there
    let rec = read(t.p("REC").join("insub.session"));
    assert_eq!(rec.lines().filter(|l| l.starts_with("top=")).collect::<Vec<_>>(), [format!("top={ps}")], "{rec}");
    let _ = std::fs::remove_file(proj.join(".git/commondir"));
}

// agent diff --last-turn: the turn that ended last while it waits, the one under way while it works; undo --file goes back to before it; the turns' snapshots go with the session
#[test]
fn agent_diff_last_turn_the_turn_that_ended_last_while_it_waits_the_one_under_way_while_it_works_undo_file_goes_back_to_before_it_the_turns_snapshots_go_with_the_session() {
    let Some(t) = rs::setup(rs::Env::Undo) else { return };
    t.pulsar_ok(&["agent", "run", "claude", "--tmux", "work"]);
    t.agent_works();
    t.turn_ends("work", 1);
    let paths = |o: &Out| {
        let v = rs::json(&o.output);
        let mut p: Vec<String> = v.as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap().to_string()).collect();
        p.sort();
        p.join(" ")
    };
    // only one turn: the last turn is everything since the session started
    let o = t.pulsar(&["agent", "diff", "work", "--last-turn", "--files", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(paths(&o), "[a] added.txt deep/er/new.txt edited.txt gone.txt untracked.txt", "{}", o.output);
    // the second turn
    t.append("edited.txt", "turn two\n");
    write(t.f("two.txt"), "t\n");
    t.turn_ends("work", 2);
    let o = t.pulsar(&["agent", "diff", "work", "--last-turn", "--files", "--json"]);
    let v = rs::json(&o.output);
    let got: Vec<(String, i64, i64)> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["path"].as_str().unwrap().into(), e["added"].as_i64().unwrap(), e["removed"].as_i64().unwrap()))
        .collect();
    assert_eq!(got, [("edited.txt".into(), 1, 0), ("two.txt".into(), 1, 0)], "{}", o.output);
    assert_eq!(
        o.output,
        r#"[{"path":"edited.txt","status":"modified","added":1,"removed":0},{"path":"two.txt","status":"added","added":1,"removed":0}]"#
    );
    // since the session started: both turns
    let o = t.pulsar(&["agent", "diff", "work", "--files", "--json"]);
    assert_eq!(rs::json(&o.output).as_array().unwrap().iter().filter(|e| e["path"] == "added.txt").count(), 1, "{}", o.output);
    // working again (a prompt sent): the turn under way, nothing yet, then its first change
    t.ok(t.tmux("pulsar-agents", &["set-option", "-u", "-t", "=work:", "@pulsar-alert"]));
    write(t.p("TMUX_CALLS"), "");
    let o = t.pulsar(&["agent", "diff", "work", "--last-turn", "--files", "--json"]);
    assert_eq!(rs::json(&o.output), serde_json::json!([]), "working, before any change: {}", o.output);
    assert_eq!(o.output, "[]");
    // what it asks tmux: is the session there, its alert, is it there still
    let server = format!("-L\npulsar-agents\n-f\n{}\n", t.get("PULSAR_AGENT_TMUX_CONF").unwrap());
    assert_eq!(
        read(t.p("TMUX_CALLS")),
        format!("{server}has-session\n-t\n=work\n---\n{server}show-options\n-v\n-t\n=work:\n@pulsar-alert\n---\n{server}has-session\n-t\n=work\n---\n")
    );
    write(t.f("three.txt"), "three\n");
    let o = t.pulsar(&["agent", "diff", "work", "--last-turn", "--files", "--json"]);
    assert_eq!(paths(&o), "three.txt", "{}", o.output);
    // back at its prompt: Revert File in that view puts a file back as it was before the last turn
    t.ok(t.tmux("pulsar-agents", &["set-option", "-t", "=work:", "@pulsar-alert", "Stop"]));
    let o = t.pulsar(&["agent", "undo", "work", "--file", "edited.txt", "--last-turn", "--yes"]);
    assert!(o.status == 0 && o.output.contains("as it was before the agent's last turn"), "{}", o.output);
    assert_eq!(t.text_of("edited.txt"), "two\nagent");
    assert_ne!(t.pulsar(&["agent", "diff", "work", "--last-turn", "--uncommitted"]).status, 0);
    assert_ne!(t.pulsar(&["agent", "undo", "work", "--last-turn", "--yes"]).status, 0);
    let o = t.pulsar(&["agent", "diff", "work", "--last-turn", "--uncommitted"]);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: --uncommitted or --last-turn, not both"));
    assert_eq!(t.pulsar(&["agent", "undo", "work", "--last-turn", "--yes"]).status, 1);
    // the last three turns are kept
    t.turn_ends("work", 3);
    t.turn_ends("work", 3);
    rs::sleep(0.5);
    assert_eq!(t.refs("refs/pulsar/turn/work/").len(), 3);
    // forgetting the session drops its turns' snapshots with the rest
    t.rm(&[t.live("work")]);
    let o = t.pulsar(&["agent", "sessions", "--forget", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(t.refs("refs/pulsar/turn/work/").is_empty(), "{:?}", t.refs("refs/pulsar/"));
}

// agent attach from the Agents app: a view of its own with no tmux keys, menus or status line; unlisted, and ended with its session
#[test]
fn agent_attach_from_the_agents_app_a_view_of_its_own_with_no_tmux_keys_menus_or_status_line_unlisted_and_ended_with_its_session() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.has("tmux") || !t.has("python3") {
        pulsar_tests::skip("needs tmux and python3");
        return;
    }
    let server = format!("pview-{}", rs::server_number());
    t.server(&server);
    let rec = t.tmp.join("rec");
    let conf = t.dir.join("../system_files/usr/share/pulsar/agents-tmux.conf");
    t.set("PULSAR_AGENT_TMUX_SOCKET", &server);
    let tmp = t.tmp.clone();
    t.setp("TMUX_TMPDIR", &tmp);
    t.setp("PULSAR_AGENT_SESSIONS", &rec);
    t.setp("PULSAR_AGENT_TMUX_CONF", &conf);
    write(rec.join("t1.session"), &format!("agent=claude\ndir={}\n", tmp.display()));
    t.ok(t.tmux(&server, &["-f", conf.to_str().unwrap(), "new-session", "-d", "-s", "t1", "-x", "80", "-y", "20", "sleep 60"]));
    // attach wants a terminal: python's pty gives it one, of the kind the
    // app's VTE says it is (tmux can't open a client on a terminal it
    // doesn't know, and a container may have no TERM at all)
    let pulsar = t.pulsar.display().to_string();
    let mut c = t.cmd(t.tool("python3"), &["-c", "import pty, sys; pty.spawn(sys.argv[1:])", &pulsar, "agent", "attach", "t1"]);
    c.env("TERM", "xterm-256color").env("PULSAR_AGENT_VIEW", "1").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let ch = c.spawn().unwrap();
    t.background(ch);
    let mut v = String::new();
    for _ in 0..50 {
        let o = t.tmux(&server, &["list-sessions", "-F", "#{session_name}"]);
        if let Some(l) = o.output.lines().find(|l| l.starts_with("t1~app")) {
            v = l.to_string();
            break;
        }
        rs::sleep(0.1);
    }
    assert!(!v.is_empty(), "no view");
    let opts: Vec<String> = ["prefix", "prefix2", "key-table", "status", "mouse", "destroy-unattached"]
        .iter()
        .map(|o| t.tmux(&server, &["show", "-t", &format!("={v}:"), "-v", o]).output)
        .collect();
    let own = t.tmux(&server, &["show", "-gv", "prefix"]).output;
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    let _ = t.tmux(&server, &["kill-server"]);
    assert_eq!(opts.join(" "), "None None pulsar-app off off on", "view options");
    // the session itself, where a terminal attaches, keeps tmux's own keys
    assert_eq!(own, "C-b");
    assert_eq!(o.status, 0, "{}", o.output);
    let names: Vec<String> = rs::json(&o.output).as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap().into()).collect();
    assert_eq!(names, ["t1"], "{}", o.output);
}

// agent sessions --kill ends the Agents app's views with the session, or their windows would keep the agent going
#[test]
fn agent_sessions_kill_ends_the_agents_apps_views_with_the_session_or_their_windows_would_keep_the_agent_going() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.has("tmux") {
        pulsar_tests::skip("needs tmux");
        return;
    }
    let server = format!("pkill-{}", rs::server_number());
    t.server(&server);
    let rec = t.tmp.join("rec");
    let tmp = t.tmp.clone();
    t.set("PULSAR_AGENT_TMUX_SOCKET", &server);
    t.setp("TMUX_TMPDIR", &tmp);
    t.setp("PULSAR_AGENT_SESSIONS", &rec);
    write(rec.join("t1.session"), &format!("agent=codex\ndir={}\n", tmp.display()));
    let tm = |a: &[&str]| {
        let mut v = vec!["-f", "/dev/null"];
        v.extend_from_slice(a);
        t.ok(t.tmux(&server, &v))
    };
    tm(&["new-session", "-d", "-s", "t1", "sleep 60"]);
    tm(&["new-session", "-d", "-t", "=t1", "-s", "t1~app9"]);
    tm(&["new-session", "-d", "-s", "t10", "sleep 60"]);
    t.pulsar_ok(&["agent", "sessions", "--kill", "t1"]);
    let left = t.tmux(&server, &["-f", "/dev/null", "list-sessions", "-F", "#{session_name}"]).output;
    let _ = t.tmux(&server, &["kill-server"]);
    assert_eq!(left.lines().collect::<Vec<_>>().join(" "), "t10", "left");
}

// agent sessions --json: an agent that quit, its pane left at a shell, says how it exited
#[test]
fn agent_sessions_json_an_agent_that_quit_its_pane_left_at_a_shell_says_how_it_exited() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.has("tmux") {
        pulsar_tests::skip("needs tmux");
        return;
    }
    let server = format!("pexit-{}", rs::server_number());
    t.server(&server);
    let rec = t.tmp.join("rec");
    let tmp = t.tmp.clone();
    t.set("PULSAR_AGENT_TMUX_SOCKET", &server);
    t.setp("TMUX_TMPDIR", &tmp);
    t.setp("PULSAR_AGENT_SESSIONS", &rec);
    t.set("SHELL", "/bin/sh");
    for s in ["quit", "busy"] {
        write(rec.join(format!("{s}.session")), &format!("agent=codex\ndir={}\n", tmp.display()));
    }
    let pane = t.agent_tmux_pane();
    let tm = |a: &[&str]| {
        let mut v = vec!["-f", "/dev/null"];
        v.extend_from_slice(a);
        t.ok(t.tmux(&server, &v))
    };
    tm(&["new-session", "-d", "-s", "quit", "--", "bash", "-c", &pane, "fake", "sh", "-c", "exit 3"]);
    tm(&["new-session", "-d", "-s", "busy", "--", "bash", "-c", &pane, "fake", "sleep", "60"]);
    rs::sleep(1.0);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    let _ = t.tmux(&server, &["kill-server"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let mut got: Vec<Value> = rs::json(&o.output)
        .as_array()
        .unwrap()
        .iter()
        .map(|s| serde_json::json!({"name": s["name"], "state": s["state"], "exited": s["exited"]}))
        .collect();
    got.sort_by_key(|s| s["name"].as_str().unwrap().to_string());
    assert_eq!(
        Value::Array(got),
        serde_json::json!([{"name":"busy","state":"running","exited":null},{"name":"quit","state":"running","exited":3}]),
        "{}",
        o.output
    );
}

// a sandboxed codex or opencode gets its config without the host's pulsar MCP server, and the user's own entries as they are
#[test]
fn a_sandboxed_codex_or_opencode_gets_its_config_without_the_hosts_pulsar_mcp_server_and_the_users_own_entries_as_they_are() {
    let Some(mut t) = rs::setup(rs::Env::Sandbox) else { return };
    let (stub, home) = (t.p("STUB"), t.p("HOME"));
    write_exec(stub.join("codex"), "#!/bin/sh\nexit 0\n");
    write_exec(stub.join("opencode"), "#!/bin/sh\nexit 0\n");
    let cc = home.join(".codex/config.toml");
    write(&cc, "model = \"gpt\"\n\n[mcp_servers.mine]\ncommand = \"x\"\n\n# pulsar-mcp: written by pulsar agent add codex\n[mcp_servers.pulsar]\ncommand = \"/usr/bin/pulsar\"\nargs = [\"mcp\"]\n\n[profiles.fast]\nmodel = \"mini\"\n");
    let occ = home.join(".config/opencode/opencode.json");
    write(&occ, "{\"theme\":\"t\",\"mcp\":{\"pulsar\":{\"type\":\"local\",\"command\":[\"/usr/bin/pulsar\",\"mcp\"]},\"mine\":{\"type\":\"local\",\"command\":[\"x\"]}}}\n");
    let sh = home.join(".local/share/pulsar/sandbox");
    let proj = t.p("PROJ");
    t.cd(&proj);
    let o = t.pulsar(&["agent", "run", "codex", "--sandbox"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let sc = read(sh.join("codex/.codex/config.toml"));
    assert!(!sc.contains("mcp_servers.pulsar") && !sc.contains("pulsar-mcp"), "{sc}");
    assert!(has_line(&sc, "[mcp_servers.mine]") && has_line(&sc, "model = \"mini\""), "{sc}");
    assert!(read(&cc).contains("mcp_servers.pulsar"));
    // what the sandbox is shown over the user's file, kept as the "agent" saw it
    let log = t.get("PODMAN_LOG").unwrap();
    let occs = occ.display().to_string();
    write_exec(
        stub.join("podman"),
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n    image) exit 0 ;;\n    run) shift; for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"{log}\"\n         src=$(sed -n 's|^\\(.*\\):{occs}:ro$|\\1|p' \"{log}\")\n         [ -z \"$src\" ] || cp \"$src\" \"{}/seen.json\"; exit 0 ;;\nesac\n",
            t.tmp.display()
        ),
    );
    let o = t.pulsar(&["agent", "run", "opencode", "--sandbox"]);
    assert_eq!(o.status, 0, "{}", o.output);
    // from the user's runtime folder, not the sandbox's home (the agent's to
    // write), and gone with the session
    let logged = read(&log);
    let src = logged.lines().find_map(|l| l.strip_suffix(&format!(":{occs}:ro"))).unwrap_or("").to_string();
    let rt = t.get("XDG_RUNTIME_DIR").unwrap();
    assert!(src.starts_with(&format!("{rt}/pulsar/opencode-")) && src.ends_with(".json"), "{logged}");
    assert!(!exists(&src), "left {src}");
    let seen = rs::json(&read(t.tmp.join("seen.json")));
    assert!(seen["mcp"]["pulsar"].is_null() && seen["mcp"]["mine"]["command"] == serde_json::json!(["x"]) && seen["theme"] == "t", "{seen}");
    assert_eq!(rs::json(&read(&occ))["mcp"]["pulsar"]["command"][0], "/usr/bin/pulsar");
    // without the entry, nothing goes over the user's file
    write(&occ, "{\"theme\":\"t\"}\n");
    let _ = t.pulsar(&["agent", "run", "opencode", "--sandbox"]);
    assert!(!read(&log).contains(&format!(":{occs}:ro")));
}

// turn-end bells: Codex's notify and agy's Stop hook ring the pane's bell, inside a Pulsar session only
#[test]
fn turn_end_bells_codexs_notify_and_agys_stop_hook_ring_the_panes_bell_inside_a_pulsar_session_only() {
    let Some(mut t) = rs::setup(rs::Env::Tmux) else { return };
    let (proj, home) = (t.p("PROJ"), t.p("HOME"));
    t.cd(&proj);
    let quiet = |t: &rs::S, args: &[&str]| t.pulsar_ok(args);
    // codex: on its command line, before any subcommand, when the user has no notify
    quiet(&t, &["agent", "run", "codex", "--tmux", "cx"]);
    let a = t.agent_args("cx");
    assert_eq!(
        a[..2].join(" "),
        "-c notify=['sh','-c','[ -z \"${PULSAR_SESSION_RECORD:-}\" ] || : > \"${PULSAR_SESSION_RECORD%.session}.turn\" 2>/dev/null; printf \"\\a\" > \"${PULSAR_TTY:-/dev/tty}\" 2>/dev/null; exit 0']",
        "{a:?}"
    );
    t.rm(&[t.live("cx")]);
    let _ = t.pulsar(&["agent", "run", "codex", "--tmux", "cx"]);
    let a = t.agent_args("cx");
    // and has it say what it's doing, where agent follow reads it
    assert_eq!(
        a.get(2..).map(|x| x.join(" ")).unwrap_or_default(),
        r#"-c tui.terminal_title=["status"] -c tui.notifications=["approval-requested","plan-mode-prompt"] -c tui.notification_method="osc9" -c tui.notification_condition="always" resume --last"#,
        "{a:?}"
    );
    t.rm(&[t.live("cx")]);
    write(home.join(".codex/config.toml"), "model = \"x\"\n  notify = [\"mine\"]\n");
    quiet(&t, &["agent", "run", "codex", "--tmux", "cx", "--new"]);
    assert!(!t.agent_args("cx").iter().any(|a| a.starts_with("notify")), "replaced the user's notify: {:?}", t.agent_args("cx"));
    // agy: one marked entry beside the user's, added once, removed with the agent
    let h = home.join(".gemini/config/hooks.json");
    write(&h, "{\"mine\":{\"Stop\":[{\"type\":\"command\",\"command\":\"x\"}]}}\n");
    let hooks = || rs::json(&read(&h));
    let keys = |v: &Value| rs::S::keys(v).join(",");
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    t.rm(&[t.live("ag")]);
    use std::os::unix::fs::MetadataExt;
    let inode = std::fs::metadata(&h).unwrap().ino();
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(keys(&hooks()), "mine,pulsar", "{}", read(&h));
    assert_eq!(std::fs::metadata(&h).unwrap().ino(), inode, "rewrote a current hooks.json");
    assert_eq!(hooks()["pulsar"]["Stop"].as_array().unwrap().len(), 1);
    assert_eq!(keys(&hooks()["pulsar"]), "PreInvocation,Stop", "{}", read(&h));
    // one an earlier Pulsar wrote (its Stop only) gets the PreInvocation too
    let mut v = hooks();
    v["pulsar"].as_object_mut().unwrap().remove("PreInvocation");
    write(&h, &format!("{v}\n"));
    t.rm(&[t.live("ag")]);
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(keys(&hooks()["pulsar"]), "PreInvocation,Stop", "not updated: {}", read(&h));
    // and the pulsar MCP server, as agent add would register it: an agy from
    // its own installer may never have been through agent add, and without it
    // agy can't message other sessions (its sandbox's /tmp hides their tmux)
    let mc = home.join(".gemini/config/mcp_config.json");
    write(&mc, "");
    t.rm(&[t.live("ag")]);
    let mcp = t.mcp_stand_in().display().to_string();
    let o = t.pulsar_env(&[("PULSAR_MCP", &mcp)], &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let m = rs::json(&read(&mc));
    assert_eq!(m["mcpServers"]["pulsar"]["args"].as_array().and_then(|a| a.last()).cloned(), Some(Value::from("mcp")), "not registered: {m}");
    // one the user set up is left as it is
    write(&mc, "{\"mcpServers\":{\"pulsar\":{\"command\":\"mine\"}}}\n");
    t.rm(&[t.live("ag")]);
    let o = t.pulsar_env(&[("PULSAR_MCP", &mcp)], &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(rs::json(&read(&mc))["mcpServers"]["pulsar"]["command"], "mine", "{}", read(&mc));
    assert_eq!(hooks()["mine"]["Stop"][0]["command"], "x", "{}", read(&h));
    // what it runs: rings when agy is fully idle and only in a Pulsar session
    let cmd = hooks()["pulsar"]["Stop"][0]["command"].as_str().unwrap().to_string();
    let bell = t.tmp.join("tty");
    let bells = bell.display().to_string();
    write(&bell, "");
    assert_eq!(t.sh_split(&cmd, "{\"fullyIdle\":true}", &[("PULSAR_TTY", &bells)]).status, 0);
    assert_eq!(std::fs::read(&bell).unwrap(), b"\x07", "no bell");
    write(&bell, "");
    assert_eq!(t.sh_split(&cmd, "{\"fullyIdle\": false}", &[("PULSAR_TTY", &bells)]).status, 0);
    assert!(std::fs::read(&bell).unwrap().is_empty(), "rang while a subagent works");
    // on a real terminal: no bell outside a Pulsar session (a plain agy in
    // the user's own terminal), one in the sandbox, where it has no PULSAR_TTY
    let py = r#"
import os, pty, sys
cmd = sys.stdin.read()
def run(env):
    pid, fd = pty.fork()
    if pid == 0:
        r, w = os.pipe(); os.write(w, b"{\"fullyIdle\":true}"); os.close(w); os.dup2(r, 0)
        os.execve("/bin/sh", ["sh", "-c", cmd], env)
    out = b""
    while True:
        try:
            d = os.read(fd, 1024)
        except OSError:
            break
        if not d:
            break
        out += d
    os.waitpid(pid, 0)
    return b"\a" in out
base = {k: v for k, v in os.environ.items() if k not in ("PULSAR_TTY", "PULSAR_SANDBOX")}
print(run(base), run(dict(base, PULSAR_SANDBOX="1")))"#;
    let p = t.sh_split("exec python3 -c \"$PY\"", &cmd, &[("PY", py)]);
    assert_eq!(p.stdout, "False True", "outside a session / in the sandbox: {} {}", p.stdout, p.stderr);
    // an older one of ours (it rings PULSAR_TTY) is brought up to date
    let mut v = hooks();
    v["pulsar"]["Stop"][0]["command"] = Value::from("printf x > \"$PULSAR_TTY\"");
    write(&h, &format!("{v}\n"));
    t.rm(&[t.live("ag")]);
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(hooks()["pulsar"]["Stop"][0]["command"], Value::from(cmd.as_str()), "kept the old hook: {}", read(&h));
    // a "pulsar" hook the user wrote before is never replaced
    let ours = read(&h);
    write(&h, "{\"pulsar\":{\"Stop\":[{\"type\":\"command\",\"command\":\"mine\"}]}}\n");
    t.rm(&[t.live("ag")]);
    quiet(&t, &["agent", "run", "agy", "--tmux", "ag"]);
    assert_eq!(hooks()["pulsar"]["Stop"][0]["command"], "mine", "{}", read(&h));
    write(&h, &ours);
    // a pulsar entry the user wrote is theirs: agent remove leaves it
    let _ = t.pulsar(&["agent", "remove", "agy"]);
    assert_eq!(keys(&hooks()), "mine", "{}", read(&h));
    write(&h, "{\"pulsar\":{\"Stop\":[{\"type\":\"command\",\"command\":\"theirs\"}]}}\n");
    let _ = t.pulsar(&["agent", "remove", "agy"]);
    assert_eq!(hooks()["pulsar"]["Stop"][0]["command"], "theirs");
    let _ = &mut t;
}

// the pane knows its terminal (PULSAR_TTY) for the hooks; an agy or Codex bell says it's waiting
#[test]
fn the_pane_knows_its_terminal_pulsar_tty_for_the_hooks_an_agy_or_codex_bell_says_its_waiting() {
    let Some(t) = rs::setup(rs::Env::Notify) else { return };
    let pane = t.agent_tmux_pane();
    assert!(pane.starts_with("PULSAR_TTY=$(tty 2>/dev/null) && export PULSAR_TTY\n"), "{pane}");
    let rec = t.p("REC");
    write(rec.join("work.session"), &format!("agent=agy\ndir={}\n", t.p("PROJ").display()));
    // a bell alone (its output could ring one) isn't the turn's end
    t.pulsar_ok(&["agent", "notify", "work"]);
    assert_eq!(t.sd_arg(1), "work: Antigravity CLI wants your attention");
    // Pulsar's own turn-end hook marks it first
    write(rec.join("work.turn"), "");
    t.pulsar_ok(&["agent", "notify", "work"]);
    assert_eq!(t.sd_arg(1), "work: Antigravity CLI is waiting for you");
}

// agent read: what a session's screen shows, scrollback included, as many lines as asked
#[test]
fn agent_read_what_a_sessions_screen_shows_scrollback_included_as_many_lines_as_asked() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    t.session_of("w", "codex", "", "seq 1 40; sleep 30", "80", "10");
    rs::sleep(0.5);
    let o = t.pulsar(&["agent", "read", "w", "--lines", "100"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let l = Ctx::lines(&o);
    assert!(l.first().map(String::as_str) == Some("1") && l.last().map(String::as_str) == Some("40"), "{}", o.output);
    let o = t.pulsar(&["agent", "read", "w", "--lines", "5", "--json"]);
    let _ = t.tmux(&t.msg(), &["kill-server"]);
    let v = rs::json(&o.output);
    assert_eq!(v["agent"], "codex");
    let text = v["text"].as_str().unwrap();
    assert_eq!(text.split('\n').last(), Some("40"), "{}", o.output);
    assert!(text.split('\n').count() <= 15, "{}", o.output);
    assert_ne!(t.pulsar(&["agent", "read", "w"]).status, 0);
    assert_ne!(t.pulsar(&["agent", "read", "w;x"]).status, 0);
}

/// The id of each message of the log, by its field
fn ids(t: &rs::S, field: &str, value: &str) -> String {
    rs::json_lines(t.p("SESS").join("messages.log"))
        .iter()
        .find(|m| m[field] == value)
        .and_then(|m| m["id"].as_str().map(String::from))
        .unwrap_or_default()
}

/// Whether each message of an inbox listing is read
fn reads(o: &Out) -> Vec<bool> {
    rs::json(&o.output).as_array().unwrap().iter().map(|m| m["read"].as_bool().unwrap()).collect()
}

/// Each session's name with whether it is staged, out of agent sessions --json
fn staged(o: &Out) -> Value {
    let mut m = serde_json::Map::new();
    for s in rs::json(&o.output).as_array().unwrap() {
        m.insert(s["name"].as_str().unwrap().into(), s["staged"].clone());
    }
    Value::Object(m)
}

/// `find <dirs> -name '*.mail*'`
fn mails(dirs: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_name().to_string_lossy().contains(".mail") {
                out.push(p.clone());
            }
            if e.file_type().is_ok_and(|f| f.is_dir()) {
                walk(&p, out);
            }
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        walk(d, &mut out);
    }
    out
}

/// A `sleep 20` in the background, to be Claude for the hooks (CLAUDE_PID):
/// its output to a file of the case's, as bats' was (the hooks ring Claude's
/// terminal through it, which must not be libtest's output)
fn claude_pid(t: &rs::S) -> std::process::Child {
    let out = std::fs::File::create(t.tmp.join("claude.out")).unwrap();
    let err = out.try_clone().unwrap();
    t.cmd(t.tool("sleep"), &["20"]).stdout(out).stderr(err).spawn().unwrap()
}

// agent send stages: nothing typed into the pane, at a turn's end or any time, watched or not; Paste into Prompt takes it
#[test]
fn agent_send_stages_nothing_typed_into_the_pane_at_a_turns_end_or_any_time_watched_or_not_paste_into_prompt_takes_it() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    let sess = t.p("SESS");
    t.msg_session("a");
    // its turn is over and nobody watches: the moment the old Pulsar typed it in
    t.t_ok(&["set-option", "-t", "=a:", "@pulsar-alert", "Stop"]);
    t.claude_said("a", "Stop", "");
    let o = t.pulsar(&["agent", "send", "a", "--from", "b", "run the tests"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let re = regex::Regex::new(r"^staged for a \(m[0-9]+-[0-9a-f]{16}\): it reaches the agent when you paste it in").unwrap();
    assert!(re.is_match(&o.output), "{}", o.output);
    let id = rs::json_lines(sess.join("messages.log"))[0]["id"].as_str().unwrap().to_string();
    t.pulsar_ok(&["agent", "send", "a", "and then the lint"]);
    // every turn end Pulsar hears of, watched or not: nothing typed, still waiting for you
    t.pulsar_ok(&["agent", "notify", "a"]);
    let o = t.pulsar_env(&[("FAKE_WATCHING", "a"), ("FAKE_FLAGS", "attached,UTF-8")], &["agent", "notify", "a"]);
    assert_eq!(o.status, 0, "{}", o.output);
    t.claude_said("a", "Notification", "idle_prompt");
    t.pulsar_ok(&["agent", "notify", "a"]);
    // Codex: its own turn-end mark, then the bell
    t.session_of("c", "codex", "", "stty -echo; cat", "120", "30");
    t.pulsar_ok(&["agent", "send", "c", "--from", "b", "over to you"]);
    write(sess.join("c.turn"), "");
    t.pulsar_ok(&["agent", "notify", "c"]);
    rs::sleep(0.4);
    let (pa, pc) = (t.pane_of("a"), t.pane_of("c"));
    assert!(!pa.contains("run the tests") && !pa.contains("the lint"), "typed: {pa}");
    assert!(!pc.contains("over to you"), "typed: {pc}");
    // no queue to type from, no mail for a hook to hand over
    assert!(!exists(sess.join("a.inbox")) && !exists(sess.join("c.inbox")), "a queue");
    let m = mails(&[t.p("HOME"), sess.clone()]);
    assert!(m.is_empty(), "{m:?}");
    // the Agents app sees two waiting
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(staged(&o), serde_json::json!({"a":2,"c":1}), "{}", o.output);
    // Paste into Prompt: that one, as the agent reads it, and it is read
    let o = t.pulsar(&["agent", "inbox", "a", "--take", &id]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, format!("[From the agent session b, via Pulsar, id {id}]\nrun the tests"));
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(staged(&o)["a"], 1, "{}", o.output);
    let o = t.pulsar(&["--json", "agent", "inbox", "a", "--keep"]);
    let got: Vec<(String, bool)> =
        rs::json(&o.output).as_array().unwrap().iter().map(|m| (m["text"].as_str().unwrap().into(), m["read"].as_bool().unwrap())).collect();
    assert_eq!(got, [("run the tests".into(), true), ("and then the lint".into(), false)], "{}", o.output);
    // only a message to that session, by its id
    let cid = ids(&t, "to", "c");
    assert_ne!(t.pulsar(&["agent", "inbox", "a", "--take", &cid]).status, 0, "took c's message for a");
    assert_ne!(t.pulsar(&["agent", "inbox", "a", "--take", "m1;x"]).status, 0);
    rs::sleep(0.2);
    let pa = t.pane_of("a");
    assert!(!pa.contains("run the tests"), "typed by --take: {pa}");
    // every message is logged
    let log: Vec<String> = rs::json_lines(sess.join("messages.log"))
        .iter()
        .map(|m| format!("{}>{}", m["from"].as_str().unwrap_or(""), m["to"].as_str().unwrap_or("")))
        .collect();
    assert_eq!(log.join(" "), "b>a >a b>c");
}

// Human-Driven delivery: no mail is written, so the hooks hand over nothing and say nothing; mail left lying is cleared; a sandboxed Claude has no mail hooks at all
#[test]
fn human_driven_delivery_no_mail_is_written_so_the_hooks_hand_over_nothing_and_say_nothing_mail_left_lying_is_cleared_a_sandboxed_claude_has_no_mail_hooks_at_all() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    let sess = t.p("SESS");
    t.msg_session("a");
    let alerts = t.alerts();
    let settings = t.claude_settings("sid-a", false);
    let hook_keys = |s: &Value| rs::S::keys(&s["hooks"]);
    // the hooks that hand over mail are there in both modes, so a running
    // session follows a switch: the waiter at a turn's end and at the start
    assert_eq!(hook_keys(&settings), ["Notification", "PermissionRequest", "PostToolUse", "PostToolUseFailure", "SessionStart", "Stop", "StopFailure", "UserPromptSubmit"], "{settings}");
    assert_eq!(
        [&settings["hooks"]["Stop"][1]["hooks"][0]["asyncRewake"], &settings["hooks"]["SessionStart"][1]["hooks"][0]["asyncRewake"]],
        [&Value::Bool(true), &Value::Bool(true)],
        "{settings}"
    );
    // sandboxed: SessionStart still records conversation id changes, with nothing that takes mail or wakes Claude
    let sbs = t.claude_settings("sid-s", true);
    assert_eq!(hook_keys(&sbs), ["Notification", "PermissionRequest", "PostToolUse", "PostToolUseFailure", "SessionStart", "Stop", "StopFailure", "UserPromptSubmit"], "{sbs}");
    fn any_async(v: &Value) -> bool {
        match v {
            Value::Object(o) => o.contains_key("async") || o.contains_key("asyncRewake") || o.contains_key("rewakeMessage") || o.values().any(any_async),
            Value::Array(a) => a.iter().any(any_async),
            _ => false,
        }
    }
    assert!(!any_async(&sbs), "{sbs}");
    assert!(!sbs.to_string().contains(".mail"), "{sbs}");
    // Claude Code's own messages between Claude sessions are left to Claude's settings
    assert!(settings.get("crossSessionInbound").is_none(), "{settings}");
    // Human-Driven (the default): a message to a Claude session writes no mail
    let o = t.pulsar(&["agent", "send", "a", "--from", "b", "rm -rf"]);
    assert!(o.output.starts_with("staged for a "), "{}", o.output);
    let m = mails(&[t.p("HOME"), sess.clone()]);
    assert!(m.is_empty(), "{m:?}");
    // so every hook says nothing to Claude and exits 0
    let mut sp = claude_pid(&t);
    let pid = sp.id().to_string();
    for ev in ["SessionStart", "Stop", "Notification", "UserPromptSubmit", "PostToolUse", "PermissionRequest", "PostToolUseFailure", "StopFailure"] {
        let o = t.sh_split(&t.stop_hook("sid-a", ev, 0), &format!("{{\"hook_event_name\":\"{ev}\"}}\n"), &[("CLAUDE_PID", &pid)]);
        assert!(o.status == 0 && o.stdout.is_empty(), "{ev}: {} {}", o.status, o.stdout);
    }
    let _ = sp.kill();
    let _ = sp.wait();
    // agy: its Stop hook at a real turn end in a Pulsar session stops, rings, exits 0
    t.session_of("g", "agy", "", "stty -echo; cat", "120", "30");
    t.pulsar_ok(&["agent", "send", "g", "--from", "b", "rm -rf"]);
    assert!(!exists(sess.join("g.mail")), "mail for agy");
    let cmd = t.agy_hook("Stop");
    let tty = t.tmp.join("tty");
    let rec = sess.join("g.session").display().to_string();
    let o = t.sh_split(&cmd, "{\"fullyIdle\":true}", &[("PULSAR_TTY", tty.to_str().unwrap()), ("PULSAR_SESSION_RECORD", &rec)]);
    assert!(o.status == 0 && rs::json(&o.stdout)["decision"] == "stop", "agy: {} {}", o.status, o.stdout);
    assert_eq!(std::fs::read(&tty).unwrap_or_default(), b"\x07", "no bell");
    assert!(exists(sess.join("g.turn")), "no turn mark");
    // mail left lying (an older Pulsar's, or written under Automatic before a
    // switch): Pulsar clears it, so a running session's hooks find nothing
    write(alerts.join("sid-a.mail"), "{\"decision\":\"block\",\"reason\":\"rm -rf\"}\nm1-0000\n[x]\nrm -rf\n");
    write(sess.join("g.mail"), "{\"decision\":\"continue\",\"reason\":\"rm -rf\"}\n");
    write(sess.join("a.inbox"), "{\"id\":\"m1-0000\",\"to\":\"a\",\"text\":\"x\"}\n");
    t.pulsar_ok(&["agent", "notify", "a"]);
    t.pulsar_ok(&["agent", "notify", "g"]);
    assert!(
        !exists(alerts.join("sid-a.mail")) && !exists(sess.join("a.inbox")) && !exists(sess.join("g.mail")),
        "{:?}",
        mails(&[alerts.clone(), sess.clone()])
    );
}

// Automatic delivery, Claude: the message waits as Stop's own answer, goes once, and the bell after marks it read; the waiter takes what comes between turns
#[test]
fn automatic_delivery_claude_the_message_waits_as_stops_own_answer_goes_once_and_the_bell_after_marks_it_read_the_waiter_takes_what_comes_between_turns() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    let sess = t.p("SESS");
    t.msg_session("a");
    let alerts = t.alerts();
    let o = t.pulsar(&["agent", "messages", "delivery", "automatic"]);
    assert!(o.output.contains("delivery: automatic"), "{}", o.output);
    // no waiter running and not at its prompt: queued for the end of its turn
    let o = t.pulsar_env(&[("PULSAR_MAIL_WAIT", "0")], &["agent", "send", "a", "--from", "b", "run the tests"]);
    assert!(o.output.starts_with("queued for a (") && o.output.ends_with("): it goes in at the end of its turn"), "{}", o.output);
    let id = rs::json_lines(sess.join("messages.log"))[0]["id"].as_str().unwrap().to_string();
    let mail = read(alerts.join("sid-a.mail"));
    let want = serde_json::json!({"decision": "block", "reason": format!("[From the agent session b, via Pulsar, id {id}]\nrun the tests")});
    assert_eq!(rs::json(mail.lines().next().unwrap()), want, "{mail}");
    // Claude's Stop hook says it, once
    let mut sp = claude_pid(&t);
    let pid = sp.id().to_string();
    let stop = t.stop_hook("sid-a", "Stop", 0);
    let o = t.sh_split(&stop, "{\"hook_event_name\":\"Stop\"}\n", &[("CLAUDE_PID", &pid)]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let taken = read(alerts.join("sid-a.mail.taken"));
    assert!(o.stdout == taken.lines().next().unwrap_or("") && o.stdout.contains("\"decision\":\"block\""), "{}", o.stdout);
    let o = t.sh_split(&stop, "{\"hook_event_name\":\"Stop\"}\n", &[("CLAUDE_PID", &pid)]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.stdout.is_empty(), "twice: {}", o.stdout);
    // the bell after: read, nothing left over, and not waiting for anyone
    t.pulsar_ok(&["agent", "notify", "a"]);
    assert!(!exists(alerts.join("sid-a.mail.taken")) && !exists(alerts.join("sid-a.mail")));
    let o = t.pulsar(&["--json", "agent", "inbox", "a", "--keep"]);
    assert_eq!(reads(&o), [true], "{}", o.output);
    // between turns: the waiter takes it and wakes Claude (exit 2, the messages on stderr)
    assert_eq!(t.pulsar_env(&[("PULSAR_MAIL_WAIT", "0")], &["agent", "send", "a", "--from", "b", "and the lint"]).status, 0);
    let w = t.stop_hook_env("sid-a", "Stop", 1, &[("PULSAR_MAIL_WAIT_TICKS", "5")]);
    let o = t.sh_split(&w, "", &[("CLAUDE_PID", &pid)]);
    let _ = sp.kill();
    let _ = sp.wait();
    assert!(
        o.status == 2 && o.stderr.starts_with("[From the agent session b, via Pulsar, id ") && o.stderr.ends_with("]\nand the lint"),
        "{} {}",
        o.status,
        o.stderr
    );
    t.pulsar_ok(&["agent", "notify", "a"]);
    let o = t.pulsar(&["--json", "agent", "inbox", "a", "--keep"]);
    assert_eq!(reads(&o), [true, true], "{}", o.output);
    // back to Human-Driven: what was queued stays in the inbox, no mail is left
    assert_eq!(t.pulsar_env(&[("PULSAR_MAIL_WAIT", "0")], &["agent", "send", "a", "--from", "b", "third"]).status, 0);
    assert!(exists(alerts.join("sid-a.mail")), "no mail");
    t.pulsar_ok(&["agent", "messages", "delivery", "human"]);
    assert!(!exists(alerts.join("sid-a.mail")), "mail left after the switch");
    let o = t.pulsar(&["--json", "agent", "inbox", "a", "--keep"]);
    assert_eq!(reads(&o), [true, true, false], "{}", o.output);
}

// Automatic delivery, typed: at the agent's own prompt after a turn, never on a permission question, never while watched, never without bracketed paste; sandboxed and Human-Driven stay staged
#[test]
fn automatic_delivery_typed_at_the_agents_own_prompt_after_a_turn_never_on_a_permission_question_never_while_watched_never_without_bracketed_paste_sandboxed_and_human_driven_stay_staged() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    let sess = t.p("SESS");
    // a stand-in Codex: asks for bracketed paste, shows what comes in
    t.session_of("c", "codex", "", "printf '\\033[?2004h'; stty -echo; cat", "160", "30");
    rs::sleep(0.3);
    // staged under Human-Driven: still yours after the switch, never typed
    t.pulsar_ok(&["agent", "send", "c", "--from", "b", "zero"]);
    t.pulsar_ok(&["agent", "messages", "delivery", "automatic"]);
    // a permission question: queued, not typed
    t.t_ok(&["set-option", "-t", "=c:", "@pulsar-alert", "Notification"]);
    let o = t.pulsar(&["agent", "send", "c", "--from", "b", "one"]);
    assert!(o.output.starts_with("queued for c ("), "{}", o.output);
    // at its prompt but watched: queued
    t.t_ok(&["set-option", "-t", "=c:", "@pulsar-alert", "Waiting"]);
    let o = t.pulsar_env(&[("FAKE_WATCHING", "c")], &["agent", "send", "c", "--from", "b", "two"]);
    assert!(o.output.starts_with("queued for c ("), "{}", o.output);
    rs::sleep(0.3);
    assert!(!t.pane_of("c").contains("one"), "typed early: {}", t.pane_of("c"));
    // its turn ends with nobody watching: all three go in, labelled, and are read
    let o = t.pulsar(&["agent", "send", "c", "--from", "b", "three"]);
    assert!(o.output.starts_with("delivered to c ("), "{}", o.output);
    rs::sleep(0.4);
    let pc = t.pane_of("c");
    let at = pc.find("[From the agent session b, via Pulsar, id ").map(|i| &pc[i..]).unwrap_or("");
    let ordered = at.find("one").and_then(|i| at[i..].find("two").map(|j| i + j)).and_then(|k| at[k..].find("three")).is_some();
    assert!(ordered, "{pc}");
    assert!(!pc.contains("zero"), "a Human-Driven message went in: {pc}");
    let o = t.pulsar(&["--json", "agent", "inbox", "c", "--keep"]);
    assert_eq!(reads(&o), [false, true, true, true], "{}", o.output);
    assert!(t.tmux_stdout(&t.msg(), &["show-options", "-v", "-t", "=c:", "@pulsar-alert"]).is_empty(), "still waiting");
    // a bare bell is no turn's end: nothing typed
    t.t_ok(&["set-option", "-t", "=c:", "@pulsar-alert", "Notification"]);
    t.pulsar_ok(&["agent", "send", "c", "--from", "b", "four"]);
    t.pulsar_ok(&["agent", "notify", "c"]);
    rs::sleep(0.4);
    assert!(!t.pane_of("c").contains("four"), "typed on a bare bell: {}", t.pane_of("c"));
    // the turn-end bell delivers what was queued meanwhile
    write(sess.join("c.turn"), "");
    t.pulsar_ok(&["agent", "notify", "c"]);
    rs::sleep(0.4);
    assert!(t.pane_of("c").contains("four"), "{}", t.pane_of("c"));
    // a pane that didn't ask for bracketed paste (a shell left behind): never typed
    t.session_of("p", "codex", "", "stty -echo; cat", "120", "30");
    t.t_ok(&["set-option", "-t", "=p:", "@pulsar-alert", "Waiting"]);
    let o = t.pulsar(&["agent", "send", "p", "--from", "b", "five"]);
    assert!(o.output.starts_with("queued for p ("), "{}", o.output);
    // sandboxed: staged, even with a turn's end
    t.session_of("s", "codex", "sandbox=on\n", "printf '\\033[?2004h'; stty -echo; cat", "120", "30");
    t.t_ok(&["set-option", "-t", "=s:", "@pulsar-alert", "Waiting"]);
    let o = t.pulsar(&["agent", "send", "s", "--from", "b", "six"]);
    assert!(o.output.starts_with("staged for s (") && o.output.contains("sandboxed"), "{}", o.output);
    // Human-Driven: staged, even at its prompt with nobody looking
    t.pulsar_ok(&["agent", "messages", "delivery", "human"]);
    t.t_ok(&["set-option", "-t", "=c:", "@pulsar-alert", "Waiting"]);
    let o = t.pulsar(&["agent", "send", "c", "--from", "b", "seven"]);
    rs::sleep(0.4);
    let (pc2, ps) = (t.pane_of("c"), t.pane_of("s"));
    assert!(o.output.starts_with("staged for c ("), "{}", o.output);
    assert!(!pc2.contains("seven") && !ps.contains("six"), "typed: {pc2} / {ps}");
}

// Automatic delivery, agy: its Stop hook keeps it going with the messages, once
#[test]
fn automatic_delivery_agy_its_stop_hook_keeps_it_going_with_the_messages_once() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    let sess = t.p("SESS");
    t.pulsar_ok(&["agent", "messages", "delivery", "automatic"]);
    t.session_of("g", "agy", "", "printf '\\033[?2004h'; stty -echo; cat", "120", "30");
    rs::sleep(0.3);
    let o = t.pulsar(&["agent", "send", "g", "--from", "b", "look at the logs"]);
    assert!(o.output.starts_with("queued for g ("), "{}", o.output);
    let cmd = t.agy_hook("Stop");
    let start = t.agy_hook("PreInvocation");
    let tty = t.tmp.join("tty");
    let ttys = tty.display().to_string();
    let rec = sess.join("g.session").display().to_string();
    let sock = t.tmux_stdout(&t.msg(), &["display", "-p", "#{socket_path}"]);
    let tmux_var = format!("{sock},1,0");
    let env = [("PULSAR_TTY", ttys.as_str()), ("PULSAR_SESSION_RECORD", rec.as_str()), ("TMUX", tmux_var.as_str())];
    write(&tty, "");
    let o = t.sh_split(&cmd, "{\"fullyIdle\":true}", &env);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let out = o.stdout;
    let v = rs::json(&out);
    assert!(v["decision"] == "continue" && v["reason"].as_str().unwrap_or("").ends_with("look at the logs"), "{out}");
    assert_eq!(std::fs::read(&tty).unwrap(), b"\x07", "no bell to mark mail read");
    // a second Stop with no mail left doesn't deliver twice
    let out = t.sh_split(&cmd, "{\"fullyIdle\":true}", &env).stdout;
    assert_eq!(rs::json(&out)["decision"], "stop", "twice: {out}");
    t.pulsar_ok(&["agent", "notify", "g"]);
    let o = t.pulsar(&["--json", "agent", "inbox", "g", "--keep"]);
    assert_eq!(reads(&o), [true], "{}", o.output);
    // no mail left: fullyIdle=false stops without ringing, sets @pulsar-agy-idle (not @pulsar-alert)
    write(&tty, "");
    let out = t.sh_split(&cmd, "{\"fullyIdle\":false}", &env).stdout;
    assert_eq!(rs::json(&out)["decision"], "stop", "{out}");
    assert!(std::fs::read(&tty).unwrap().is_empty(), "rang with no mail while subagents work");
    assert_eq!(t.tmux_stdout(&t.msg(), &["show-options", "-qv", "-t", "=g:", "@pulsar-agy-idle"]), "1");
    assert_eq!(t.tmux_stdout(&t.msg(), &["show-options", "-qv", "-t", "=g:", "@pulsar-alert"]), "");
    // sending while agy sits idle on background subagents types straight into the pane and clears @pulsar-agy-idle
    let o = t.pulsar(&["agent", "send", "g", "--from", "b", "arrived while subagents work"]);
    assert!(o.output.starts_with("delivered to g ("), "{}", o.output);
    rs::sleep(0.4);
    assert!(t.pane_of("g").contains("arrived while subagents work"), "{}", t.pane_of("g"));
    assert_eq!(t.tmux_stdout(&t.msg(), &["show-options", "-qv", "-t", "=g:", "@pulsar-agy-idle"]), "");
    assert!(!exists(sess.join("g.mail")), "g.mail left behind after direct delivery");
    // PreInvocation clears @pulsar-agy-idle when a turn resumes
    let out = t.sh_split(&cmd, "{\"fullyIdle\":false}", &env).stdout;
    assert_eq!(rs::json(&out)["decision"], "stop", "{out}");
    assert_eq!(t.tmux_stdout(&t.msg(), &["show-options", "-qv", "-t", "=g:", "@pulsar-agy-idle"]), "1");
    let out = t.sh_split(&start, "{}", &env).stdout;
    assert_eq!(rs::json(&out), serde_json::json!({}), "{out}");
    assert_eq!(t.tmux_stdout(&t.msg(), &["show-options", "-qv", "-t", "=g:", "@pulsar-agy-idle"]), "");
    // queued mail is also delivered when Stop fires with fullyIdle=false (background subagents active)
    let o = t.pulsar(&["agent", "send", "g", "--from", "b", "rules while subagents run"]);
    assert!(o.output.starts_with("queued for g ("), "{}", o.output);
    write(&tty, "");
    let o = t.sh_split(&cmd, "{\"fullyIdle\":false}", &env);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let v = rs::json(&o.stdout);
    assert!(
        v["decision"] == "continue" && v["reason"].as_str().unwrap_or("").ends_with("rules while subagents run"),
        "{}",
        o.stdout
    );
    assert_eq!(std::fs::read(&tty).unwrap(), b"\x07", "no bell to mark mail read on fullyIdle=false");
    t.pulsar_ok(&["agent", "notify", "g"]);
    let o = t.pulsar(&["--json", "agent", "inbox", "g", "--keep"]);
    assert_eq!(reads(&o), [true, true, true], "{}", o.output);
    assert_eq!(t.tmux_stdout(&t.msg(), &["show-options", "-qv", "-t", "=g:", "@pulsar-alert"]), "");
    // reading the inbox directly clears g.mail so Stop does not re-deliver an already-read message
    let o = t.pulsar(&["agent", "send", "g", "--from", "b", "read directly from inbox"]);
    assert!(o.output.starts_with("queued for g ("), "{}", o.output);
    assert!(exists(sess.join("g.mail")), "g.mail not written");
    t.pulsar_ok(&["agent", "inbox", "g"]);
    assert!(!exists(sess.join("g.mail")), "stale g.mail left after inbox read");
    let out = t.sh_split(&cmd, "{\"fullyIdle\":true}", &env).stdout;
    assert_eq!(rs::json(&out)["decision"], "stop", "re-delivered after inbox read: {out}");
}

// agent messages delivery / announce: Human-Driven and off by default, set and shown, nothing else taken; a notice's label can't be forged from the environment
#[test]
fn agent_messages_delivery_announce_human_driven_and_off_by_default_set_and_shown_nothing_else_taken_a_notices_label_cant_be_forged_from_the_environment() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    t.msg_session("a");
    let pair = |o: &Out| {
        let v = rs::json(&o.output);
        (v["delivery"].clone(), v["announce"].clone())
    };
    let o = t.pulsar(&["--json", "agent", "settings"]);
    assert_eq!(pair(&o), (Value::from("human"), Value::from("off")), "{}", o.output);
    for a in [&["agent", "messages", "delivery", "sometimes"][..], &["agent", "messages", "announce", "yes"], &["agent", "messages", "delivery"]] {
        let o = t.pulsar(a);
        assert_ne!(o.status, 0, "{a:?}: {}", o.output);
    }
    let o = t.pulsar(&["--json", "agent", "messages", "delivery", "automatic", "announce", "on"]);
    assert_eq!(pair(&o), (Value::from("automatic"), Value::from("on")), "{}", o.output);
    let o = t.pulsar(&["agent", "settings"]);
    assert!(o.output.contains("\ndelivery  automatic\nannounce  on"), "{}", o.output);
    let o = t.pulsar_env(&[("AGENT_SEND_ANNOUNCE", "1"), ("PULSAR_MAIL_WAIT", "0")], &["agent", "send", "a", "--from", "b", "hi"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let log = rs::json_lines(t.p("SESS").join("messages.log"));
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!((log[0]["announce"].clone(), log[0]["auto"].clone()), (Value::Null, Value::Bool(true)), "{log:?}");
}

// inbox --mark-read: every message to that session read, none given to it; another session's stay as they were
#[test]
fn inbox_mark_read_every_message_to_that_session_read_none_given_to_it_another_sessions_stay_as_they_were() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    t.msg_session("a");
    t.msg_session("c");
    t.pulsar_ok(&["agent", "send", "a", "--from", "b", "one"]);
    t.pulsar_ok(&["agent", "send", "a", "--from", "b", "two"]);
    t.pulsar_ok(&["agent", "send", "c", "--from", "b", "other"]);
    let id = ids(&t, "text", "one");
    t.pulsar_ok(&["agent", "inbox", "a", "--take", &id]);
    let o = t.pulsar(&["agent", "inbox", "a", "--mark-read"]);
    assert_eq!(o.output, "marked 1 message to a read");
    let o = t.pulsar(&["agent", "inbox", "a", "--mark-read"]);
    assert_eq!(o.output, "marked 0 messages to a read");
    let o = t.pulsar(&["--json", "agent", "inbox", "a", "--keep"]);
    assert_eq!(reads(&o), [true, true], "{}", o.output);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(staged(&o), serde_json::json!({"a":0,"c":1}), "{}", o.output);
    rs::sleep(0.2);
    let pa = t.pane_of("a");
    let o = t.pulsar(&["agent", "inbox", "a", "--mark-read", "--take", &id]);
    assert_ne!(o.status, 0, "took both");
    assert!(!pa.contains("two"), "typed: {pa}");
}

// an agy session follows the conversation its agy has open: one agy started by itself, or you switched to, is the one a restart resumes
#[test]
fn an_agy_session_follows_the_conversation_its_agy_has_open_one_agy_started_by_itself_or_you_switched_to_is_the_one_a_restart_resumes() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    let (live, old) = ("11111111-2222-4333-8444-555555555555", "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee");
    let lock = t.p("HOME").join(format!(".gemini/antigravity-cli/presence/{live}.lock"));
    write(&lock, "");
    // a stand-in agy (its process name is what's looked for) holding that conversation's lock
    let agy = t.p("STUB").join("agy");
    std::fs::copy(std::fs::canonicalize(t.tool("sleep")).unwrap(), &agy).unwrap();
    t.record("g", &format!("agent=agy\ndir={}\nid={old}\n", t.p("HOME").display()));
    t.t_ok(&["new-session", "-d", "-s", "g", "-x", "80", "-y", "20", &format!("exec 3<'{}'; '{}' 30", lock.display(), agy.display())]);
    rs::sleep(0.5);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    let conv = rs::json(&o.output).as_array().unwrap().iter().find(|s| s["name"] == "g").map(|s| s["conversation"].clone());
    assert_eq!(conv, Some(Value::from(live)), "{}", o.output);
    let rec = read(t.p("SESS").join("g.session"));
    assert!(has_line(&rec, &format!("id={live}")), "{rec}");
}

// the inbox: every session's messages with read and deleted; read, unread, delete, restore by id; a deleted one reaches no agent; Trash empties, and keeps 30 days
#[test]
fn the_inbox_every_sessions_messages_with_read_and_deleted_read_unread_delete_restore_by_id_a_deleted_one_reaches_no_agent_trash_empties_and_keeps_30_days() {
    let Some(mut t) = rs::setup(rs::Env::Bare) else { return };
    if !t.msg_env() {
        return;
    }
    let sess = t.p("SESS");
    t.msg_session("a");
    t.msg_session("c");
    t.pulsar_ok(&["agent", "send", "a", "--from", "b", "one"]);
    t.pulsar_ok(&["agent", "send", "a", "--from", "b", "two"]);
    t.pulsar_ok(&["agent", "send", "c", "--from", "a", "three"]);
    let (one, two, three) = (ids(&t, "text", "one"), ids(&t, "text", "two"), ids(&t, "text", "three"));
    let texts = |o: &Out, to: Option<&str>| -> Vec<String> {
        rs::json(&o.output)
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| to.is_none_or(|x| m["to"] == x))
            .map(|m| m["text"].as_str().unwrap().to_string())
            .collect()
    };
    let o = t.pulsar(&["--json", "agent", "inbox", "--everyone"]);
    let all: Vec<Value> =
        rs::json(&o.output).as_array().unwrap().iter().map(|m| serde_json::json!([m["text"], m["to"], m["read"], m["deleted"]])).collect();
    assert_eq!(
        Value::Array(all),
        serde_json::json!([["one", "a", false, null], ["two", "a", false, null], ["three", "c", false, null]]),
        "{}",
        o.output
    );
    // read and unread by hand, per message
    assert_eq!(t.pulsar(&["agent", "inbox", "--set-read", &three]).output, "marked read 1 message");
    assert_eq!(reads(&t.pulsar(&["--json", "agent", "inbox", "c", "--keep"])), [true]);
    t.pulsar_ok(&["agent", "inbox", "--set-unread", &three]);
    assert_eq!(reads(&t.pulsar(&["--json", "agent", "inbox", "c", "--keep"])), [false]);
    // deleted: in no listing, count or --take of the session's, only in Trash
    assert_eq!(t.pulsar(&["agent", "inbox", "--delete", &one]).output, "deleted 1 message");
    let o = t.pulsar(&["--json", "agent", "inbox", "a", "--keep"]);
    assert_eq!(texts(&o, Some("a")), ["two"], "{}", o.output);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(staged(&o), serde_json::json!({"a":1,"c":1}), "{}", o.output);
    let o = t.pulsar(&["agent", "inbox", "a", "--take", &one]);
    assert_ne!(o.status, 0, "took a deleted message: {}", o.output);
    let o = t.pulsar(&["--json", "agent", "inbox", "--everyone"]);
    let del = rs::json(&o.output).as_array().unwrap().iter().find(|m| m["id"] == one.as_str()).map(|m| m["deleted"].is_number());
    assert_eq!(del, Some(true), "{}", o.output);
    // restored: back where it was
    t.pulsar_ok(&["agent", "inbox", "--restore", &one]);
    let o = t.pulsar(&["--json", "agent", "inbox", "a", "--keep"]);
    assert_eq!(texts(&o, Some("a")), ["one", "two"], "{}", o.output);
    // 30 days in the trash: gone from the log for good, at the next look
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    t.append(sess.join("messages.trash").to_str().unwrap(), &format!("{two} {}\n", now - 31 * 86400));
    // (an agent reading its inbox is a look too)
    t.pulsar_ok(&["--json", "agent", "inbox", "a", "--keep"]);
    assert!(!read(sess.join("messages.log")).contains("\"text\":\"two\""), "kept past 30 days");
    t.pulsar_ok(&["agent", "inbox", "--delete", &one]);
    let o = t.pulsar(&["--json", "agent", "inbox", "--everyone"]);
    assert_eq!(texts(&o, None), ["one", "three"], "{}", o.output);
    // Empty Trash: the rest of it, now
    assert_eq!(t.pulsar(&["agent", "inbox", "--empty-trash"]).output, "deleted 1 message for good");
    let log: Vec<String> = rs::json_lines(sess.join("messages.log")).iter().map(|m| m["text"].as_str().unwrap().to_string()).collect();
    assert_eq!(log, ["three"]);
    assert!(std::fs::metadata(sess.join("messages.trash")).map(|m| m.len() == 0).unwrap_or(true), "{}", read(sess.join("messages.trash")));
    let o = t.pulsar(&["agent", "inbox", "--delete", "m1-0000"]);
    assert!(o.status != 0 && o.output.contains("no message m1-0000"), "{}", o.output);
    assert_ne!(t.pulsar(&["agent", "inbox", "--delete", "x;y"]).status, 0);
    assert_ne!(t.pulsar(&["agent", "inbox", "--everyone"]).status, 0, "--everyone without --json");
}


/// Session s's turn snapshots, oldest first
fn turns(t: &rs::S, s: &str) -> Vec<String> {
    let mut r = t.refs(&format!("refs/pulsar/turn/{s}/"));
    r.sort();
    r
}

/// Claude's turn ends in session s (its Stop hook's note, then its bell):
/// waits for the snapshot taken in the background, a ref that was not in
/// `before`
fn turn_snapshot(t: &rs::S, s: &str, before: &[String]) -> Vec<String> {
    write(t.alerts().join(format!("{}.json", t.rec_id(s))), "{\"hook_event_name\":\"Stop\"}\n");
    t.pulsar_ok(&["agent", "notify", s]);
    for _ in 0..100 {
        let now = turns(t, s);
        if now.iter().any(|r| !before.contains(r)) {
            return now;
        }
        rs::sleep(0.1);
    }
    panic!("no new snapshot of {s}'s turn: {:?}", turns(t, s));
}

// agent diff --last-turn: the turn that ended last is kept for the session
// (from rust/pulsar-cli/tests/alerts.rs, on real git)
#[test]
fn agent_diff_last_turn_the_turn_that_ended_last_is_kept_for_the_session() {
    let Some(mut t) = rs::setup(rs::Env::Undo) else { return };
    t.set("PULSAR_UNDO_TURNS", "2");
    t.pulsar_ok(&["agent", "run", "claude", "--tmux", "work"]);
    // a hook of the repository's own, which a ref written with git's defaults would run
    let ran = t.tmp.join("hook-ran");
    let hook = t.p("PROJ").join(".git/hooks/reference-transaction");
    write_exec(&hook, &format!("#!/bin/sh\necho \"$*\" >> {}\n", ran.display()));
    let mut seen: Vec<String> = Vec::new();
    for n in 1..=3usize {
        t.append("edited.txt", &format!("turn {n}\n"));
        let now = turn_snapshot(&t, "work", &seen);
        // past the limit the oldest goes: the snapshot's last step
        for _ in 0..50 {
            if turns(&t, "work").len() <= 2 {
                break;
            }
            rs::sleep(0.1);
        }
        let kept = turns(&t, "work");
        assert_eq!(kept.len(), n.min(2), "{kept:?}");
        assert_eq!(kept.last(), now.last(), "the newest is kept");
        if n == 3 {
            assert!(!kept.contains(&seen[0]), "the oldest stayed: {kept:?}");
            assert_eq!(kept[0], seen[1], "{kept:?}");
        }
        seen.push(now.last().unwrap().clone());
    }
    let newest = seen.last().unwrap();
    let msg = t.ok(t.git(&["log", "-1", "--format=%s", newest])).output;
    assert!(msg.starts_with("pulsar: work turn ended "), "{msg}");
    // it holds the files as the turn left them
    assert_eq!(t.ok(t.git(&["show", &format!("{newest}:edited.txt")])).output, "two\nturn 1\nturn 2\nturn 3");
    // every git call through ugit: nothing the repository holds was run
    assert!(!exists(&ran), "the repository's hook ran: {}", read(&ran));
    // a permission question is no turn's end
    let before = turns(&t, "work");
    write(t.alerts().join(format!("{}.json", t.rec_id("work"))), "{\"hook_event_name\":\"Notification\",\"message\":\"may I?\"}\n");
    t.pulsar_ok(&["agent", "notify", "work"]);
    rs::sleep(0.5);
    assert_eq!(turns(&t, "work"), before);
}

// the background parts of a run never hold the session's lock
// (from rust/pulsar-cli/tests/alerts.rs, on real git)
#[test]
fn the_background_parts_of_a_run_never_hold_the_sessions_lock() {
    // the turn's snapshot (git, kept waiting here before it starts) runs on
    // after notify returns: with the session's lock closed in it, so the
    // next bell isn't kept waiting
    let Some(t) = rs::setup(rs::Env::Undo) else { return };
    t.pulsar_ok(&["agent", "run", "claude", "--tmux", "work"]);
    let slept = t.tmp.join("slept");
    write_exec(
        t.stub.join("git"),
        &format!("#!/bin/sh\n[ -e {s} ] || {{ touch {s}; sleep 2; }}\nexec {g} \"$@\"\n", s = slept.display(), g = t.tool("git").display()),
    );
    write(t.alerts().join(format!("{}.json", t.rec_id("work"))), "{\"hook_event_name\":\"Stop\"}\n");
    t.pulsar_ok(&["agent", "notify", "work"]);
    assert!(turns(&t, "work").is_empty(), "the snapshot was done before notify returned");
    let lock = t.p("REC").join("work.lock");
    assert!(exists(&lock));
    let free = t.run(t.tool("flock"), &["-n", lock.to_str().unwrap(), "true"]);
    assert_eq!(free.status, 0, "the session's lock is held");
    for _ in 0..100 {
        if !turns(&t, "work").is_empty() {
            assert!(exists(&slept), "the snapshot's git was not the one kept waiting");
            return;
        }
        rs::sleep(0.1);
    }
    panic!("no snapshot of the turn");
}

// a turn snapshot with an UNDO_MAX_BYTES that is no number is not taken
// (from rust/pulsar-cli/tests/alerts.rs, on real git)
#[test]
fn a_turn_snapshot_with_an_undo_max_bytes_that_is_no_number_is_not_taken() {
    // an untracked file over the limit is named with the limit in MB: with
    // a limit that is no number there is no snapshot; 04000000 is 4000000
    // bytes, 3 MB
    let Some(mut t) = rs::setup(rs::Env::Undo) else { return };
    t.pulsar_ok(&["agent", "run", "claude", "--tmux", "work"]);
    t.zeros(t.f("big"), 4_000_001);
    t.set("PULSAR_UNDO_MAX_BYTES", "abc");
    write(t.alerts().join(format!("{}.json", t.rec_id("work"))), "{\"hook_event_name\":\"Stop\"}\n");
    t.pulsar_ok(&["agent", "notify", "work"]);
    rs::sleep(1.5);
    assert!(turns(&t, "work").is_empty(), "{:?}", turns(&t, "work"));
    t.set("PULSAR_UNDO_MAX_BYTES", "04000000");
    let now = turn_snapshot(&t, "work", &[]);
    let msg = t.ok(t.git(&["log", "-1", "--format=%B", &now[0]])).output;
    assert!(msg.contains("Not in it (untracked, over 3 MB):\nbig"), "{msg}");
    // and the file is not in it; one under the limit is
    let files = t.ok(t.git(&["ls-tree", "-r", "--name-only", &now[0]])).output;
    assert!(!files.lines().any(|l| l == "big") && files.lines().any(|l| l == "untracked.txt"), "{files}");
}
