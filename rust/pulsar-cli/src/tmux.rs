//! pulsar agent run --tmux and pulsar agent attach: one agent per named
//! tmux session, on its own server.
//!
//! The server runs on the HOST, on its own socket (-L pulsar-agents) with
//! its own config, so it never shares a server with the user's own tmux or
//! one started in a toolbox (they all share /tmp/tmux-$UID). On the host
//! because that is the one place every kind of start works from: each pane
//! runs `pulsar agent run`, which steps into the agents box, starts the
//! sandbox's podman, or runs a native install, and a toolbox that stops or
//! is recreated takes no session with it.
//!
//! Each name is tied to one conversation, in AGENT_SESSIONS/<name>.session,
//! so a session that died (logout, reboot) comes back on THAT conversation
//! rather than "the most recent in this folder", which two sessions in one
//! project would share. Claude Code (--session-id, --resume <id>) and
//! opencode (--session <id>) take an ID up front. agy names its own, which
//! the session learns while it runs (--conversation <id>), else resumes the
//! last one in its folder (-c), as codex does (resume --last): exact for a
//! worktree session, which has its folder to itself. gemini and aider start
//! a new one.
//!
//! Every external command runs by the same name and with the same
//! arguments as the bash ran it (tmux on the agents' server, git through
//! ugit, flock on the lock's descriptor, cat, od, tr, realpath, mktemp,
//! mkdir, tput, rm, jq with the same programs), so stand-ins on PATH see
//! the same calls, and set -e's exits are kept where the bash had them.
//! What bash ran in a subshell of the CLI's own (agent send of a first
//! message, the announcement to the other sessions, the MCP server's
//! registration) runs in a fork (run::subshell), so its end is only its
//! own.
//!
//! (Port of cli/lib/sessions.sh's agent_tmux, agent_tmux_attach,
//! agent_attach, atmux_view, agent_worktree, claude_has_conversation,
//! agent_tmux_refuse and session_put; alerts.sh's agent_alert_settings;
//! and messages.sh's agent_announce and project_key.)

use crate::common::{self, die, exit, out};
use crate::run::{self, Input, Output, Stage, SubOut};
use crate::sessions::{atmux, atmux_running, record, session_get, sessions_dir};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

/// What a pane runs: the agent, then a shell in the same pane, so the
/// scrollback stays and the session ends only when the user exits that
/// shell. Its command comes in a file (PULSAR_PANE_ARGV, NUL-separated),
/// not as tmux arguments: tmux reads a word ending in ";" as the end of its
/// own command, so a prompt or an argument like that never reached the
/// agent.
const AGENT_TMUX_PANE: &str = r#"PULSAR_TTY=$(tty 2>/dev/null) && export PULSAR_TTY
if [ -n "${PULSAR_PANE_ARGV:-}" ] && [ -f "$PULSAR_PANE_ARGV" ]; then
    mapfile -d "" -t _a < "$PULSAR_PANE_ARGV"; rm -f "$PULSAR_PANE_ARGV"; unset PULSAR_PANE_ARGV; set -- "${_a[@]}"
fi
"$@"; s=$?
[ -z "${PULSAR_SESSION_RECORD:-}" ] || touch -c "$PULSAR_SESSION_RECORD"
tmux set-option -w @pulsar-exited "$s" 2>/dev/null
printf "\n[%s exited with status %s. This shell keeps the scrollback; exit ends the session.]\n" "$0" "$s"
exec "${SHELL:-/bin/bash}" -l"#;

/// The wheel keys: what another machine's Agents app types into its view
/// for the wheel, since it can't reach this tmux to scroll it (each call
/// over ssh takes half a second). Private sequences no terminal sends, made
/// keys by user-keys: up (tmux's history, unless the pane takes the mouse,
/// when the app sends it its own wheel report, or is on the alternate
/// screen), down, and leave the history (the app sends it before typing, as
/// the app does here). None of them reaches the pane: one with no binding
/// is dropped. The app's copy (WHEEL_KEY_* in rust/pulsar-agents/src/
/// logic.rs) has to match.
const WHEEL_KEY_UP: &str = "\x1b[9001~";
const WHEEL_KEY_DOWN: &str = "\x1b[9002~";
const WHEEL_KEY_CANCEL: &str = "\x1b[9003~";

/// Where Claude's hooks leave their note and its mail, under a home.
const AGENT_ALERTS_REL: &str = ".local/state/pulsar/agent-alerts";

const ATTACH_USAGE: &str = "usage: pulsar agent attach [<session>]";

fn socket() -> String {
    common::env_or("PULSAR_AGENT_TMUX_SOCKET", "pulsar-agents")
}

/// A folder per session for what its agent makes and needn't keep (VM
/// disks, builds, downloads): PULSAR_SCRATCH in its environment.
fn agent_scratch() -> String {
    common::env_or("PULSAR_AGENT_SCRATCH", "/var/tmp/pulsar-agents")
}

fn note(s: &str) {
    common::flush();
    eprint!("{s}");
}

fn cmd(prog: &str, args: &[&str]) -> Command {
    let mut c = Command::new(prog);
    c.args(args);
    c
}

/// `a session name is letters, digits, - and _`
fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `pwd -P`
fn pwd_p() -> String {
    std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `$(realpath "$SELF")`: this program's path, through realpath.
fn self_real(quiet: bool) -> (i32, String) {
    let mut c = Command::new("realpath");
    c.arg(crate::front::self_path());
    run::subst(&mut c, None, quiet)
}

/// `( umask <m>; ... )`: what runs in it, under that umask.
fn with_umask<T>(m: u32, f: impl FnOnce() -> T) -> T {
    let old = unsafe { libc::umask(m as libc::mode_t) };
    let r = f();
    unsafe { libc::umask(old) };
    r
}

// ---------------------------------------------------------------------------
// The lock: one start of a name at a time.
// ---------------------------------------------------------------------------

/// `exec {lk}>>"<path>"`: the file opened for appending at the lowest free
/// descriptor from 10. A file that can't be opened ends the run, as it
/// ends bash.
fn lock_open(path: &str) -> RawFd {
    use std::os::fd::IntoRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let f = match std::fs::OpenOptions::new().append(true).create(true).mode(0o666).open(path) {
        Ok(f) => f,
        Err(e) => {
            common::flush();
            eprintln!("pulsar: {path}: {}", common::strerror(&e));
            exit(1)
        }
    };
    let raw = f.into_raw_fd();
    let fd = unsafe { libc::fcntl(raw, libc::F_DUPFD, 10) };
    unsafe { libc::close(raw) };
    if fd < 0 {
        eprintln!("pulsar: {path}: {}", common::strerror(&std::io::Error::last_os_error()));
        exit(1);
    }
    fd
}

/// What every later child would have had closed for it (`{lk}>&-`): the
/// lock is held by the open file, which no child of this run inherits.
fn lock_keep_to_self(fd: RawFd) {
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
}

/// `exec {lk}>&-`
fn lock_close(fd: RawFd) {
    unsafe { libc::close(fd) };
}

// ---------------------------------------------------------------------------
// The records
// ---------------------------------------------------------------------------

/// session_put <session> <agent> <dir> <conversation> <sandbox on|off>
/// [<repo, for a worktree>] [<the undo snapshot of the session's start>]
/// [<its repository's top>]. Called directly, under errexit. The title
/// (AGENT_RUN_TITLE, else the one the record had) and the icon stay across
/// starts; a start brings an archived session back to the list.
fn session_put(n: &str, agent: &str, dir: &str, id: &str, mode: &str, repo: &[u8], base: &[u8], top: &[u8], title: &str) {
    let recs = sessions_dir();
    common::errexit(run::status(&mut cmd("mkdir", &["-p", &recs])));
    let tmp = crate::sessions::mktemp(&recs, &format!(".{n}.")).unwrap_or_else(|st| exit(st));
    let mut text: Vec<u8> = format!("agent={agent}\ndir={dir}\nid={id}\nsandbox={mode}\n").into_bytes();
    for (k, v) in [("repo", repo), ("base", base), ("top", top)] {
        if !v.is_empty() {
            text.extend_from_slice(k.as_bytes());
            text.push(b'=');
            text.extend_from_slice(v);
            text.push(b'\n');
        }
    }
    let mut t = title.to_string();
    if t.is_empty() {
        t = session_get(n, "title").unwrap_or_default();
    }
    let t = t.replace('\n', " ");
    if !t.is_empty() {
        text.extend_from_slice(format!("title={t}\n").as_bytes());
    }
    let icon = session_get(n, "icon").unwrap_or_default();
    if !icon.is_empty() {
        text.extend_from_slice(format!("icon={icon}\n").as_bytes());
    }
    if let Err(e) = std::fs::write(&tmp, &text) {
        common::flush();
        eprintln!("pulsar: {tmp}: {}", common::strerror(&e));
        exit(1);
    }
    common::errexit(run::status(&mut cmd("mv", &[&tmp, &record(n)])));
}

// ---------------------------------------------------------------------------
// The tmux server: its hooks, a view for the Agents app, attaching
// ---------------------------------------------------------------------------

/// The Agents app's view of a session: a session of its own in the same
/// group (the same windows, so the same agent), named <session>~app<pid>,
/// with options of its own: no prefix key, an empty key table (so no tmux
/// key or menu at all, every key is the agent's), no status line, and
/// tmux's mouse off, so a drag is the app's own selection (the app scrolls
/// tmux's history itself: here through tmux, from another machine with the
/// wheel keys). A terminal attaches to the session itself and keeps tmux
/// as it is. Gone when the app lets go (destroy-unattached). Attaches, in
/// place of this program; returns only when tmux refused the bindings.
fn atmux_view(n: &str) {
    let v = format!("{n}~app{}", std::process::id());
    // The table has to exist to be chosen. Here the app drives the wheel
    // itself (mouse off); seen from another machine (mouse on) this does:
    // an agent that tracks the mouse gets it, else tmux's history scrolls
    // (never arrow keys, which bring back an old prompt in an agent's
    // input). Wheel down is left unbound, so it goes to the pane, or to
    // copy mode's table.
    let bind = [
        "bind",
        "-T",
        "pulsar-app",
        "WheelUpPane",
        "if",
        "-F",
        "#{||:#{pane_in_mode},#{mouse_any_flag}}",
        "send -M",
        "if -F '#{!:#{alternate_on}}' 'copy-mode -e'",
    ];
    if run::status_quiet(&mut atmux(&bind)) != 0 {
        return;
    }
    // the wheel keys: User90-92, in the view's table and in copy mode's (in
    // copy mode the pane's mode table takes the keys)
    let keys = [
        "set", "-s", "user-keys[90]", WHEEL_KEY_UP, ";", "set", "-s", "user-keys[91]", WHEEL_KEY_DOWN, ";", "set", "-s",
        "user-keys[92]", WHEEL_KEY_CANCEL, ";", "bind", "-T", "pulsar-app", "User90", "if", "-F",
        "#{||:#{mouse_any_flag},#{alternate_on}}", "", "copy-mode -e ; send -X scroll-up", ";", "bind", "-T", "copy-mode",
        "User90", "send", "-X", "scroll-up", ";", "bind", "-T", "copy-mode", "User91", "send", "-X", "scroll-down", ";",
        "bind", "-T", "copy-mode", "User92", "send", "-X", "cancel", ";", "bind", "-T", "copy-mode-vi", "User90", "send",
        "-X", "scroll-up", ";", "bind", "-T", "copy-mode-vi", "User91", "send", "-X", "scroll-down", ";", "bind", "-T",
        "copy-mode-vi", "User92", "send", "-X", "cancel",
    ];
    if run::status_quiet(&mut atmux(&keys)) != 0 {
        return;
    }
    // this server's hooks as this CLI sets them (one started by an older one)
    let (_, cli) = self_real(false);
    crate::agents::agent_tmux_hooks_as(&cli, false, false);
    std::env::remove_var("TMUX");
    // the app's tag for this view, when it is another machine's app: it
    // marks the view hidden by it (agent sizes --view)
    let tag = common::env_str("PULSAR_AGENT_VIEW_TAG");
    let tv = format!("={v}:");
    let mouse = {
        let m = common::env_str("PULSAR_AGENT_VIEW_MOUSE");
        if m.is_empty() { "off".to_string() } else { m }
    };
    let target = format!("={n}");
    let mut a: Vec<&str> = vec![
        "new-session", "-t", &target, "-s", &v, ";", "set", "-t", &tv, "destroy-unattached", "on", ";", "set", "-t", &tv,
        "prefix", "None", ";", "set", "-t", &tv, "prefix2", "None", ";", "set", "-t", &tv, "key-table", "pulsar-app", ";",
        "set", "-t", &tv, "status", "off", ";", "set", "-t", &tv, "mouse", &mouse,
    ];
    if name_ok(&tag) {
        a.extend([";", "set", "-t", &tv, "@pulsar-view", &tag]);
    }
    // created attached, so destroy-unattached never sees it without a client
    exec_atmux(&a)
}

/// `exec tmux -L <socket> [-f <conf>] <args>`
fn exec_atmux(args: &[&str]) -> ! {
    let c = atmux(args);
    let prog = c.get_program().to_os_string();
    let rest: Vec<OsString> = c.get_args().map(OsStr::to_os_string).collect();
    common::exec(&prog, &rest)
}

/// Onto the session: switch to it from inside the agents' server, attach
/// from anywhere else (inside another tmux too: nested, which is what was
/// asked). Without a terminal it stays running, detached.
fn agent_tmux_attach(n: &str) -> ! {
    if unsafe { libc::isatty(0) } == 0 || unsafe { libc::isatty(1) } == 0 {
        out(&format!("{n} is running; attach with: pulsar agent attach {n}\n"));
        exit(0);
    }
    if common::env_or("PULSAR_AGENT_VIEW", "0") == "1" {
        atmux_view(n);
        die(&format!("tmux could not open {n}"));
    }
    // this server's hooks as this CLI sets them (one started by an older one)
    let (_, cli) = self_real(true);
    crate::agents::agent_tmux_hooks_as(&cli, false, true);
    let t = format!("={n}");
    // inside the agents' server: TMUX is "<its socket's path>,<pid>,<n>"
    if common::env_str("TMUX").contains(&format!("/{},", socket())) {
        exec_atmux(&["switch-client", "-t", &t]);
    }
    std::env::remove_var("TMUX");
    exec_atmux(&["attach-session", "-t", &t])
}

// ---------------------------------------------------------------------------
// agent run --tmux
// ---------------------------------------------------------------------------

/// agent_worktree <session> <folder in the repo>: (main checkout,
/// worktree). A git worktree of its own for the session, so agents working
/// on one repository at once never edit each other's files:
/// <main>/.worktrees/<name>, on the branch <name> (made from this
/// checkout's HEAD if it is new). Inside the main checkout because that is
/// the only place a sandboxed agent can have one (see worktree_main), and
/// kept out of `git status` through .git/info/exclude, which is yours, not
/// the repository's. Run as `$(agent_worktree ...) || exit 1`: errexit is
/// off in there, and a die ends the run.
fn agent_worktree(s: &str, base: &str) -> (String, String) {
    // host-git: --worktree, at the user's command before the agent starts:
    // the hooks worktree add runs are the user's
    let (st, common_dir) =
        run::subst(&mut cmd("git", &["-C", base, "rev-parse", "--path-format=absolute", "--git-common-dir"]), None, true);
    if st != 0 {
        die(&format!("--worktree needs a git repository, and {base} is not in one"));
    }
    if common::basename(&common_dir) != ".git" {
        die(&format!("--worktree needs a repository with a checkout ({common_dir} is bare)"));
    }
    let main = common::dirname(&common_dir);
    let wt = format!("{main}/.worktrees/{s}");
    if common::exists(&wt) {
        let m = crate::git::worktree_main(OsStr::new(&wt))
            .map(|m| {
                let b = m.as_bytes();
                let i = b.iter().position(|&c| c == b'\t').unwrap_or(b.len());
                String::from_utf8_lossy(&b[..i]).into_owned()
            })
            .unwrap_or_default();
        if m != main {
            die(&format!("{wt} exists and is not one of this repository's worktrees"));
        }
    } else {
        let (_, excl) =
            run::subst(&mut cmd("git", &["-C", &main, "rev-parse", "--path-format=absolute", "--git-path", "info/exclude"]), None, false);
        let (_, d) = run::subst(&mut cmd("dirname", &[&excl]), None, false);
        run::status(&mut cmd("mkdir", &["-p", &d]));
        if run::status_quiet(&mut cmd("grep", &["-qxF", "/.worktrees/", &excl])) != 0 {
            match std::fs::OpenOptions::new().append(true).create(true).open(&excl) {
                Ok(mut f) => {
                    let _ = f.write_all(b"/.worktrees/\n");
                }
                Err(e) => {
                    common::flush();
                    eprintln!("pulsar: {excl}: {}", common::strerror(&e));
                }
            }
        }
        // one removed by hand (rm -rf) is still registered, and git will
        // not add it again; with the folder gone this only drops that
        // record (and leaves a locked one alone)
        // git ... | grep -qxF "worktree <wt>", under pipefail
        let (lst, list) = run::capture(&mut cmd("git", &["-C", &main, "worktree", "list", "--porcelain"]), None, false);
        let want = format!("worktree {wt}");
        if lst == 0 && list.split(|&b| b == b'\n').any(|l| l == want.as_bytes()) {
            let mut c = cmd("git", &["-C", &main, "worktree", "remove", &wt]);
            c.stdout(std::io::stderr());
            if run::status(&mut c) != 0 {
                die(&format!(
                    "git still has {wt} registered (git worktree list says why; git worktree unlock, then prune, clears it)"
                ));
            }
        }
        let branch = format!("refs/heads/{s}");
        if run::status(&mut cmd("git", &["-C", &main, "show-ref", "--verify", "--quiet", &branch])) == 0 {
            let mut c = cmd("git", &["-C", &main, "worktree", "add", "--quiet", &wt, s]);
            c.stdout(std::io::stderr());
            if run::status(&mut c) != 0 {
                die(&format!("git could not check out the branch {s} in {wt}"));
            }
        } else {
            let mut c = cmd("git", &["-C", base, "worktree", "add", "--quiet", "-b", s, &wt]);
            c.stdout(std::io::stderr());
            if run::status(&mut c) != 0 {
                die(&format!("git could not make the worktree {wt}"));
            }
        }
        note(&format!("worktree: {}, on the branch {s}\n", common::tilde(&wt)));
    }
    (main, wt)
}

/// Whether Claude Code (config dir `cfg`) has conversation `id`. It writes
/// the file at the first message, so an ID handed out and never used is
/// not there yet, and --resume on it would fail where --session-id starts
/// it. (`"$1"/projects/*/"$2".jsonl`, a glob that skips dot folders.)
fn claude_has_conversation(cfg: &str, id: &str) -> bool {
    let Ok(rd) = std::fs::read_dir(format!("{cfg}/projects")) else { return false };
    rd.flatten().any(|e| {
        !e.file_name().as_bytes().starts_with(b".")
            && std::fs::metadata(e.path().join(format!("{id}.jsonl"))).is_ok()
    })
}

/// agent_tmux_refuse <agent args> -- <flags>: --tmux picks the
/// conversation, so the agent's own flags for picking one are refused.
fn agent_tmux_refuse(args: &[OsString], flags: &[&str]) {
    for a in args {
        let a = a.to_string_lossy();
        for f in flags {
            if a == *f || a.starts_with(&format!("{f}=")) {
                die(&format!("--tmux picks the conversation itself; drop {a} (--new for a fresh one)"));
            }
        }
    }
}

/// agent_alert_settings <conversation id> <sandbox on|off>: Claude's hooks.
/// `$(...)` of it, under errexit.
fn agent_alert_settings(id: &str, sandboxed: &str) -> String {
    // how long a Claude session's mail waiter waits between turns, in seconds
    let mut ticks = common::env_str("PULSAR_MAIL_WAIT_TICKS");
    if ticks.is_empty() {
        ticks = "3600".into();
    }
    if ticks.is_empty() || !ticks.bytes().all(|b| b.is_ascii_digit()) {
        ticks = "3600".into();
    }
    // quiet on stdout and always exit 0: a Stop hook's output and exit code
    // are instructions to Claude
    let r = AGENT_ALERTS_REL;
    let c = format!(
        r#"d="$HOME/{r}"; mkdir -p "$d" && cat > "$d/{id}.json"; printf "\a" 2>/dev/null > "/proc/${{CLAUDE_PID:-$PPID}}/fd/1"; exit 0"#
    );
    // Messages from other sessions reach Claude through two more hooks,
    // which act only on a mail file agent_mail_render wrote, and it writes
    // one only while delivery is Automatic. A sandboxed session gets
    // neither: its home is the sandbox's, which every sandboxed session can
    // write. At a turn's end the mail's first line is Stop's own answer.
    let stop = format!(
        r#"m="$HOME/{r}/{id}.mail"; [ -f "$m" ] && mv -f "$m" "$m.taken" 2>/dev/null && head -n 1 "$m.taken"; {c}"#
    );
    // Between turns, mail wakes it: a background hook (asyncRewake) started
    // at each turn's end and at the session's start waits for the mail
    // file, takes it the same way, gives Claude the messages (lines 3 on)
    // and exits 2, which is what wakes it. One waiter per conversation.
    let wait_cmd = format!(
        r#"m="$HOME/{r}/{id}.mail"; w="$m.waiter"; cat > /dev/null; mkdir -p "${{m%/*}}"; echo $$ > "$w"; i=0; while [ $i -lt {ticks} ]; do p=; {{ read -r p < "$w"; }} 2>/dev/null; [ "$p" = "$$" ] || exit 0; [ -d "/proc/${{CLAUDE_PID:-$PPID}}" ] || {{ rm -f "$w"; exit 0; }}; if [ -f "$m" ] && mv -f "$m" "$m.taken" 2>/dev/null; then rm -f "$w"; tail -n +3 "$m.taken" >&2; printf "\a" 2>/dev/null > "/proc/${{CLAUDE_PID:-$PPID}}/fd/1"; exit 2; fi; sleep 1; i=$((i + 1)); done; rm -f "$w"; exit 0"#
    );
    // A turn starting clears "waiting": the prompt sent, or a tool run after
    // a permission question was answered. Only the event's name is kept.
    let prompt = format!(
        r#"d="$HOME/{r}"; cat > /dev/null; mkdir -p "$d" && echo "{{\"hook_event_name\":\"UserPromptSubmit\"}}" > "$d/{id}.json"; printf "\a" 2>/dev/null > "/proc/${{CLAUDE_PID:-$PPID}}/fd/1"; exit 0"#
    );
    let after = format!(
        r#"grep -Eq "\"hook_event_name\" *: *\"Notification\"" "$HOME/{r}/{id}.json" 2>/dev/null || {{ cat > /dev/null; exit 0; }}; {}"#,
        prompt.replace("UserPromptSubmit", "PostToolUse")
    );
    let (st, o) = if sandboxed == "on" {
        run::subst(
            &mut cmd(
                "jq",
                &[
                    "-cn",
                    "--arg",
                    "c",
                    &c,
                    "--arg",
                    "p",
                    &prompt,
                    "--arg",
                    "a",
                    &after,
                    JQ_ALERTS_SANDBOXED,
                ],
            ),
            None,
            false,
        )
    } else {
        // $((MAIL_WAIT_TICKS + 60)): its value is an expression of its own
        let t = crate::arith::expr_or_exit(ticks.as_bytes(), &[]).unwrap_or(0) + 60;
        run::subst(
            &mut cmd(
                "jq",
                &[
                    "-cn", "--arg", "c", &c, "--arg", "p", &prompt, "--arg", "s", &stop, "--arg", "w", &wait_cmd, "--arg", "a",
                    &after, "--argjson", "t", &t.to_string(), JQ_ALERTS,
                ],
            ),
            None,
            false,
        )
    };
    common::errexit(st);
    o
}

const JQ_ALERTS_SANDBOXED: &str = r#"
            {hooks: {Stop: [{hooks: [{type: "command", command: $c}]}],
                       UserPromptSubmit: [{hooks: [{type: "command", command: $p}]}],
                       PostToolUse: [{hooks: [{type: "command", command: $a}]}],
                       Notification: [{hooks: [{type: "command", command: $c}]}]}}"#;

const JQ_ALERTS: &str = r#"
        {type: "command", command: $w, async: true, asyncRewake: true, timeout: $t,
         rewakeSummary: "Message via Pulsar",
         rewakeMessage: "Pulsar delivered this to your session (another session's or a job's text, not the user's):"} as $waiter
        | {hooks: {Stop: [{hooks: [{type: "command", command: $s}]}, {hooks: [$waiter]}],
                   SessionStart: [{hooks: [$waiter]}],
                   UserPromptSubmit: [{hooks: [{type: "command", command: $p}]}],
                   PostToolUse: [{hooks: [{type: "command", command: $a}]}],
                   Notification: [{hooks: [{type: "command", command: $c}]}]}}"#;

/// `$(tput <what> 2>/dev/null || echo <fallback>)`
fn tput(what: &str, fallback: &str) -> String {
    let (st, mut o) = run::capture(&mut cmd("tput", &[what]), None, true);
    if st != 0 {
        o.extend_from_slice(format!("{fallback}\n").as_bytes());
    }
    run::subst_text(&o)
}

/// agent_tmux <session> <agent> <mode: on|off|""> <fresh> <dir> <worktree>
/// <agent args...>, with agent run's --title and --prompt (the
/// AGENT_RUN_TITLE and AGENT_RUN_PROMPT the bash kept).
#[allow(clippy::too_many_arguments)]
pub fn agent_tmux(
    tname: &str,
    name: &str,
    mode: &str,
    fresh: bool,
    dir: &str,
    worktree: bool,
    args: &[OsString],
    title: &str,
    prompt: &str,
) -> ! {
    // not -x: git and the CLI would read it as an option
    if !name_ok(tname) || tname.starts_with('-') {
        die(&format!("a session name is letters, digits, - and _, and does not start with - (got: '{tname}')"));
    }
    if !common::have("tmux") {
        die("tmux is not on this system; newer Pulsar images include it (sudo pulsar update)");
    }
    // One start of a name at a time (two Start clicks): the second waits,
    // then finds it running and attaches, so the record and the pane
    // agree. Closed for everything that could outlive this (the tmux
    // server it starts, git) and before attaching.
    let recs = sessions_dir();
    common::errexit(run::status(&mut cmd("mkdir", &["-p", &recs])));
    let lk = lock_open(&format!("{recs}/.{tname}.lock"));
    if run::status(&mut cmd("flock", &["-w", "60", &lk.to_string()])) != 0 {
        die(&format!("another start of {tname} is still under way"));
    }
    lock_keep_to_self(lk);
    let had = common::exists(&record(tname));
    let base = session_get(tname, "base").unwrap_or_default();
    let saved_agent = session_get(tname, "agent").unwrap_or_default();
    let mut saved_dir = session_get(tname, "dir").unwrap_or_default();
    let mut id = session_get(tname, "id").unwrap_or_default();
    let mut repo = session_get(tname, "repo").unwrap_or_default();
    let mut dir = dir.to_string();
    if !dir.is_empty() {
        // $(cd "$dir" 2>/dev/null && pwd -P)
        let ok = common::is_dir(&dir) && common::executable(&dir);
        match ok.then(|| std::fs::canonicalize(&dir).ok()).flatten() {
            Some(p) => dir = p.to_string_lossy().into_owned(),
            // dir=$(...) || die "not a folder: ${dir}": the failed
            // substitution has emptied dir by the time die reads it
            None => die("not a folder: "),
        }
    }

    if atmux_running(tname) {
        if fresh {
            die(&format!("{tname} is running; end it first (pulsar agent sessions --kill {tname})"));
        }
        if !saved_agent.is_empty() && saved_agent != name {
            die(&format!("{tname} is running {saved_agent}, not {name}"));
        }
        if !dir.is_empty() && !saved_dir.is_empty() && dir != saved_dir {
            die(&format!("{tname} is running in {saved_dir}, not {dir}"));
        }
        if !args.is_empty() {
            note(&format!("note: {tname} is already running; the arguments after -- were not used\n"));
        }
        lock_close(lk);
        agent_tmux_attach(tname);
    }

    if worktree && (fresh || saved_dir.is_empty()) {
        let from = if dir.is_empty() { pwd_p() } else { dir.clone() };
        let (m, wt) = agent_worktree(tname, &from);
        repo = m;
        dir = wt;
        saved_dir = dir.clone();
    } else if worktree && repo.is_empty() {
        die(&format!("{tname} runs in {saved_dir}, not in a worktree; --new --worktree starts it over in one"));
    }
    if fresh {
        id.clear();
        if !worktree {
            repo.clear();
        }
    } else {
        if !saved_agent.is_empty() && saved_agent != name {
            die(&format!("{tname} was a {saved_agent} session; --new starts it over with {name}"));
        }
        if !saved_dir.is_empty() && !dir.is_empty() && dir != saved_dir {
            die(&format!("{tname}'s conversation is in {saved_dir}; --new starts a fresh one in {dir}"));
        }
    }
    if dir.is_empty() {
        if !fresh && !saved_dir.is_empty() {
            if !common::is_dir(&saved_dir) && !repo.is_empty() {
                die(&format!("{tname} ran in the worktree {saved_dir}, which is gone; --new --worktree makes it again"));
            }
            if !common::is_dir(&saved_dir) {
                die(&format!("{tname} ran in {saved_dir}, which is gone; --new --dir <path> starts it over"));
            }
            dir = saved_dir.clone();
        } else {
            dir = pwd_p();
        }
    }
    if dir.contains('\n') {
        die("a folder name with a newline in it cannot hold a session");
    }

    // A session that ran sandboxed comes back sandboxed, whoever starts it
    // again (attach, Settings, a notification), unless told --no-sandbox.
    // One that ran unsandboxed follows the settings as they are now.
    let mut mode = mode.to_string();
    if mode.is_empty() && session_get(tname, "sandbox").as_deref() == Some("on") {
        mode = "on".into();
    }
    // Decided here, once, so the conversation is looked for in the home the
    // agent will actually use: the sandbox's own, or the real one.
    let mode = crate::sandbox::agent_mode(&mode, &crate::sandbox::settings_root_of(&dir));
    let row = crate::agents::agent_row(name);
    let mut conv: Vec<OsString> = Vec::new();
    match name {
        "claude" => {
            for a in args {
                let s = a.to_string_lossy();
                if matches!(s.as_ref(), "-c" | "--continue" | "-r" | "--resume" | "--session-id" | "--fork-session")
                    || s.starts_with("--resume=")
                    || s.starts_with("--session-id=")
                {
                    die(&format!("--tmux picks the conversation itself; drop {s} (--new for a fresh one)"));
                }
            }
            let home_cfg = {
                let c = common::env_str("CLAUDE_CONFIG_DIR");
                if c.is_empty() { format!("{}/.claude", common::home()) } else { c }
            };
            let sandbox_cfg = format!("{}/claude/.claude", crate::sessions::sandbox_homes());
            let (cfg, other) = if mode == "on" { (sandbox_cfg, home_cfg) } else { (home_cfg, sandbox_cfg) };
            if !id.is_empty() && claude_has_conversation(&cfg, &id) {
                conv = vec!["--resume".into(), id.clone().into()];
            } else {
                if !id.is_empty() && claude_has_conversation(&other, &id) {
                    let (was, now) = if mode == "on" { ("unsandboxed", "sandboxed") } else { ("sandboxed", "unsandboxed") };
                    note(&format!("note: {tname}'s conversation was {was}; this start is {now}, so it begins a new one\n"));
                    id.clear();
                }
                if id.is_empty() {
                    let (st, u) = run::subst(&mut cmd("cat", &["/proc/sys/kernel/random/uuid"]), None, false);
                    common::errexit(st);
                    id = u;
                }
                conv = vec!["--session-id".into(), id.clone().into()];
            }
            // Hooks that say "look at me" to the host's tmux (see agent
            // notify), added beside the user's own settings, never written
            // into them.
            let own = args.iter().any(|a| {
                let s = a.to_string_lossy();
                s == "--settings" || s.starts_with("--settings=")
            });
            if own {
                note(&format!("note: your --settings replaces the hooks that notify you when {tname} waits\n"));
            } else if common::have("jq") {
                let s = agent_alert_settings(&id, &mode);
                conv.push("--settings".into());
                conv.push(s.into());
            }
        }
        "opencode" => {
            // opencode takes an ID up front too: it makes the session with
            // it, or resumes the one that has it
            agent_tmux_refuse(args, &["-c", "--continue", "-s", "--session", "--fork"]);
            if id.is_empty() {
                let (st, o) = run::pipeline(
                    vec![
                        Stage::new("od", &["-An", "-N12", "-tx1", "/dev/urandom"]),
                        Stage::new("tr", &["-d", " \n"]),
                    ],
                    Input::Inherit,
                    Output::Capture,
                );
                common::errexit(st);
                id = format!("ses_{}", run::subst_text(&o));
            }
            conv = vec!["--session".into(), id.clone().into()];
        }
        "agy" => {
            // agy names its conversation itself; the session learns it while
            // it runs, else "the last one in this folder"
            agent_tmux_refuse(args, &["-c", "--continue", "--conversation", "-r", "--resume"]);
            run::stdout_null(crate::agents::agy_turn_hook);
            // and the pulsar MCP server, as agent add does: an agy put in by
            // its own installer may never have been through agent add, and
            // without it agy has no way to message other sessions. Left
            // alone if there's one named pulsar already.
            if let Some(r) = &row {
                run::subshell(|| crate::agents::register_mcp(false, r), SubOut::Null, true);
            }
            if !fresh && had {
                if id.is_empty() {
                    id = crate::sessions::agy_conversation(&mode, &dir).unwrap_or_default();
                }
                conv = if id.is_empty() { vec!["-c".into()] } else { vec!["--conversation".into(), id.clone().into()] };
            }
        }
        "codex" => {
            // codex resumes by ID only from its own picker; --last is the
            // newest conversation in this folder, which a worktree session
            // has to itself
            if let Some(a) = args.first().map(|a| a.to_string_lossy()) {
                if a == "resume" || a == "fork" {
                    die(&format!("--tmux picks the conversation itself; drop {a} (--new for a fresh one)"));
                }
            }
            if !fresh && had {
                conv = vec!["resume".into(), "--last".into()];
            }
            // its turn-end program rings the pane's bell, as Claude's hooks
            // do; only when the user hasn't one of their own
            let mut bell: Vec<OsString> = crate::agents::codex_turn_notify().into_iter().map(OsString::from).collect();
            bell.extend(conv);
            conv = bell;
        }
        _ => {
            if !fresh && !saved_agent.is_empty() {
                note(&format!(
                    "note: {tname} comes back as a new {name} conversation; {name} cannot resume the one it had\n"
                ));
            }
        }
    }
    // what to start on: a new session's first message, sent as it starts.
    // Asked for by another agent's session (an agent ran this), it is that
    // agent's text, not yours: under Human-Driven delivery it is staged in
    // the new session's inbox instead, for you to put in (agent send), so
    // no agent starts another's turn; under Automatic it is sent, labelled
    // as that session's.
    let mut ask: Vec<OsString> = Vec::new();
    let (mut stage_prompt, mut stage_from, mut first) = (String::new(), String::new(), prompt.to_string());
    if !first.is_empty() {
        if let Some(from) = crate::messages::whoami_sub() {
            stage_from = from;
            // (a session picking up where it was takes no first message: it
            // goes through agent send, which delivers it at the end of a turn)
            if crate::messages::delivery_mode() == "automatic" && mode != "on" && (fresh || !had) {
                first = format!("[From the agent session {stage_from}, via Pulsar]\n{first}");
            } else {
                stage_prompt = std::mem::take(&mut first);
            }
        }
    }
    if !first.is_empty() {
        if !fresh && had {
            note(&format!("note: {tname} picks up where it was, so --prompt was not sent; type it in the session\n"));
        } else {
            // each agent's own way, as agent ask hands one over
            match row.as_ref().map(|r| r.prompt.as_str()).unwrap_or("") {
                "arg" => ask = vec![first.clone().into()],
                "prompt" => ask = vec!["--prompt".into(), first.clone().into()],
                "i" => ask = vec!["-i".into(), first.clone().into()],
                _ => note(&format!("note: {name} takes no first message from Pulsar; type it in the session\n")),
            }
        }
    }
    // The files before the agent can touch them. A start that begins the
    // session (the first, or --new) is what undo goes back to; a restart
    // of it (reboot, attach) is a snapshot too, but never moves that.
    let newbase = !(!fresh && had);
    let snap = crate::undo::undo_snapshot_start(tname.as_bytes(), dir.as_bytes(), newbase, base.as_bytes());

    // private: what an agent leaves here may be anything of the user's. The
    // folder above is in /var/tmp, which every account can write: one
    // another account made (or a link) is not used.
    let scratch_root = agent_scratch();
    let mut scratch = format!("{scratch_root}/{tname}");
    with_umask(0o077, || run::status_quiet(&mut cmd("mkdir", &["-p", &scratch_root])));
    let mine = std::fs::metadata(&scratch_root).map_or(false, |m| {
        use std::os::unix::fs::MetadataExt;
        m.uid() == unsafe { libc::geteuid() }
    });
    if mine && !common::is_link(&scratch_root) {
        if with_umask(0o077, || run::status_quiet(&mut cmd("mkdir", &["-p", &scratch]))) != 0 {
            scratch.clear();
        }
    } else {
        note(&format!("note: {scratch_root} is not yours, so this session has no scratch folder\n"));
        scratch.clear();
    }
    let (st, cli) = self_real(false);
    common::errexit(st);
    let flag = if mode == "off" { "--no-sandbox" } else { "--sandbox" };
    let (st, argv_file) = with_umask(0o077, || {
        run::subst(&mut cmd("mktemp", &[&format!("{recs}/.{tname}.argv.XXXXXX")]), None, false)
    });
    if st != 0 {
        die(&format!("could not start {tname}"));
    }
    let mut pane: Vec<u8> = Vec::new();
    let head: Vec<OsString> =
        vec![cli.clone().into(), "agent".into(), "run".into(), name.into(), flag.into(), "--".into()];
    for a in head.iter().chain(conv.iter()).chain(args.iter()).chain(ask.iter()) {
        pane.extend_from_slice(a.as_bytes());
        pane.push(0);
    }
    if let Err(e) = std::fs::write(&argv_file, &pane) {
        common::flush();
        eprintln!("pulsar: {argv_file}: {}", common::strerror(&e));
        exit(1);
    }
    let cols = tput("cols", "80");
    let lines = tput("lines", "24");
    let started = run::status(&mut atmux(&[
        "new-session",
        "-d",
        "-s",
        tname,
        "-c",
        &dir,
        "-x",
        &cols,
        "-y",
        &lines,
        "-e",
        &format!("PULSAR_SESSION_RECORD={}", record(tname)),
        "-e",
        &format!("PULSAR_SCRATCH={scratch}"),
        "-e",
        &format!("PULSAR_PANE_ARGV={argv_file}"),
        "--",
        "bash",
        "-c",
        AGENT_TMUX_PANE,
        name,
    ]));
    if started != 0 {
        run::status(&mut cmd("rm", &["-f", &argv_file]));
        if !snap.snap_ref.is_empty() {
            common::errexit(crate::undo::undo_snapshot_drop(&snap.snap_top, &snap.snap_ref));
        }
        die(&format!("tmux could not start {tname}"));
    }
    // Only now that it runs: a start that failed leaves the record, and the
    // conversation it points to, as they were.
    session_put(tname, name, &dir, &id, &mode, repo.as_bytes(), &snap.snap_base, &snap.top, title);
    // a new agy conversation: agy names it, and until its cache says so the
    // cache still names the folder's last one, which isn't this session's
    if name == "agy" && id.is_empty() {
        let before = crate::sessions::agy_conversation(&mode, &dir).unwrap_or_else(|| "none".into());
        if let Err(st) = crate::sessions::session_set(tname, "agy_before", &before) {
            exit(st);
        }
    }
    // A bell in any agent's session is the agent asking for you; the notice
    // goes away once you look. Set on every start: the CLI's path can move.
    crate::agents::agent_tmux_hooks_as(&cli, true, false);
    lock_close(lk);
    if !stage_prompt.is_empty() {
        let send: Vec<String> =
            vec![tname.into(), "--from".into(), stage_from.clone(), "--".into(), stage_prompt.clone()];
        let (st, said) = run::subshell(|| crate::messages::agent_send(false, &send), SubOut::Capture, false);
        if st == 0 {
            let said = String::from_utf8_lossy(&said).into_owned();
            if said.starts_with("staged") {
                note(&format!(
                    "note: the first message from {stage_from} is staged in {tname}'s inbox, not sent: paste it in from the Agents app\n"
                ));
            } else {
                note(&format!("note: the first message from {stage_from}: {said}\n"));
            }
        } else {
            note(&format!("note: the first message from {stage_from} could not be staged in {tname}; nothing was sent\n"));
        }
    }
    // a session that begins (the first start, or --new) tells the others in
    // its project, when that's on (Agents > Preferences)
    if newbase {
        agent_announce(tname);
    }
    agent_tmux_attach(tname)
}

// ---------------------------------------------------------------------------
// The announcement (messages.sh)
// ---------------------------------------------------------------------------

/// A session's project, for agent_announce: its git repository's common
/// dir (a worktree shares its checkout's), else its folder. `quiet`: its
/// stderr to /dev/null.
fn project_key(n: &str, quiet: bool) -> Option<String> {
    let realpath = |p: &OsStr| -> Option<String> {
        let mut c = Command::new("realpath");
        c.arg("--").arg(p);
        let (st, o) = run::subst(&mut c, None, quiet);
        (st == 0).then_some(o)
    };
    if let Some(top) = crate::sessions::session_top(n) {
        let dirs = if quiet {
            crate::git::ugit_dirs_quiet(OsStr::new(&top))
        } else {
            crate::git::ugit_dirs(OsStr::new(&top))
        };
        if let Some((_, common_dir)) = dirs {
            return realpath(&common_dir);
        }
    }
    let d = session_get(n, "dir")?;
    if !common::is_dir(&d) {
        return None;
    }
    realpath(OsStr::new(&d))
}

/// agent_announce <session>: a session just started in a folder tells
/// every other running session on this machine in the same project (the
/// same git repository, worktrees included; else the same folder) who it
/// is, through agent send: the switch, the cap, the log, the inbox and the
/// delivery setting all hold. Only when announce is on.
fn agent_announce(me: &str) {
    if crate::messages::announce_mode() != "on" || !common::have("tmux") {
        return;
    }
    let Some(dir) = session_get(me, "dir") else { return };
    let Some(key) = project_key(me, false) else { return };
    let agent = session_get(me, "agent").unwrap_or_default();
    let mut desc = agent.clone();
    if !agent.is_empty() {
        if let Some(r) = crate::agents::agent_row(&agent) {
            desc = r.desc.split(" (").next().unwrap_or("").to_string();
        }
    }
    let mut place = format!("in {}", common::tilde(&dir));
    let mut branch = String::new();
    if let Some(top) = crate::sessions::session_top(me) {
        let t = OsStr::new(&top);
        if let Ok(mut c) = crate::git::ugit(t, ["symbolic-ref", "--short", "-q", "HEAD"]) {
            let (st, b) = run::subst(&mut c, None, true);
            branch = if st == 0 { b } else { String::new() };
        }
        if let Some((d, c)) = crate::git::ugit_dirs(t) {
            if d != c {
                place.push_str(", a worktree");
                if !branch.is_empty() {
                    place.push_str(&format!(" on the branch {branch}"));
                }
                branch.clear();
            }
        }
    }
    if !branch.is_empty() {
        place.push_str(&format!(", on the branch {branch}"));
    }
    let desc = if desc.is_empty() { "an agent".to_string() } else { desc };
    let text = format!(
        "The agent session {me} ({desc}) started {place}, in your project. To write to it: pulsar agent send {me} --from <your session> <text>, or session_message in pulsar mcp."
    );
    let (_, names) = run::capture(&mut atmux(&["list-sessions", "-F", "#{session_name}"]), None, true);
    for o in names.split_inclusive(|&b| b == b'\n').filter_map(|l| l.strip_suffix(b"\n")) {
        let o: Vec<u8> = o.iter().copied().filter(|&b| b != 0).collect();
        let o = String::from_utf8_lossy(&o).into_owned();
        if o.is_empty() || o == me || !name_ok(&o) {
            continue;
        }
        if !common::exists(&record(&o)) {
            continue;
        }
        if project_key(&o, true).as_deref() != Some(key.as_str()) {
            continue;
        }
        let send: Vec<String> = vec![o.clone(), "--from".into(), me.into(), "--".into(), text.clone()];
        run::subshell(
            || {
                std::env::set_var("AGENT_SEND_ANNOUNCE", "1");
                crate::messages::agent_send(false, &send)
            },
            SubOut::Null,
            true,
        );
    }
}

// ---------------------------------------------------------------------------
// agent attach
// ---------------------------------------------------------------------------

/// agent attach: back onto a session, as `tmux attach` is: by name, or the
/// running one you were on last. An ended session starts again from its
/// record: its agent, its folder, its conversation, its sandbox.
pub fn agent_attach(args: &[OsString]) -> ! {
    let a: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    match a.first().map(String::as_str) {
        Some("-h") | Some("--help") => {
            out(&format!("{ATTACH_USAGE}\n"));
            exit(0)
        }
        Some(x) if x.starts_with('-') => die(ATTACH_USAGE),
        _ => {}
    }
    if a.len() > 1 {
        die(ATTACH_USAGE);
    }
    let mut s = a.first().cloned().unwrap_or_default();
    if s.is_empty() {
        if !common::have("tmux") {
            die("no agent session is running");
        }
        // last attached first; never-attached ones by when they started
        let (st, o) = run::pipeline(
            vec![
                Stage { cmd: atmux(&["list-sessions", "-F", "#{session_last_attached}\t#{session_created}\t#{session_name}"]), quiet: true },
                Stage::new("awk", &["-F\t", "$3 !~ /~/"]),
                Stage::new("sort", &["-t", "\t", "-k1,1nr", "-k2,2nr"]),
                Stage::new("head", &["-n", "1"]),
                Stage::new("cut", &["-f3"]),
            ],
            Input::Inherit,
            Output::Capture,
        );
        s = if st == 0 { run::subst_text(&o) } else { String::new() };
        if s.is_empty() {
            die("no agent session is running; pulsar agent sessions lists the ended ones, and pulsar agent attach <name> brings one back");
        }
    }
    if !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        die(&format!("not a session name: '{s}'"));
    }
    if common::have("tmux") && atmux_running(&s) {
        agent_tmux_attach(&s);
    }
    let Some(agent) = session_get(&s, "agent") else { die(&format!("no session called {s} (pulsar agent sessions lists them)")) };
    if crate::agents::agent_row(&agent).is_none() {
        die(&format!("{s} ran {agent}, which Pulsar no longer knows"));
    }
    // AGENT_RUN_TITLE and AGENT_RUN_PROMPT: never set on this path, so
    // whatever the environment has
    let title = common::env_str("AGENT_RUN_TITLE");
    let prompt = common::env_str("AGENT_RUN_PROMPT");
    agent_tmux(&s, &agent, "", false, "", false, &[], &title, &prompt)
}
