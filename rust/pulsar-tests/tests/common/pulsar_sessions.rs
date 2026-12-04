// How a case of tests/pulsar/sessions.rs runs: as its bats case did.
//
// The case gets slice 2's harness (crate::agents::pulsar_2's Ctx): a folder
// of its own (BATS_TEST_TMPDIR), the manifest and df stand-in bats' setup()
// made, PULSAR_CLI as the CLI ($PULSAR, not exported, and PULSAR_CLI kept
// from the CLI), and a PATH of its stand-ins and links to named harmless
// tools, never /usr/bin or /bin (the tmux these cases drive is linked by
// name, and a case that needs it skips where there is none, as it did).
// Every child runs with RLIMIT_CORE 0. The environment its first line set
// up (sandbox_env, tmux_env, notify_env, undo_env) is the harness's; the
// rest of the case runs in bash under -e, as bats ran its body: bats' run
// (status, output, lines), skip, and the helpers of tests/pulsar.bats the
// cases call, word for word (PRELUDE). Its teardown runs however the case
// ends: the tmux servers the case started in its own folder are killed.
// A skip is pulsar_tests::skip's.
#![allow(dead_code)]

use crate::agents::pulsar_2::*;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What a case's first line set up.
pub enum Env {
    /// nothing: the suite's setup() alone
    Bare,
    Sandbox,
    Tmux,
    Notify,
    Undo,
}

/// The tools these cases run beyond the harness's list: a real tmux (the
/// messaging cases' sessions, on servers of their own in the case's folder)
/// and what its panes and the cases' pipelines run.
const MORE_TOOLS: &[&str] = &["tmux", "stty", "pkill", "script", "tput", "xxd", "fuser", "ss", "renice", "chrt", "unshare"];

static N: AtomicUsize = AtomicUsize::new(0);

/// bats' run, skip and the case's own number, ahead of the helpers.
const BATS: &str = r####"
run() {
    local expected_rc= keep_empty_lines= separate=
    while [[ $# -gt 0 ]] && [[ $1 == -* || $1 == '!' ]]; do
        case "$1" in
        '!') expected_rc=-1 ;;
        -[0-9]*) expected_rc=${1#-} ;;
        --keep-empty-lines) keep_empty_lines=1 ;;
        --separate-stderr) separate=1 ;;
        --) shift; break ;;
        *) printf "Usage error: unknown flag '%s'" "$1" >&2; return 1 ;;
        esac
        shift
    done
    local origFlags="$-"
    set +eET
    if [[ -n $separate ]]; then
        local errf; errf=$(mktemp "${BATS_TEST_TMPDIR}/separate-stderr-XXXXXX")
        output="$("$@" 2>"$errf")" && status=0 || status=$?
        read -d '' -r stderr <"$errf" || true
        IFS=$'\n' read -d '' -r -a stderr_lines <<<"$stderr" || true
    elif [[ -n $keep_empty_lines ]]; then
        output="$("$@" 2>&1; status=$?; printf .; exit $status)" && status=0 || status=$?
        output="${output%.}"
    else
        output="$("$@" 2>&1)" && status=0 || status=$?
    fi
    if [[ -n $keep_empty_lines ]]; then
        lines=()
        if [[ -n "$output" ]]; then
            local l in=${output%$'\n'}
            while IFS= read -r l; do lines+=("$l"); done <<<"$in"
        fi
    else
        IFS=$'\n' read -d '' -r -a lines <<<"$output" || true
    fi
    # bats' `set "-$origFlags"`, less what `bash -c` adds to $- (c, which
    # set refuses: it would leave -e off for the rest of the case)
    [[ $origFlags != *e* ]] || set -e
    [[ $origFlags != *E* ]] || set -E
    [[ $origFlags != *T* ]] || set -T
    if [[ -n "$expected_rc" ]]; then
        if [[ "$expected_rc" = -1 ]]; then
            [[ "$status" -ne 0 ]] || { printf '%s\n' "$output"; return 1; }
        elif [ "$status" -ne "$expected_rc" ]; then
            printf '%s\n' "$output"; return 1
        fi
    fi
    return 0
}
# the case ends here, skipped: the Rust side says so (pulsar_tests::skip)
skip() { printf '%s' "${1:-}" > "${BATS_TEST_TMPDIR}/.skipped"; exit 0; }
"####;

/// The helpers of tests/pulsar.bats the cases call, word for word.
const PRELUDE: &str = r####"
fail() { printf '%s\n' "$*" >&2; return 1; }
teardown() {
    [ -z "${XDG_RUNTIME_DIR:-}" ] || case "$XDG_RUNTIME_DIR" in /tmp/pst.*) rm -rf "$XDG_RUNTIME_DIR" ;; esac
    # tmux servers a test started in its own folder (TMUX_TMPDIR), even when
    # it failed before cleaning up: a live one keeps bats from finishing
    local sock
    for sock in "${BATS_TEST_TMPDIR}"/tmux-*/*; do
        [ -S "$sock" ] && tmux -S "$sock" kill-server 2>/dev/null || true
    done
}
rec_id() { sed -n 's/^id=//p' "${REC}/$1.session"; }
pane() { cat "${TMUX_LIVE}/$1"; }
# What the agent itself is handed: the pane's exact argv (NUL-separated, so
# nothing is split or filtered), from the -- that `agent run` ends its own
# options with. The --settings JSON is shown as {settings}. One per line.
agent_args() {
    local -a p; local i a seen=0 prev=""
    mapfile -d '' -t p < "${TMUX_LIVE}/.$1.argv"
    for a in "${p[@]}"; do
        if [ "$seen" = 0 ]; then [ "$a" != -- ] || seen=1; continue; fi
        if [ "$prev" = --settings ]; then printf '{settings}\n'; else printf '%s\n' "$a"; fi
        prev=$a
    done
    [ "$seen" = 1 ] || { echo "no -- in the pane: ${p[*]}" >&2; return 1; }
}
# AGENT_TMUX_PANE, what a session's pane runs, as the CLI has it (a raw
# string in rust/pulsar-cli/src: r#"..."#), for cases that start a pane of
# their own
agent_tmux_pane() {
    AGENT_TMUX_PANE=$(awk '/AGENT_TMUX_PANE: &str = r#"/ { sub(/.*AGENT_TMUX_PANE: &str = r#"/, ""); on = 1 }
        on { if (sub(/"#;$/, "")) { print; exit } print }' "${BATS_TEST_DIRNAME}"/../rust/pulsar-cli/src/*.rs)
    [[ "$AGENT_TMUX_PANE" == *'exec "${SHELL:-/bin/bash}" -l' ]] || fail "no AGENT_TMUX_PANE in rust/pulsar-cli/src: $AGENT_TMUX_PANE"
}
# the agent's turn: edits, deletes, adds, and build output git ignores
agent_works() {
    printf 'agent\n' >> edited.txt; rm gone.txt '[a]'; printf 'new\n' > added.txt
    mkdir -p deep/er; printf 'n\n' > deep/er/new.txt; printf 'z\n' > untracked.txt
    mkdir -p build; printf 'o\n' > build/out.o
}
# Claude's turn ends in session $1: its Stop hook's note, then its bell
# (agent notify), which snapshots the files in the background; waits for
# snapshot number $2
turn_ends() {
    local id; id=$(sed -n 's/^id=//p' "${REC}/$1.session")
    mkdir -p "${HOME}/.local/state/pulsar/agent-alerts"
    echo '{"hook_event_name":"Stop"}' > "${HOME}/.local/state/pulsar/agent-alerts/${id}.json"
    "$PULSAR" agent notify "$1"
    local i; for i in $(seq 50); do
        [ "$(git for-each-ref --format=x "refs/pulsar/turn/$1/" | wc -l)" -ge "$2" ] && return 0
        sleep 0.1
    done
    fail "no snapshot $2 of $1's turns"
}
sd_arg() { local -a a; mapfile -d '' -t a < "$SD_ARGS"; local i; for i in "${!a[@]}"; do [ "${a[$i]}" = sh ] && [ "${a[$((i - 1))]}" != -- ] && { printf '%s' "${a[$((i + $1))]}"; return; }; done; }
# A stand-in for the MCP server (rust/pulsar-mcp, which this suite's
# container does not have): an executable that says how it was run. Prints
# its path.
mcp_stand_in() {
    local f="${BATS_TEST_TMPDIR}/pulsar-mcp"
    # shellcheck disable=SC2016 # the stand-in's own $*, written as is
    printf '#!/bin/sh\nprintf "%%s\\n" "args=$*" "cli=$PULSAR_CLI" "guide=$PULSAR_AGENTS_MD"\n' > "$f"
    chmod +x "$f"
    printf '%s\n' "$f"
}
# sessions talking to each other: a real tmux on servers of the test's own;
# tmux is wrapped so a test can say someone is looking at a session
msg_env() {
    [ "$(id -u)" -eq 0 ] && skip "agent commands refuse root; these run as a user"
    command -v tmux >/dev/null || skip "needs tmux"
    export HOME="${BATS_TEST_TMPDIR}/home" STUB="${BATS_TEST_TMPDIR}/stub"
    export PULSAR_AGENT_TMUX_SOCKET="msg-$$-${BATS_TEST_NUMBER}" PULSAR_AGENT_SESSIONS="${BATS_TEST_TMPDIR}/rec"
    export PULSAR_JOB_TMUX_SOCKET="job-$$-${BATS_TEST_NUMBER}" PULSAR_JOBS="${BATS_TEST_TMPDIR}/jobs"
    export NOTES="${BATS_TEST_TMPDIR}/notes" PULSAR_AGENT_TMUX_CONF=/dev/null
    export PULSAR_AGENT_CONF="${BATS_TEST_TMPDIR}/agent.conf" PULSAR_AGENT_PROJECTS="${BATS_TEST_TMPDIR}/agent-projects"
    # the servers' sockets in the test's own folder, gone with it
    export TMUX_TMPDIR="$BATS_TEST_TMPDIR"
    mkdir -p "$HOME" "$STUB" "$PULSAR_AGENT_SESSIONS"
    local real; real=$(command -v tmux)
    cat > "${STUB}/tmux" <<SH
#!/bin/sh
case " \$* " in
    *" list-clients "*) [ -z "\${FAKE_WATCHING:-}" ] || { printf '%s\t%s\n' "\$FAKE_WATCHING" "\${FAKE_FLAGS:-attached,focused,UTF-8}"; exit 0; } ;;
esac
exec "$real" "\$@"
SH
    printf '#!/bin/sh\necho "$*" >> "%s"\n' "$NOTES" > "${STUB}/notify-send"
    printf '#!/bin/sh\nexit 1\n' > "${STUB}/systemd-run"
    chmod +x "${STUB}"/*
    export PATH="${STUB}:${PATH}"
    T=(tmux -L "$PULSAR_AGENT_TMUX_SOCKET")
}
msg_teardown() { tmux -L "$PULSAR_AGENT_TMUX_SOCKET" kill-server 2>/dev/null || true; tmux -L "$PULSAR_JOB_TMUX_SOCKET" kill-server 2>/dev/null || true; }
# a session whose "agent" echoes what it is sent
msg_session() {
    printf 'agent=claude\ndir=%s\nid=sid-%s\n' "$HOME" "$1" > "${PULSAR_AGENT_SESSIONS}/$1.session"
    "${T[@]}" new-session -d -s "$1" -x 120 -y 30 "stty -echo; cat"
}
# what Claude's hook last said for session $1: Stop, or Notification of a type
claude_said() {
    mkdir -p "${HOME}/.local/state/pulsar/agent-alerts"
    jq -n -c --arg e "$2" --arg t "${3:-}" '{hook_event_name: $e} + (if $t == "" then {} else {notification_type: $t} end)' \
        > "${HOME}/.local/state/pulsar/agent-alerts/sid-$1.json"
}
pane_of() { "${T[@]}" capture-pane -p -J -t "=$1:"; }
# Claude's Stop hook command, as Pulsar gives it to Claude for conversation $1
stop_hook() {
    claude_settings "$1" "${4:-off}" | jq -r ".hooks.${2:-Stop}[${3:-0}].hooks[0].command"
}
# the --settings Pulsar gives Claude: claude_settings <id> [<sandbox on|off>],
# from a start of the session that holds that conversation
claude_settings() {
    local -a a; local i
    mapfile -d '' -t a < <(start_argv claude "--${2:-off}" "id=$1") || return 1
    for ((i = 0; i < ${#a[@]}; i++)); do
        [ "${a[i]}" != --settings ] || { printf '%s\n' "${a[i + 1]}"; return 0; }
    done
    echo "no --settings in the start: ${a[*]}" >&2; return 1
}
# start_argv <agent> --on|--off [<record line>]: what `pulsar agent run
# <agent> --tmux` hands the pane (NUL-separated), from a start in a folder of
# its own: its own sessions' records (one for the session, with the line
# given, when there is one), scratch, sandbox homes and Claude config, and a
# tmux stand-in that keeps the pane's argv and runs nothing. The HOME is the
# caller's: agy's hooks.json is written there.
start_argv() {
    local d mode=--no-sandbox
    [ "$2" != --on ] || mode=--sandbox
    d=$(mktemp -d "${BATS_TEST_TMPDIR}/start.XXXXXX")
    mkdir -p "$d/bin" "$d/rec" "$d/proj"
    printf '%s\n' '#!/bin/sh' 'case " $* " in' \
        '  *" has-session "*) exit 1 ;;' \
        '  *" new-session "*) for a; do case "$a" in PULSAR_PANE_ARGV=*) cp "${a#PULSAR_PANE_ARGV=}" "${0%/bin/tmux}/argv" ;; esac; done ;;' \
        'esac' 'exit 0' > "$d/bin/tmux"
    chmod +x "$d/bin/tmux"
    [ -z "${3:-}" ] || printf 'agent=%s\ndir=%s\n%s\n' "$1" "$d/proj" "$3" > "$d/rec/s.session"
    ( cd "$d/proj" && env -u TMUX -u PULSAR_SESSION_RECORD -u PULSAR_TTY -u XDG_STATE_HOME -u XDG_DATA_HOME \
        PATH="$d/bin:$PATH" CLAUDE_CONFIG_DIR="$d/claude" PULSAR_AGENT_SESSIONS="$d/rec" PULSAR_AGENT_SCRATCH="$d/scratch" \
        PULSAR_SANDBOX_HOMES="$d/sbx" PULSAR_AGENT_TMUX_CONF=/dev/null \
        "$PULSAR" agent run "$1" "$mode" --tmux s </dev/null >"$d/out" 2>&1 ) \
        || { cat "$d/out" >&2; return 1; }
    [ -f "$d/argv" ] || { echo "the start of $1 started no pane:" >&2; cat "$d/out" >&2; return 1; }
    cat "$d/argv"
}
# agy's Stop hook command (or another event's: agy_hook PreInvocation), as
# Pulsar installs it in ~/.gemini/config/hooks.json
agy_hook() {
    start_argv agy --off >/dev/null || return 1
    jq -r --arg e "${1:-Stop}" '.pulsar[$e][0].command' "${HOME}/.gemini/config/hooks.json"
}
# A real tmux client in a pseudo-terminal, as the app's terminal is: attaches
# to $2 on server $1, then takes "in" / "out" (focus) and "quit" from fifo $3.
pty_client() {
    python3 - "$1" "$2" "$3" <<'PY' &
import os, pty, select, sys, time
sock, target, fifo = sys.argv[1:4]
pid, fd = pty.fork()
if pid == 0:
    os.environ["TERM"] = "xterm-256color"
    os.execvp("tmux", ["tmux", "-L", sock, "attach-session", "-t", "=" + target])
ctl = os.open(fifo, os.O_RDONLY | os.O_NONBLOCK)
buf = b""
while True:
    r, _, _ = select.select([fd, ctl], [], [], 0.2)
    if fd in r:
        try:
            os.read(fd, 65536)
        except OSError:
            break
    if ctl in r:
        buf += os.read(ctl, 64)
        while b"\n" in buf:
            cmd, buf = buf.split(b"\n", 1)
            if cmd == b"in": os.write(fd, b"\x1b[I")
            elif cmd == b"out": os.write(fd, b"\x1b[O")
            elif cmd == b"quit":
                os.kill(pid, 9); sys.exit(0)
PY
}
alert_of() { tmux -L "$PULSAR_AGENT_TMUX_SOCKET" show-options -v -t "=$1:" @pulsar-alert 2>/dev/null || true; }
alert_becomes() { local i; for i in $(seq 50); do [ "$(alert_of "$1")" = "$2" ] && return 0; sleep 0.1; done; return 1; }
"####;

/// `'...'`: a value as one bash word
fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Runs one case: `body` is its bats body, less the environment line `env`
/// stands for.
pub fn case(env: Env, body: &str) {
    let mut t = Ctx::setup();
    for tool in MORE_TOOLS {
        if Path::new(&t.tools.join(tool)).exists() {
            continue;
        }
        for d in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
            let p = Path::new(d).join(tool);
            if p.exists() {
                symlink(&p, t.tools.join(tool));
                break;
            }
        }
    }
    let ready = match env {
        Env::Bare => true,
        Env::Sandbox => t.sandbox_env(),
        Env::Tmux => t.tmux_env(),
        Env::Notify => t.notify_env(),
        Env::Undo => t.undo_env(),
    };
    if !ready {
        return;
    }
    let n = N.fetch_add(1, Ordering::SeqCst) + 1;
    let mut s = String::from("set -eE\n");
    s += BATS;
    s += PRELUDE;
    s += &format!("export BATS_TEST_TMPDIR={}\n", q(&t.tmp.display().to_string()));
    s += &format!("export BATS_TEST_DIRNAME={}\n", q(&t.dir.display().to_string()));
    s += &format!("export BATS_TEST_NUMBER={n}\n");
    s += &format!("PULSAR={}\n", q(&t.pulsar.display().to_string()));
    let mut vars: Vec<_> = t.v.iter().map(|(k, v)| (k.to_string(), v.display().to_string())).collect();
    vars.sort();
    for (k, v) in vars {
        s += &format!("{k}={}\n", q(&v));
    }
    s += "trap teardown EXIT\n";
    s += "bats_case() {\n";
    s += body;
    s += "}\nbats_case\n";
    let o = t.run(t.tool("bash"), &["-c", &s]);
    let skipped = t.tmp.join(".skipped");
    if exists(&skipped) {
        pulsar_tests::skip(&read(&skipped));
        return;
    }
    assert_eq!(o.status, 0, "{}", o.output);
}
