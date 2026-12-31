// tests/pulsar.bats's machine cases: machine add, list, remove, sessions,
// exec, connections, check, job, run, fetch, receive, wait, announce and
// shell, agent send to another machine, and the image's CLI (a module of
// tests/pulsar.rs). Each runs as its bats case did, against the CLI the
// suite runs, PULSAR_CLI. The far side is a stand-in ssh that runs it here.

use crate::agents::pulsar_2::*;
use std::path::{Path, PathBuf};

/// The tools these cases use beyond the harness's own: tmux (the job cases,
/// skipped without it) and dash (the stand-in ssh's login shell, where
/// there is one).
const MORE_TOOLS: &[&str] = &["tmux", "dash"];

/// The stand-in ssh machine_env writes, word for word: it runs the far side
/// here, each target with a home and session records of its own; "down" is
/// a machine that doesn't answer.
const SSH: &str = r#"#!/bin/bash
t=""; tty=0; op=""; opts=""
while [ $# -gt 0 ]; do
    case "$1" in -o) opts+=" $2"; shift 2 ;; -O) op=$2; shift 2 ;; -t) tty=1; shift ;; --) shift; break ;; -*) shift ;; *) [ -z "$t" ] || break; t=$1; shift ;; esac
done
open="${REMOTES}/${t}.open"
case "$op" in
    check) [ -e "$open" ]; exit ;;
    exit) rm -f "$open"; exit ;;
esac
printf '%s|%s |%s\n' "$t" "$opts" "$*" >> "${SSH_LOG}.opts"
# the name in HostName answers with another key than the address did
case "$opts" in *" HostKeyAlias="*) [ ! -e "${REMOTES}/otherkey" ] || exit 255 ;; esac
if [ -e "$open" ] && [ -e "${REMOTES}/${t}.full" ]; then
    echo "${t}: Permission denied (publickey)." >&2; exit 255
fi
if [ ! -e "$open" ]; then
    printf '%s\n' "$t" >> "${SSH_LOG}.connects"
    if [ -e "${REMOTES}/${t}.err" ]; then cat "${REMOTES}/${t}.err" >&2; exit 255; fi
fi
# what mssh sends: bash -c "$(printf %s <base64> | base64 -d)"; logged decoded
line="$*"
case "$line" in
    'bash -c "$(printf %s '*' | base64 -d)"')
        b=${line#'bash -c "$(printf %s '}; b=${b%' | base64 -d)"'}
        case "$b" in *[!A-Za-z0-9+/=]*) echo "ssh stub: not base64: $b" >&2; exit 99 ;; esac
        line=$(printf %s "$b" | base64 -d) ;;
esac
printf '%s|tty=%s|%s\n' "$t" "$tty" "$line" >> "$SSH_LOG"
[ "$t" != down ] || { echo "ssh: connect to host down port 22: No route to host" >&2; exit 255; }
export HOME="${REMOTES}/${t}" PULSAR_AGENT_SESSIONS="${REMOTES}/${t}/sessions" PULSAR_AGENT_TMUX_SOCKET="${FAR_TMUX:-none-$$}"
export PULSAR_JOBS="${REMOTES}/${t}/jobs" PULSAR_JOB_TMUX_SOCKET="jobs-${t}"
mkdir -p "$PULSAR_AGENT_SESSIONS"
: > "$open"
# as the far side's login shell would: dash where there is one
if command -v dash >/dev/null; then exec dash -c "$*"; else exec sh -c "$*"; fi
"#;

/// The tmux servers a case starts, on sockets in its own folder
/// (TMUX_TMPDIR): every one is ended when the case ends, passed or not, as
/// the bats cases' kill-server lines end theirs.
struct Servers {
    dir: PathBuf,
    tmux: PathBuf,
}

impl Drop for Servers {
    fn drop(&mut self) {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return };
        for d in rd.flatten() {
            if !d.file_name().to_string_lossy().starts_with("tmux-") {
                continue;
            }
            for s in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
                let _ = std::process::Command::new(&self.tmux)
                    .arg("-S")
                    .arg(s.path())
                    .arg("kill-server")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }
    }
}

/// machine_env: a user's home, the far machines' homes (REMOTES), the
/// stand-in ssh (PULSAR_SSH) and its logs (SSH_LOG, .opts, .connects), a
/// runtime folder, tmux's sockets in the case's folder and a notify-send
/// that notifies nothing. None, with the skip said, as root.
fn machine_env(t: &mut Ctx) -> Option<Servers> {
    if t.is_root() {
        pulsar_tests::skip("agent commands refuse root; these run as a user");
        return None;
    }
    for name in MORE_TOOLS {
        for d in ["/usr/bin", "/bin"] {
            let p = Path::new(d).join(name);
            if p.exists() {
                symlink(&p, t.tools.join(name));
                break;
            }
        }
    }
    let tmp = t.tmp.clone();
    let home = tmp.join("home");
    let remotes = tmp.join("remotes");
    let run = tmp.join("run");
    for d in [&home, &remotes, &run] {
        mkdir(d);
    }
    let pulsar = t.pulsar.clone();
    t.setp("HOME", &home);
    t.setp("REMOTES", &remotes);
    t.setp("SSH_LOG", &tmp.join("ssh.log"));
    t.setp("PULSAR_REMOTE_CLI", &pulsar);
    t.setp("XDG_RUNTIME_DIR", &run);
    t.setp("PULSAR_SSH", &tmp.join("ssh"));
    t.setp("TMUX_TMPDIR", &tmp);
    t.unset("XDG_CONFIG_HOME");
    write_exec(t.stub.join("notify-send"), "#!/bin/sh\nexit 0\n");
    write_exec(tmp.join("ssh"), SSH);
    t.v.insert("HOME", home);
    t.v.insert("REMOTES", remotes);
    t.v.insert("RUN", run);
    t.v.insert("SSH_LOG", tmp.join("ssh.log"));
    Some(Servers { dir: tmp, tmux: t.tools.join("tmux") })
}

/// handoff_repo: a project in the home with one commit, a change to it and
/// a new file, and the case in it
fn handoff_repo(t: &mut Ctx) {
    let proj = t.p("HOME").join("proj");
    mkdir(&proj);
    t.cd(&proj);
    t.ok(t.git(&["init", "-q"]));
    write(proj.join("README"), "first\n");
    t.ok(t.git(&["add", "README"]));
    t.ok(t.git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "first"]));
    append_to(proj.join("README"), "changed\n");
    write(proj.join("new.txt"), "new\n");
}

/// `command -v tmux || skip "needs tmux"`: false, with the skip said
fn needs_tmux(t: &Ctx) -> bool {
    if t.tool("tmux").exists() {
        return true;
    }
    pulsar_tests::skip("needs tmux");
    false
}

/// `tmux -L <server> kill-server 2>/dev/null || true`: whatever it
/// answers, and nothing where there is no tmux
fn kill_server(t: &Ctx, server: &str) {
    if t.tool("tmux").exists() {
        let _ = t.run(t.tool("tmux"), &["-L", server, "kill-server"]);
    }
}

fn append_to(f: impl AsRef<Path>, s: &str) {
    use std::io::Write;
    let f = f.as_ref();
    if let Some(d) = f.parent() {
        mkdir(d);
    }
    let mut h = std::fs::OpenOptions::new().create(true).append(true).open(f).unwrap();
    h.write_all(s.as_bytes()).unwrap();
}

/// `: > <file>`
fn truncate(f: impl AsRef<Path>) {
    write(f, "");
}

/// a file's text, or nothing when it isn't there
fn text(f: impl AsRef<Path>) -> String {
    std::fs::read_to_string(f).unwrap_or_default()
}

/// A file's text, the trailing newlines dropped; nothing when it isn't there
fn text_of(f: impl AsRef<Path>) -> String {
    text(f).trim_end_matches('\n').to_string()
}

/// `[[ "$s" == <pattern> ]]` for a pattern whose only special character
/// is `*`
fn like(pattern: &str, s: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == s;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !s.starts_with(first) || s.len() < first.len() + last.len() || !s.ends_with(last) {
        return false;
    }
    let mut rest = &s[first.len()..s.len() - last.len()];
    for p in &parts[1..parts.len() - 1] {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    true
}

/// connects: how many new connections the stand-in ssh made
fn connects(t: &Ctx) -> usize {
    text(t.p("SSH_LOG").with_extension("log.connects")).lines().count()
}

fn opts(t: &Ctx) -> PathBuf {
    t.p("SSH_LOG").with_extension("log.opts")
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// `run` with variables set for it
fn run_with(t: &Ctx, vars: &[(&str, &str)], prog: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Out {
    let mut c = t.cmd(prog, args);
    for (k, v) in vars {
        c.env(k, v);
    }
    t.run_cmd(c)
}

/// bats' `lines`: the output's lines, empty ones left out
fn lines(o: &Out) -> Vec<&str> {
    o.output.lines().filter(|l| !l.is_empty()).collect()
}

const PTY: &str = "import pty, sys; sys.exit(pty.spawn(sys.argv[1:]) >> 8)";

#[test]
fn machine_add_list_remove_a_name_and_an_ssh_target_checked_for_pulsar_over_ssh_first() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    let o = t.pulsar(&["machine", "add", "magnetar", "nick@magnetar"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.starts_with("added magnetar (nick@magnetar): pulsar "), "{}", o.output);
    let re = regex::Regex::new(r"^nick@magnetar\|tty=0\|.*--version").unwrap();
    assert!(text(t.p("SSH_LOG")).lines().any(|l| re.is_match(l)), "{}", text(t.p("SSH_LOG")));
    t.ok(t.pulsar(&["machine", "add", "box", "other"]));
    t.ok(t.pulsar(&["machine", "add", "magnetar", "nick@10.0.0.5"]));
    let o = t.pulsar(&["machine", "list", "--json"]);
    assert_eq!(o.output, r#"[{"name":"box","target":"other"},{"name":"magnetar","target":"nick@10.0.0.5"}]"#);
    let o = t.pulsar(&["machine", "add", "gone", "down"]);
    assert!(o.status != 0);
    assert!(like("*could not reach Pulsar on down*No route to host*", &o.output), "{}", o.output);
    for bad in ["local", "Big", "-x", "a b"] {
        let o = t.pulsar(&["machine", "add", bad, "x"]);
        assert!(o.status != 0, "took the name '{bad}'");
    }
    let o = t.pulsar(&["machine", "add", "ok", "-oProxyCommand=evil"]);
    assert!(o.status != 0, "took an option as the target");
    t.ok(t.pulsar(&["machine", "remove", "box"]));
    let o = t.pulsar(&["machine", "list", "--json"]);
    assert_eq!(t.jq(r#"[.[].name] | join(",")"#, &o.output), "magnetar");
    assert!(t.pulsar(&["machine", "remove", "nope"]).status != 0);
}

#[test]
fn machine_add_a_lan_address_is_kept_as_the_machines_local_name_once_that_answers_with_the_same_key() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    let far = t.tmp.join("far");
    write_exec(
        &far,
        "#!/bin/sh\ncase \"$*\" in *addresses*) echo '[\"192.168.1.143\",\"talos.local\",\"100.64.0.4\"]' ;; *) echo pulsar 1 ;; esac\n",
    );
    let add = |t: &Ctx, target: &str| {
        let o = t.pulsar_envs(&[("PULSAR_REMOTE_CLI", s(&far))], &["machine", "add", "talos", target]);
        assert_eq!(o.status, 0, "{}", o.output);
        t.jq(".[] | .target", &t.pulsar(&["machine", "list", "--json"]).output)
    };
    // the name has another key, or doesn't answer: the address stays
    let r = t.p("REMOTES");
    write(r.join("otherkey"), "");
    assert_eq!(add(&t, "n@192.168.1.143"), "n@192.168.1.143");
    std::fs::remove_file(r.join("otherkey")).unwrap();
    write(r.join("n@talos.local.err"), "Host key verification failed.\n");
    assert_eq!(add(&t, "n@192.168.1.143"), "n@192.168.1.143");
    std::fs::remove_file(r.join("n@talos.local.err")).unwrap();
    truncate(opts(&t));
    assert_eq!(add(&t, "n@192.168.1.143"), "n@talos.local");
    let said = text(opts(&t));
    assert!(said.contains(" StrictHostKeyChecking=yes HostName=talos.local HostKeyAlias=192.168.1.143 "), "{said}");
    // the same machine at its next lease is the same entry
    assert_eq!(add(&t, "n@192.168.1.145"), "n@talos.local");
    // a name, or an address that is no LAN's, is used as given
    assert_eq!(add(&t, "n@box"), "n@box");
    assert_eq!(add(&t, "n@100.64.0.4"), "n@100.64.0.4");
}

#[test]
fn machine_sessions_every_machines_sessions_each_marked_with_its_machine_one_thats_down_is_said_not_fatal() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "a", "ta"]));
    t.ok(t.pulsar(&["machine", "add", "b", "tb"]));
    let machines = t.p("HOME").join(".config/pulsar/machines");
    append_to(&machines, "down\tdown\n");
    let r = t.p("REMOTES");
    write(r.join("ta/sessions/train.session"), "agent=claude\ndir=/home/x/my proj\n");
    write(r.join("tb/sessions/fix.session"), "agent=codex\ndir=/srv/y\ntitle=Two words\n");
    let o = t.pulsar(&["machine", "sessions", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(
        t.jqc("[.sessions[] | [.machine, .name, .agent, .dir, .state]]", &o.output),
        r#"[["a","train","claude","/home/x/my proj","ended"],["b","fix","codex","/srv/y","ended"]]"#,
        "{}",
        o.output
    );
    assert_eq!(t.jqc("[.machines[] | [.name, .ok]]", &o.output), r#"[["a",true],["b",true],["down",false]]"#, "{}", o.output);
    assert!(t.jq(".machines[2].error", &o.output).contains("No route to host"), "{}", o.output);
    // no machines: nothing to say, still JSON
    std::fs::remove_file(&machines).unwrap();
    let o = t.pulsar(&["machine", "sessions", "--json"]);
    assert!(
        o.output == r#"{"machines": [], "sessions": []}"# || t.jqc(".", &o.output) == r#"{"machines":[],"sessions":[]}"#,
        "{}",
        o.output
    );
}

#[test]
fn machine_exec_only_pulsar_agent_on_the_far_side_words_passed_through_as_written_the_apps_view_and_json_along() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "a", "ta"]));
    let w = t.p("REMOTES").join("ta/sessions/w.session");
    write(&w, "agent=claude\ndir=/srv/x\n");
    let title = r#"it; rm -rf ~ $(x) "q""#;
    let o = t.pulsar(&["machine", "exec", "a", "--", "agent", "sessions", "--title", "w", title]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has_line(&read(&w), &format!("title={title}")), "{}", read(&w));
    let o = t.pulsar(&["machine", "exec", "a", "--", "agent", "sessions", "--json"]);
    assert_eq!(t.jq(".[0].title", &o.output), title, "{}", o.output);
    // --json before the --, where this CLI reads it, goes along too
    let o = t.pulsar(&["--json", "machine", "exec", "a", "--", "agent", "sessions"]);
    assert_eq!(t.jq(".[0].name", &o.output), "w", "{}", o.output);
    let log = t.p("SSH_LOG");
    let exec = ["machine", "exec", "a", "--", "agent", "sessions", "--json"];
    let o = t.pulsar_envs(&[("PULSAR_AGENT_VIEW", "1")], &exec);
    assert!(text(&log).contains("env 'PULSAR_AGENT_VIEW=1' 'PULSAR_AGENT_VIEW_MOUSE=on' "), "{}", text(&log));
    // that CLI takes the wheel keys, and says so; an app that sends them
    // asks for the view's mouse off
    assert_eq!(t.jq(".[0].view_wheel", &o.output), "keys", "{}", o.output);
    truncate(&log);
    t.pulsar_envs(&[("PULSAR_AGENT_VIEW", "1"), ("PULSAR_AGENT_VIEW_WHEEL", "keys")], &exec);
    assert!(text(&log).contains("env 'PULSAR_AGENT_VIEW=1' 'PULSAR_AGENT_VIEW_MOUSE=off' "), "{}", text(&log));
    truncate(&log);
    t.pulsar_envs(&[("PULSAR_AGENT_VIEW", "1"), ("PULSAR_AGENT_VIEW_WHEEL", "other")], &exec);
    assert!(text(&log).contains("env 'PULSAR_AGENT_VIEW=1' 'PULSAR_AGENT_VIEW_MOUSE=on' "), "{}", text(&log));
    // the view's tag goes along; one that isn't a plain word doesn't
    truncate(&log);
    t.pulsar_envs(&[("PULSAR_AGENT_VIEW", "1"), ("PULSAR_AGENT_VIEW_TAG", "a1b2v3")], &exec);
    assert!(text(&log).contains("'PULSAR_AGENT_VIEW_MOUSE=on' 'PULSAR_AGENT_VIEW_TAG=a1b2v3' "), "{}", text(&log));
    truncate(&log);
    t.pulsar_envs(&[("PULSAR_AGENT_VIEW", "1"), ("PULSAR_AGENT_VIEW_TAG", "x;id")], &exec);
    assert!(!text(&log).contains("VIEW_TAG"), "{}", text(&log));
    for bad in [
        "-- sh -c id",
        "-- doctor",
        "agent sessions",
        "--",
        "-- agent sandbox off",
        "-- agent run claude --no-sandbox",
        "-- agent disk --delete /x",
        "-- agent",
    ] {
        let mut a = vec!["machine", "exec", "a"];
        a.extend(bad.split_whitespace());
        assert!(t.pulsar(&a).status != 0, "ran: {bad}");
    }
    assert!(t.pulsar(&["machine", "exec", "nope", "--", "agent", "sessions"]).status != 0);
}

#[test]
fn machine_connections_one_per_machine_kept_until_it_breaks_with_a_keepalive_in_the_users_runtime_folder_only() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "a", "ta"]));
    let o = text(opts(&t)).lines().next().unwrap_or("").to_string();
    let run = t.p("RUN");
    assert!(o.contains(" ControlPersist=yes "), "{o}");
    assert!(o.contains(" ServerAliveInterval=15 "), "{o}");
    assert!(o.contains(&format!(" ControlPath={}/pulsar/ssh-%C ", run.display())), "{o}");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(run.join("pulsar")).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o700, "the sockets' folder is open to others");
    // nowhere private to keep it: not shared at all, never in /tmp
    t.ok(t.pulsar_envs(&[("XDG_RUNTIME_DIR", "/dev/null/none")], &["machine", "add", "b", "tb"]));
    let o = text(opts(&t)).lines().last().unwrap_or("").to_string();
    assert!(o.contains(" ControlPath=none "), "{o}");
    assert!(!o.contains("ControlPersist"), "{o}");
}

#[test]
fn machine_connections_git_goes_over_the_same_one_with_the_same_keepalive() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "a", "ta"]));
    let p = t.p("HOME").join("p");
    t.ok(t.git(&["init", "-q", s(&p)]));
    t.ok(t.git(&["-C", s(&p), "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "one"]));
    truncate(opts(&t));
    let _ = t.pulsar(&["machine", "job", "a", "--name", "j", "--dir", s(&p), "--", "true"]);
    let all = text(opts(&t));
    let o: Vec<&str> = all.lines().filter(|l| l.contains("git-receive-pack")).collect();
    assert!(!o.is_empty(), "{all}");
    let o = o.join("\n");
    assert!(o.contains(" ControlPersist=yes "), "{o}");
    assert!(o.contains(" ServerAliveInterval=15 "), "{o}");
    assert!(o.contains(&format!(" ControlPath={}/pulsar/ssh-%C ", t.p("RUN").display())), "{o}");
}

#[test]
fn machine_no_connect_an_open_connection_or_nothing_and_never_the_key() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "a", "ta"]));
    std::fs::remove_file(t.p("REMOTES").join("ta.open")).unwrap();
    truncate(t.p("SSH_LOG").with_extension("log.connects"));
    truncate(t.p("SSH_LOG"));
    let o = t.pulsar(&["machine", "--no-connect", "exec", "a", "--", "agent", "sessions"]);
    assert_eq!(o.status, 255, "{} {}", o.status, o.output);
    assert!(o.output.contains("no open connection to ta"), "{}", o.output);
    let o = t.pulsar(&["machine", "--no-connect", "shell", "a"]);
    assert_eq!(o.status, 255, "{} {}", o.status, o.output);
    let o = t.pulsar(&["machine", "--no-connect", "sessions", "--json"]);
    assert_eq!(t.jq(".machines[0].why", &o.output), "closed", "{}", o.output);
    assert_eq!(connects(&t), 0, "it connected");
    assert!(text(t.p("SSH_LOG")).is_empty(), "{}", text(t.p("SSH_LOG")));
    truncate(t.p("REMOTES").join("ta.open"));
    truncate(opts(&t));
    let o = t.pulsar(&["machine", "--no-connect", "exec", "a", "--", "agent", "sessions", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    // ssh takes the first of each option, and has these for the one it makes
    // itself when the shared one is out of room
    let o = text_of(opts(&t));
    assert!(o.starts_with("ta| ControlMaster=no IdentityAgent=none PubkeyAuthentication=no "), "{o}");
}

#[test]
fn machine_sessions_a_refused_key_a_machine_away_and_a_closed_connection_are_told_apart() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    let machines = t.p("HOME").join(".config/pulsar/machines");
    for m in ["cancel", "quit", "nokey", "many", "away", "reset"] {
        append_to(&machines, &format!("{m}\t{m}\n"));
    }
    let r = t.p("REMOTES");
    // as OpenSSH 10.5 prints them
    write(r.join("cancel.err"), "sign_and_send_pubkey: signing failed for ED25519 \"k.pub\" from agent: agent refused operation\nConnection closed by 10.0.0.2 port 22\n");
    write(r.join("quit.err"), "sign_and_send_pubkey: signing failed for ED25519 \"k.pub\" from agent: communication with agent failed\nConnection reset by 10.0.0.2 port 22\n");
    write(r.join("nokey.err"), "n@nokey: Permission denied (publickey).\n");
    write(r.join("many.err"), "Received disconnect from 10.0.0.2 port 22:2: Too many authentication failures\n");
    write(r.join("away.err"), "ssh: connect to host away port 22: Connection timed out\n");
    write(r.join("reset.err"), "kex_exchange_identification: read: Connection reset by peer\n");
    let o = t.pulsar(&["machine", "sessions", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(
        t.jqc("[.machines[].why]", &o.output),
        r#"["refused","refused","refused","refused","unreachable","unreachable"]"#,
        "{}",
        o.output
    );
    // held: not asked again, while the others still are
    let cf = t.p("SSH_LOG").with_extension("log.connects");
    truncate(&cf);
    let o = t.pulsar(&["machine", "sessions", "--json", "--hold", "cancel", "--hold", "quit", "--hold", "nokey", "--hold", "many"]);
    let mut c: Vec<String> = text(&cf).lines().map(String::from).collect();
    c.sort();
    assert_eq!(c.join(","), "away,reset", "{}", text(&cf));
    assert_eq!(
        t.jqc("[.machines[].why]", &o.output),
        r#"["closed","closed","closed","closed","unreachable","unreachable"]"#,
        "{}",
        o.output
    );
    assert!(t.pulsar(&["machine", "sessions", "--nope"]).status != 0, "took --nope");
}

#[test]
fn machine_sessions_an_open_connection_is_only_used_and_only_sshs_own_failure_is_a_refused_key() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "a", "ta"]));
    truncate(opts(&t));
    let far = t.tmp.join("far");
    write_exec(&far, "#!/bin/sh\necho \"cat: x: Permission denied (os error 13)\" >&2\nexit 1\n");
    let o = t.pulsar_envs(&[("PULSAR_REMOTE_CLI", s(&far))], &["machine", "sessions", "--json"]);
    assert_eq!(t.jq(".machines[0].why", &o.output), "failed", "{}", o.output);
    let o2 = text(opts(&t));
    assert!(o2.contains(" IdentityAgent=none "), "{o2}");
    std::fs::remove_file(t.p("REMOTES").join("ta.open")).unwrap();
    let o = t.pulsar_envs(&[("PULSAR_REMOTE_CLI", s(&far))], &["machine", "sessions", "--json"]);
    assert_eq!(t.jq(".machines[0].why", &o.output), "failed", "{}", o.output);
}

#[test]
fn machine_sessions_a_connection_with_no_room_for_another_session_is_full_not_closed_or_a_refused_key() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "a", "ta"]));
    truncate(t.p("REMOTES").join("ta.full"));
    let o = t.pulsar(&["machine", "sessions", "--json"]);
    assert_eq!(t.jq(".machines[0].why", &o.output), "full", "{}", o.output);
    let o = t.pulsar(&["machine", "--no-connect", "exec", "a", "--", "agent", "sessions"]);
    assert_eq!(o.status, 255, "{} {}", o.status, o.output);
    assert!(o.output.contains("the connection to ta is full: close a terminal"), "{}", o.output);
}

#[test]
fn machine_remove_and_add_with_a_new_target_end_the_connection_unless_another_machine_has_it() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    let r = t.p("REMOTES");
    t.ok(t.pulsar(&["machine", "add", "a", "ta"]));
    t.ok(t.pulsar(&["machine", "add", "b", "ta"]));
    assert!(exists(r.join("ta.open")), "adding a second closed it");
    t.ok(t.pulsar(&["machine", "remove", "a"]));
    assert!(exists(r.join("ta.open")), "closed the one b uses");
    t.ok(t.pulsar(&["machine", "add", "b", "tb"]));
    assert!(!exists(r.join("ta.open")), "kept the old target's open");
    t.ok(t.pulsar(&["machine", "remove", "b"]));
    assert!(!exists(r.join("tb.open")), "kept the removed machine's open");
}

#[test]
fn machine_check_each_machines_pulsar_release_and_its_installed_agents_or_why_it_cant_be_reached() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "a", "ta"]));
    append_to(t.p("HOME").join(".config/pulsar/machines"), "down\tdown\n");
    let o = t.pulsar(&["machine", "check", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.jq(r#".[0] | [.name, .reachable, .release] | join(",")"#, &o.output), "a,true,26.9.1", "{}", o.output);
    assert_eq!(t.jq(".[0].agents | type", &o.output), "array");
    assert_eq!(t.jq(r#".[1] | [.name, .reachable] | join(",")"#, &o.output), "down,false", "{}", o.output);
    assert!(t.jq(".[1].error", &o.output).contains("No route to host"));
}

#[test]
fn machine_job_your_work_as_it_stands_to_the_same_project_there_run_in_a_worktree_wait_gives_its_end_and_status() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    if !needs_tmux(&t) {
        return;
    }
    t.ok(t.pulsar(&["machine", "add", "box", "box"]));
    handoff_repo(&mut t);
    let r = t.p("REMOTES");
    let o = t.pulsar(&["machine", "job", "box", "--name", "j1", "--", "sh", "-c", "cat README new.txt; exit 3"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, format!("j1 is running on box in {}/box/proj/.worktrees/job-j1", r.display()));
    let o = t.pulsar(&["machine", "exec", "box", "--", "job", "wait", "j1"]);
    kill_server(&t, "jobs-box");
    assert_eq!(o.status, 3, "{} {}", o.status, o.output);
    // no terminal asked for when there is none here
    assert!(!text(t.p("SSH_LOG")).contains("tty=1"), "{}", text(t.p("SSH_LOG")));
    assert_eq!(o.output, "first\nchanged\nnew");
    // there: its own branch, the uncommitted work as one commit on top of yours
    let far = r.join("box/proj");
    let o2 = t.git(&["-C", s(&far), "log", "--format=%s", "job-j1"]);
    assert_eq!(o2.output.lines().collect::<Vec<_>>().join("|"), "Work in progress, handed to box by Pulsar|first");
    // here: as it was
    let st = t.git(&["status", "--short"]).output;
    assert_eq!(st.lines().collect::<Vec<_>>().join(" "), " M README ?? new.txt", "{st}");
    assert_eq!(t.git(&["log", "--oneline"]).output.lines().count(), 1);
    // the same name again, for other work, is a branch that's there already
    // (the same work in the same second is the same commit, and nothing to refuse)
    append_to(t.p("HOME").join("proj/README"), "more\n");
    let o = t.pulsar(&["machine", "job", "box", "--name", "j1", "--", "true"]);
    assert!(o.status != 0 && o.output.contains("box has a branch job-j1 already"), "{}", o.output);
    assert!(t.pulsar(&["machine", "job", "box", "--name", "a b", "--", "true"]).status != 0);
    assert!(t.pulsar(&["machine", "job", "box", "--notify", "x;y", "--", "true"]).status != 0);
    let o = t.pulsar(&["machine", "exec", "box", "--", "job", "run", "--", "true"]);
    kill_server(&t, "jobs-box");
    assert!(o.status != 0, "exec ran a job");
    // a project outside your home has no place there
    let out = t.tmp.join("outside");
    mkdir(&out);
    t.cd(&out);
    t.ok(t.git(&["init", "-q"]));
    t.ok(t.git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"]));
    let o = t.pulsar(&["machine", "job", "box", "--", "true"]);
    assert!(o.status != 0 && o.output.contains("is not under your home"), "{}", o.output);
}

#[test]
fn machine_job_notify_a_job_here_waits_on_that_one_and_how_it_ends_reaches_the_session_here() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    if !needs_tmux(&t) {
        return;
    }
    t.set("PULSAR_JOB_POLL", "0.2");
    let here = t.tmp.join("here");
    mkdir(&here);
    t.ok(t.pulsar(&["machine", "add", "box", "box"]));
    handoff_repo(&mut t);
    // a session here, on a server of its own (the far side's are its own too)
    let id = std::process::id();
    let (hs, hj) = (format!("here-{id}"), format!("herejobs-{id}"));
    write(here.join("me.session"), &format!("agent=codex\ndir={}\n", t.p("HOME").display()));
    t.ok(t.run(t.tool("tmux"), &["-L", &hs, "new-session", "-d", "-s", "me", "-x", "100", "-y", "20", "cat > /dev/null"]));
    let jobs = here.join("jobs");
    let o = t.pulsar_envs(
        &[
            ("PULSAR_AGENT_SESSIONS", s(&here)),
            ("PULSAR_AGENT_TMUX_SOCKET", &hs),
            ("PULSAR_JOB_TMUX_SOCKET", &hj),
            ("PULSAR_JOBS", s(&jobs)),
        ],
        &["machine", "job", "box", "--name", "t1", "--notify", "me", "--", "sh", "-c", "echo \"loss 0.412\""],
    );
    if !(o.status == 0 && o.output.ends_with("me hears how it ends")) {
        kill_server(&t, &hs);
        panic!("{}", o.output);
    }
    let log = here.join("messages.log");
    for _ in 0..50 {
        if text(&log).contains(r#""to":"me""#) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let list = t.pulsar_envs(&[("PULSAR_JOBS", s(&jobs)), ("PULSAR_JOB_TMUX_SOCKET", &hj)], &["job", "list", "--json"]);
    let cmd = t.jq(r#".[0] | "\(.name) \(.command)""#, &list.output);
    kill_server(&t, &hs);
    kill_server(&t, &hj);
    kill_server(&t, "jobs-box");
    assert!(cmd.starts_with("box-t1 ") && cmd.ends_with(" machine wait box t1"), "{cmd}");
    // staged for it, from the job here
    let jqf = |f: &str| t.bash(r#"jq -r "$1" "$2""#, &[f, s(&log)]).output;
    assert_eq!(jqf(r#"select(.to == "me") | .job"#), "box-t1", "{}", text(&log));
    assert!(
        jqf(r#"select(.to == "me") | .text"#).starts_with("The job box-t1 finished. Its last lines:\nloss 0.412"),
        "{}",
        text(&log)
    );
}

#[test]
fn machine_run_the_work_to_a_branch_named_for_the_session_there_and_the_agent_started_on_it_in_a_worktree_detached() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "box", "box"]));
    handoff_repo(&mut t);
    // the far side's CLI, with agent run stood in for
    let far = t.tmp.join("far");
    let flog = t.tmp.join("far.log");
    write_exec(
        &far,
        &format!(
            "#!/bin/bash\ncase \"$1 $2\" in \"agent run\"|\"agent stage\") printf '%s\\n' \"$*\" >> \"{}\"; exit 0 ;; esac\nexec \"{}\" \"$@\"\n",
            flog.display(),
            t.pulsar.display()
        ),
    );
    let fv = [("PULSAR_REMOTE_CLI", s(&far))];
    let proj = format!("{}/box/proj", t.p("REMOTES").display());
    let cli = t.pulsar.to_str().unwrap().to_string();
    // you, at a terminal: it starts on your prompt
    let o = run_with(
        &t,
        &fv,
        t.tool("python3"),
        &["-c", PTY, &cli, "machine", "run", "box", "claude", "--name", "s1", "--prompt", "train it", "--sandbox"],
    );
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(lines(&o)[0].starts_with("s1 is running on box, on its branch s1 (your work as of "), "{}", o.output);
    assert_eq!(text_of(&flog), format!("agent run claude --tmux s1 --new --dir {proj} --worktree --sandbox --prompt train it"));
    assert_eq!(t.git(&["-C", &proj, "show", "s1:new.txt"]).output, "new");
    // never with a terminal: it starts there and stays
    assert!(!text(t.p("SSH_LOG")).contains("tty=1"), "{}", text(t.p("SSH_LOG")));
    // a name from the prompt when none is given
    truncate(&flog);
    t.pulsar_envs(&fv, &["machine", "run", "box", "claude", "--prompt", "Train the model now please"]);
    let re = regex::Regex::new(r"^agent run claude --tmux train-the-model-[0-9]{4} --new").unwrap();
    assert!(re.is_match(&text_of(&flog)), "{}", text_of(&flog));
    // asked by an agent's session (its MCP server's machine_run, or its shell): that
    // agent's prompt isn't sent; the session starts idle with it staged there
    truncate(&flog);
    let rec = t.tmp.join("rec/me.session");
    let o = t.pulsar_envs(
        &[("PULSAR_SESSION_RECORD", s(&rec)), ("PULSAR_REMOTE_CLI", s(&far))],
        &["machine", "run", "box", "claude", "--name", "s2", "--prompt", "train it"],
    );
    assert!(o.status == 0 && o.output.contains("its first message is staged there, not sent"), "{}", o.output);
    let fl = text_of(&flog);
    let fl: Vec<&str> = fl.lines().collect();
    assert_eq!(fl.first().copied().unwrap_or(""), format!("agent run claude --tmux s2 --new --dir {proj} --worktree"), "{fl:?}");
    let l2 = fl.get(1).copied().unwrap_or("");
    assert!(l2.starts_with("agent stage s2 --from me@") && l2.ends_with(" -- train it"), "{fl:?}");
    // nothing says which session asked, and no terminal (an agent whose session
    // can't be told): staged all the same, from no name; and --stage stages at a terminal too
    truncate(&flog);
    let o = t.pulsar_envs(&fv, &["machine", "run", "box", "claude", "--name", "s3", "--prompt", "train it"]);
    assert!(o.status == 0 && o.output.contains("its first message is staged there, not sent"), "{}", o.output);
    let o = run_with(
        &t,
        &fv,
        t.tool("python3"),
        &["-c", PTY, &cli, "machine", "run", "box", "claude", "--name", "s4", "--stage", "--prompt", "train it"],
    );
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(
        text_of(&flog),
        format!(
            "agent run claude --tmux s3 --new --dir {proj} --worktree\nagent stage s3 -- train it\nagent run claude --tmux s4 --new --dir {proj} --worktree\nagent stage s4 -- train it"
        )
    );
    // a prompt that reads like one of pulsar's own options is still the prompt
    truncate(&flog);
    let o = t.pulsar_envs(&fv, &["machine", "run", "box", "claude", "--name", "s5", "--prompt", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(text_of(&flog).lines().nth(1).unwrap_or(""), "agent stage s5 -- --json", "{}", text_of(&flog));
    assert!(t.pulsar(&["machine", "run", "box", "-x"]).status != 0);
    // outside a repository, or one outside your home: said, nothing sent
    let plain = t.p("HOME").join("plain");
    mkdir(&plain);
    t.cd(&plain);
    let o = t.pulsar(&["machine", "run", "box", "claude"]);
    assert!(o.status != 0 && o.output.contains("not in a git repository"), "{}", o.output);
}

#[test]
fn machine_fetch_a_sessions_branch_there_its_uncommitted_work_on_top_as_machine_session_here_your_checkout_left_alone() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "box", "box"]));
    handoff_repo(&mut t);
    let cli = t.pulsar.to_str().unwrap().to_string();
    let _ = t.pulsar_envs(&[("PULSAR_REMOTE_CLI", &cli)], &["machine", "job", "box", "--name", "seed", "--", "true"]);
    kill_server(&t, "jobs-box");
    // a session there, in a worktree on its branch, that committed once and left a file
    let far = t.p("REMOTES").join("box/proj");
    let wt = far.join(".worktrees/s1");
    t.ok(t.git(&["-C", s(&far), "worktree", "add", "-q", "-b", "s1", s(&wt), "job-seed"]));
    write(wt.join("result.txt"), "trained\n");
    t.ok(t.git(&["-C", s(&wt), "add", "result.txt"]));
    t.ok(t.git(&["-C", s(&wt), "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "done there"]));
    write(wt.join("later.txt"), "later\n");
    write(t.p("REMOTES").join("box/sessions/s1.session"), &format!("agent=claude\ndir={}\n", wt.display()));
    let o = t.pulsar(&["machine", "fetch", "box", "s1"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(lines(&o)[0], "fetched box/s1: 3 commit(s) your HEAD does not have", "{}", o.output);
    let log = t.git(&["log", "--format=%s", "HEAD..box/s1"]).output;
    assert_eq!(
        log.lines().collect::<Vec<_>>().join("|"),
        "Work in progress in s1, fetched by Pulsar|done there|Work in progress, handed to box by Pulsar"
    );
    assert_eq!(t.git(&["show", "box/s1:later.txt"]).output, "later");
    let st = t.git(&["status", "--short"]).output;
    assert_eq!(st.lines().collect::<Vec<_>>().join(" "), " M README ?? new.txt", "{st}");
    // its worktree there is as the agent left it
    assert_eq!(t.git(&["-C", s(&wt), "status", "--short"]).output, "?? later.txt");
    // nothing uncommitted there: its branch as it is, no empty commit on top
    t.ok(t.git(&["-C", s(&wt), "add", "later.txt"]));
    t.ok(t.git(&["-C", s(&wt), "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "and later"]));
    t.ok(t.pulsar(&["machine", "fetch", "box", "s1"]));
    assert_eq!(t.git(&["log", "-1", "--format=%s", "box/s1"]).output, "and later", "{}", t.git(&["log", "-2", "--format=%s", "box/s1"]).output);
    let o = t.pulsar(&["machine", "fetch", "box", "nope"]);
    assert!(o.status != 0 && o.output.contains("no session called nope"), "{}", o.output);
    assert!(t.pulsar(&["machine", "fetch", "box", "-x"]).status != 0);
}

#[test]
fn machine_receive_only_a_path_under_home_never_over_a_folder_that_isnt_a_repository() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    for bad in ["/etc", "../x", "a/../../b", "-x", ""] {
        assert!(t.pulsar(&["machine", "receive", bad]).status != 0, "took '{bad}'");
    }
    let home = t.p("HOME");
    write(home.join("full/f"), "x\n");
    let o = t.pulsar(&["machine", "receive", "full"]);
    assert!(o.status != 0 && o.output.contains("isn't a git repository"), "{}", o.output);
    let o = t.pulsar(&["machine", "receive", "fresh/one"]);
    assert!(o.output == format!("{}/fresh/one", home.display()) && home.join("fresh/one/.git").is_dir(), "{}", o.output);
    let o = t.pulsar(&["machine", "receive", "fresh/one", "--checkout", "nope"]);
    assert!(o.status != 0 && o.output.contains("no branch nope"), "{}", o.output);
    assert!(t.pulsar(&["machine", "receive", "fresh/one", "--checkout", "-b"]).status != 0);
}

#[test]
fn agent_send_session_machine_staged_through_that_machines_own_agent_stage_from_you_this_machine_logged_here_too_never_to_an_older_pulsar(
) {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    if !needs_tmux(&t) {
        return;
    }
    let far_tmux = format!("far-{}", std::process::id());
    let here = t.tmp.join("here");
    t.set("FAR_TMUX", &far_tmux);
    t.setp("PULSAR_AGENT_SESSIONS", &here);
    let boxs = t.p("REMOTES").join("box/sessions");
    mkdir(&here);
    mkdir(&boxs);
    t.ok(t.pulsar(&["machine", "add", "box", "box"]));
    write(boxs.join("a.session"), &format!("agent=codex\ndir={}/box\n", t.p("REMOTES").display()));
    let pane = ["-L", far_tmux.as_str(), "new-session", "-d", "-s", "a", "-x", "100", "-y", "20", "cat > /dev/null"];
    t.ok(t.run(t.tool("tmux"), &pane));
    let o = t.pulsar(&["agent", "send", "a@box", "--from", "me", "the run finished"]);
    kill_server(&t, &far_tmux);
    assert!(o.status == 0 && o.output.starts_with("staged for a "), "{}", o.output);
    let me = t.bash("hostname -s | tr '[:upper:]' '[:lower:]'", &[]).output;
    let farlog = boxs.join("messages.log");
    let herelog = here.join("messages.log");
    let jqf = |f: &str, p: &Path| t.bash(r#"jq -r "$1" "$2""#, &[f, s(p)]).output;
    assert_eq!(jqf(r#""\(.from)|\(.text)""#, &farlog), format!("me@{me}|the run finished"), "{}", text(&farlog));
    assert_eq!(jqf(r#""\(.from)>\(.to)""#, &herelog), "me>a@box", "{}", text(&herelog));
    // logged here under the id it has there, so the Inbox lists it as sent
    assert_eq!(jqf(".id", &herelog), jqf(".id", &farlog), "{}", text(&herelog));
    let o = t.pulsar_envs(&[("JSON", "1")], &["--json", "agent", "inbox", "--everyone"]);
    assert_eq!(t.jq(r#".[] | "\(.to) \(.read)""#, &o.output), "a@box true", "{}", o.output);
    let log = text(t.p("SSH_LOG"));
    assert!(log.lines().any(|l| l.starts_with("box|tty=0|") && l.contains(" agent stage a --from me@")), "{log}");
    // a line break and an é reach the far side as written, through any login
    // shell (the stub runs dash where there is one): what goes is base64
    truncate(&farlog);
    t.ok(t.run(t.tool("tmux"), &pane));
    let o = t.pulsar(&["agent", "send", "a@box", "--from", "me", "two\nlines é"]);
    kill_server(&t, &far_tmux);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(jqf(".text", &farlog), "two\nlines é", "{}", text(&farlog));
    let last = text(opts(&t)).lines().last().unwrap_or("").to_string();
    let re = regex::Regex::new(r#"\|bash -c "\$\(printf %s [A-Za-z0-9+/=]+ \| base64 -d\)"$"#).unwrap();
    assert!(re.is_match(&last), "{last}");
    // an older Pulsar there has no agent stage, and its send typed messages in: refused, not sent
    let old = t.tmp.join("old");
    write_exec(&old, "#!/bin/sh\necho \"pulsar: unknown agent command: $2 (see: pulsar agent --help)\" >&2; exit 1\n");
    let o = t.pulsar_envs(&[("PULSAR_REMOTE_CLI", s(&old))], &["agent", "send", "a@box", "--from", "me", "x"]);
    assert!(o.status != 0 && o.output.contains("box runs an older Pulsar"), "{}", o.output);
    // one that didn't get there isn't logged here as sent (the two above are)
    assert_eq!(text(&herelog).lines().filter(|l| !l.is_empty()).count(), 2, "{}", text(&herelog));
    for bad in ["a@Box", "a b@box", "@box", "a@", "a@-o", "-h@box"] {
        assert!(t.pulsar(&["agent", "send", bad, "--from", "me", "x"]).status != 0, "took {bad}");
    }
    assert!(t.pulsar(&["agent", "send", "a@box", "--from", "m;e", "x"]).status != 0, "took a bad --from");
    let o = t.pulsar(&["agent", "send", "a@nowhere", "--from", "me", "x"]);
    assert!(o.status != 0 && o.output.contains("no machine called nowhere"), "{}", o.output);
}

#[test]
fn machine_announce_off_unless_turned_on_a_user_service_what_it_publishes_discover_lists_whos_announcing() {
    let mut t = Ctx::setup();
    if t.is_root() {
        pulsar_tests::skip("a user's service");
        return;
    }
    let log = t.tmp.join("calls");
    let machines = t.tmp.join("machines");
    t.setp("LOG", &log);
    t.setp("PULSAR_MACHINES", &machines);
    write_exec(
        t.stub.join("systemctl"),
        r#"#!/bin/sh
echo "systemctl $*" >> "$LOG"
case "$*" in *is-active*pulsar-announce*) [ -f "$LOG.on" ] ;; *enable*) touch "$LOG.on" ;; *disable*) rm -f "$LOG.on" ;; *is-active*sshd*) exit 0 ;; esac
"#,
    );
    write_exec(t.stub.join("avahi-publish"), "#!/bin/sh\necho \"avahi-publish $*\" >> \"$LOG\"\n");
    write_exec(
        t.stub.join("avahi-browse"),
        r#"#!/bin/sh
echo '=;e1;IPv6;Pulsar on desk;_pulsar._tcp;local;desk.local;fe80::1;22;"user=nick" "host=desk" "release=26.11.2" "ssh=on"'
echo '=;e1;IPv4;Pulsar on desk;_pulsar._tcp;local;desk.local;10.0.0.5;22;"user=nick" "host=desk" "release=26.11.2" "ssh=on"'
echo '=;e1;IPv4;Pulsar on lap;_pulsar._tcp;local;lap.local;10.0.0.6;22;"user=n" "host=lap" "release=26.11.1" "ssh=off"'
"#,
    );
    let o = t.pulsar(&["--json", "machine", "announce"]);
    assert_eq!(o.output, r#"{"announce":"off"}"#);
    t.ok(t.pulsar(&["machine", "announce", "on"]));
    assert!(has_line(&text(&log), "systemctl --user enable --now pulsar-announce.service"), "{}", text(&log));
    assert_eq!(t.pulsar(&["--json", "machine", "announce"]).output, r#"{"announce":"on"}"#);
    t.ok(t.pulsar(&["machine", "announce", "off"]));
    assert!(has_line(&text(&log), "systemctl --user disable --now pulsar-announce.service"), "{}", text(&log));
    assert!(t.pulsar(&["machine", "announce", "maybe"]).status != 0);
    // what the service publishes: who, which machine, its release, whether SSH is on
    t.ok(t.pulsar(&["machine", "announce", "--run"]));
    let me = t.run(t.tool("id"), &["-un"]).output;
    let re = regex::Regex::new(&format!(
        "^avahi-publish -s Pulsar on .* _pulsar._tcp 22 user={} host=.* release=.* ssh=on$",
        regex::escape(&me)
    ))
    .unwrap();
    assert!(text(&log).lines().any(|l| re.is_match(l)), "{}", text(&log));
    // discover: one per machine, IPv4 first; added or not
    write(&machines, "desk\tnick@desk.local\n");
    let o = t.pulsar(&["--json", "machine", "discover"]);
    assert_eq!(
        t.jqc("map([.name, .target, .address, .release, .ssh, .added])", &o.output),
        r#"[["desk","nick@desk.local","10.0.0.5","26.11.2",true,true],["lap","n@lap.local","10.0.0.6","26.11.1",false,false]]"#,
        "{}",
        o.output
    );
    let o = t.pulsar(&["machine", "discover"]);
    assert!(like("*lap *pulsar machine add lap n@lap.local*", &o.output), "{}", o.output);
    // the image ships the service, not enabled
    let unit = read(t.dir.join("../system_files/usr/lib/systemd/user/pulsar-announce.service"));
    assert!(has_line(&unit, "ExecStart=/usr/bin/pulsar machine announce --run"));
}

#[test]
fn machine_wait_a_connection_that_drops_is_waited_out_the_jobs_own_end_is_the_result() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.set("PULSAR_MACHINE_RETRY", "0");
    t.ok(t.pulsar(&["machine", "add", "box", "box"]));
    // the far side: ssh fails twice (255), then the job's answer, exit 4
    let real = t.tmp.join("ssh");
    let n = t.tmp.join("n");
    write(&n, "0\n");
    let flaky = t.tmp.join("flaky");
    write_exec(
        &flaky,
        &format!(
            r#"#!/bin/bash
# (the command arrives base64-encoded, as mssh sends it)
l="$*"; b=${{l#*%s }}; b=${{b%% |*}}; d=$(printf %s "$b" | base64 -d 2>/dev/null)
case "$d" in *" job wait "*) c=$(cat "{n}"); echo $((c + 1)) > "{n}"; [ "$c" -ge 2 ] || exit 255; echo "loss 0.4"; exit 4 ;; esac
exec "{real}" "$@"
"#,
            n = n.display(),
            real = real.display()
        ),
    );
    let o = t.pulsar_envs(&[("PULSAR_SSH", s(&flaky))], &["machine", "wait", "box", "train"]);
    assert!(o.status == 4 && o.output == "loss 0.4", "{} {}", o.status, o.output);
    assert!(t.pulsar(&["machine", "wait", "box", "../x"]).status != 0);
}

#[test]
fn machine_sessions_one_machines_bad_answer_drops_only_its_own_rows() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "good", "good"]));
    t.ok(t.pulsar(&["machine", "add", "bad", "bad"]));
    let far = t.tmp.join("far");
    write_exec(
        &far,
        r#"#!/bin/bash
case "$HOME" in */bad) echo '[1, "x", {"name": "ok-there"}, {"title": "no name"}]' ;; *) echo '[{"name": "fine", "state": "running"}]' ;; esac
"#,
    );
    let o = t.pulsar_envs(&[("PULSAR_REMOTE_CLI", s(&far))], &["--json", "machine", "sessions"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(t.jqc(r#"[.sessions[] | "\(.machine):\(.name)"] | sort"#, &o.output), r#"["bad:ok-there","good:fine"]"#, "{}", o.output);
}

#[test]
fn machine_fetch_brings_no_tags_work_goes_over_whole_from_any_folder_in_the_repository() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "box", "box"]));
    handoff_repo(&mut t);
    let proj = t.p("HOME").join("proj");
    write(proj.join("sub/deep.txt"), "deep\n");
    t.cd(proj.join("sub"));
    let cli = t.pulsar.to_str().unwrap().to_string();
    let _ = t.pulsar_envs(&[("PULSAR_REMOTE_CLI", &cli)], &["machine", "job", "box", "--name", "seed", "--", "true"]);
    kill_server(&t, "jobs-box");
    let far = t.p("REMOTES").join("box/proj");
    // the work from a subfolder: the change and the new files at the top too
    assert_eq!(t.git(&["-C", s(&far), "show", "job-seed:new.txt"]).output, "new", "missed a file outside the folder it was sent from");
    assert_eq!(t.git(&["-C", s(&far), "show", "job-seed:sub/deep.txt"]).output, "deep", "missed the subfolder's file");
    let wt = far.join(".worktrees/s1");
    t.ok(t.git(&["-C", s(&far), "worktree", "add", "-q", "-b", "s1", s(&wt), "job-seed"]));
    t.ok(t.git(&["-C", s(&far), "tag", "v99.0.0", "s1"]));
    write(t.p("REMOTES").join("box/sessions/s1.session"), &format!("agent=claude\ndir={}\n", wt.display()));
    t.cd(&proj);
    let o = t.pulsar(&["machine", "fetch", "box", "s1"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let tags = t.git(&["tag"]).output;
    assert!(tags.is_empty(), "fetched tags: {tags}");
}

#[test]
fn machine_shell_a_login_shell_there_in_the_folder_asked_for_spaces_and_quotes_too_else_its_home() {
    let mut t = Ctx::setup();
    let Some(_servers) = machine_env(&mut t) else { return };
    t.ok(t.pulsar(&["machine", "add", "box", "box"]));
    let fake = t.tmp.join("fakeshell");
    write_exec(&fake, "#!/bin/sh\nprintf \"shell in %s with %s\\n\" \"$PWD\" \"$*\"\n");
    let r = t.p("REMOTES");
    let d = r.join("box/it's a dir");
    mkdir(&d);
    let sv = [("SHELL", s(&fake))];
    let o = t.pulsar_envs(&sv, &["machine", "shell", "box", "--dir", s(&d)]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, format!("shell in {} with -l", d.display()));
    // no folder, or one that isn't there: its home
    let o = t.pulsar_envs(&sv, &["machine", "shell", "box", "--dir", "/no/such/dir"]);
    assert_eq!(o.output, format!("shell in {}/box with -l", r.display()));
    let o = t.pulsar_envs(&sv, &["machine", "shell", "box"]);
    assert_eq!(o.output, format!("shell in {}/box with -l", r.display()));
    let o = t.pulsar(&["machine", "shell", "nope"]);
    assert!(o.status != 0 && o.output.contains("no machine called nope"), "{}", o.output);
    assert!(t.pulsar(&["machine", "shell", "box", "--bogus"]).status != 0, "{}", o.output);
}

/// image-steps' image_makes_executable: a file the cli step chmods 0755
/// (its EXECUTABLES list)
fn image_makes_executable(t: &Ctx, f: &str) -> bool {
    let steps = read(t.root.join("build/pulsar-build/src/steps/cli.rs"));
    let mut inside = false;
    let want = format!("\"{f}\",");
    for l in steps.lines() {
        if !inside && l.starts_with("const EXECUTABLES: ") {
            inside = true;
        }
        if inside {
            if l.contains(&want) {
                return true;
            }
            if l.starts_with("];") {
                inside = false;
            }
        }
    }
    false
}

// The image's /usr/bin/pulsar is the Rust CLI (rust/pulsar-cli), which
// units, profile.d, the apps and agents' hooks run; its bash went in 2026-12
// and nothing installs it beside it.
#[test]
fn the_images_pulsar_is_the_rust_cli_and_no_bash_cli_is_installed_beside_it() {
    let t = Ctx::setup();
    let cf = read(t.root.join("Containerfile"));
    let src = t.root.join("rust/pulsar-cli/src");
    assert!(has_line(&cf, "    install -D -m 0755 target/release/pulsar /out/usr/bin/pulsar && \\"));
    assert!(has_line(&cf, "COPY --from=rust /out/ /"));
    let re = regex::Regex::new(r"^COPY .*[ /]pulsar /usr/bin/(pulsar)?$").unwrap();
    let hits: Vec<&str> = cf.lines().filter(|l| re.is_match(l)).collect();
    assert!(hits.is_empty(), "something else is copied to /usr/bin/pulsar: {hits:?}");
    let re = regex::Regex::new(r"pulsar-sh\b|/usr/lib/pulsar/cli|^COPY cli/").unwrap();
    let hits: Vec<&str> = cf.lines().filter(|l| re.is_match(l)).collect();
    assert!(hits.is_empty(), "the bash CLI is installed: {hits:?}");
    assert!(!std::fs::symlink_metadata(t.root.join("cli")).is_ok(), "cli/ is back");
    // (outside comments, which name what each part was ported from)
    let re = regex::Regex::new(r"PULSAR_SH\b|pulsar-sh\b|PULSAR_FRONT|safe_fs\.py").unwrap();
    let comment = regex::Regex::new(r"^[[:space:]]*//").unwrap();
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    let mut reach = String::new();
    for f in &files {
        for (i, l) in read(f).lines().enumerate() {
            if re.is_match(l) && !comment.is_match(l) {
                reach.push_str(&format!("{}:{}:{l}\n", f.display(), i + 1));
            }
        }
    }
    assert!(reach.is_empty(), "the CLI still reaches for the bash: {reach}");
    assert!(image_makes_executable(&t, "/usr/bin/pulsar"));
    assert!(!image_makes_executable(&t, "/usr/libexec/pulsar/pulsar-sh"), "the build still makes pulsar-sh executable");
    // doctor's cli check knows it by this line, which the binary carries
    assert!(read(src.join("front.rs")).contains(r#""\n# pulsar -- the front door to a Pulsar system.\n""#));
    assert!(read(src.join("doctor.rs")).contains(r##"const PULSAR_SELF_MARK: &str = "# pulsar -- the front door to a Pulsar system.";"##));
}

/// Every .rs file under a folder
fn rs_files(d: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let mut es: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    es.sort();
    for p in es {
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}
