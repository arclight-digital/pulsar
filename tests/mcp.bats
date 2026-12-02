#!/usr/bin/env bats
# pulsar-mcp: the MCP protocol it speaks, and that each tool is the CLI's
# own --json answer. The CLI is stubbed to record what it was asked.

setup() {
    # the session these tests run in, if any, is not the one under test
    unset PULSAR_SESSION_RECORD
    MCP="${PULSAR_MCP:-${BATS_TEST_DIRNAME}/../scripts/pulsar-mcp}"
    export PULSAR_CLI="${BATS_TEST_TMPDIR}/pulsar"
    export CLI_LOG="${BATS_TEST_TMPDIR}/cli.log"
    export PULSAR_AGENTS_MD="${BATS_TEST_DIRNAME}/../system_files/usr/share/pulsar/AGENTS.md"
    cat > "$PULSAR_CLI" <<'SH'
#!/bin/sh
echo "$*" >> "$CLI_LOG"
case "$*" in
    # as the CLI does: the session's record, when the agent's environment names one
    "agent whoami") if [ -n "${WHOAMI:-}" ]; then echo "$WHOAMI"
        elif [ -n "${PULSAR_SESSION_RECORD:-}" ]; then basename "$PULSAR_SESSION_RECORD" .session
        else echo "not in an agent session" >&2; exit 1; fi ;;
    "--json agent sessions") echo '[{"name":"a","agent":"claude","state":"running","dir":"/p","usage":{"x":1},"archived":null},{"name":"old","archived":5}]' ;;
    *"update --check"*) echo '{"status":"available"}'; exit 10 ;;
    *doctor*) echo '{"checks":[],"ok":false}'; exit 1 ;;
    *) echo '{"ok":true}' ;;
esac
SH
    chmod +x "$PULSAR_CLI"
}

fail() { echo "$*" >&2; return 1; }

# send JSON-RPC lines, get the replies back one per line
rpc() { printf '%s\n' "$@" | python3 "$MCP"; }
init='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}'

@test "initialize names the server and keeps a protocol version it knows" {
    run rpc "$init"
    echo "$output" | jq -e '.result.serverInfo.name == "pulsar" and .result.protocolVersion == "2025-06-18" and .result.capabilities.tools'
    run rpc '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}'
    echo "$output" | jq -e '.result.protocolVersion == "2025-06-18"'
}

@test "notifications get no reply, and an unknown method is method-not-found" {
    run rpc '{"jsonrpc":"2.0","method":"notifications/initialized"}' '{"jsonrpc":"2.0","id":7,"method":"nope"}'
    [ "$(echo "$output" | grep -c .)" -eq 1 ]
    echo "$output" | jq -e '.id == 7 and .error.code == -32601'
}

@test "the tools that change things are marked so (the agent's own prompt asks), and none of them is a root command" {
    run rpc '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'
    echo "$output" | jq -e '[.result.tools[] | select(.annotations.readOnlyHint | not) | .name] == ["session_message","job_start","machine_job","machine_run","machine_fetch","job_stop","theme_set"]'
    for n in update rollback checkpoint guard pin pin_on; do
        echo "$output" | jq -e --arg n "$n" '[.result.tools[].name] | index($n) == null'
    done
}

@test "a tool is the CLI's --json answer, and exit codes that are answers are not errors" {
    run rpc '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"doctor","arguments":{"check":"crashes"}}}' \
            '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"update_check","arguments":{}}}'
    echo "$output" | jq -s -e '.[0].result.isError == false and .[1].result.isError == false
        and (.[1].result.content[0].text | fromjson | .status) == "available"'
    grep -qx -- "--json doctor crashes" "$CLI_LOG"
    grep -qx -- "--json update --check" "$CLI_LOG"
}

@test "theme_set passes a slug and no flags it did not mean" {
    run rpc '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"theme_set","arguments":{"theme":"nord","variant":"dark"}}}' \
            '{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"theme_set","arguments":{"theme":"--help"}}}'
    grep -qx "theme set nord --no-restart --variant dark" "$CLI_LOG"
    [ "$(grep -c "theme set" "$CLI_LOG")" -eq 1 ]
    echo "$output" | jq -s -e '.[1].result.isError == true'
}

@test "the guide is a resource" {
    run rpc '{"jsonrpc":"2.0","id":8,"method":"resources/read","params":{"uri":"pulsar://guide"}}' \
            '{"jsonrpc":"2.0","id":9,"method":"resources/read","params":{"uri":"pulsar://nope"}}'
    echo "$output" | jq -s -e '(.[0].result.contents[0].text | startswith("# This machine runs Pulsar")) and .[1].error.code == -32602'
}

@test "a line that is not JSON gets a parse error, and the server keeps going" {
    run rpc 'not json' "$init"
    echo "$output" | jq -s -e '.[0].error.code == -32700 and .[1].result.serverInfo.name == "pulsar"'
}

@test "run by hand in a terminal it says what it is, and Ctrl-C leaves no traceback" {
    # waits for the banner (bounded) before Ctrl-C, and never blocks on a read:
    # a fixed sleep raced a slow start on a loaded builder and hung the run
    run timeout 30 python3 - "$MCP" <<'PY'
import os, pty, select, signal, subprocess, sys, time
m, s = pty.openpty()
# Ctrl-C as a terminal has it: a parallel test run starts tests with SIGINT
# ignored, as a shell does background jobs, and the child would inherit that
p = subprocess.Popen(["python3", sys.argv[1]], stdin=s, stdout=s, stderr=s,
                     preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_DFL))
os.close(s)
out, end = b"", time.time() + 20
def drain(until):
    global out
    while time.time() < until:
        r, _, _ = select.select([m], [], [], 0.2)
        if r:
            try:
                chunk = os.read(m, 4096)
            except OSError:
                return
            if not chunk:
                return
            out += chunk
        if until is end and b"waiting for JSON-RPC" in out:
            return
drain(end)
p.send_signal(signal.SIGINT)
p.wait(timeout=10)
drain(time.time() + 0.5)
print(out.decode(errors="replace"), "exit", p.returncode)
PY
    [[ "$output" == *"waiting for JSON-RPC"* ]]
    [[ "$output" != *Traceback* ]]
    [[ "$output" == *"exit 130"* ]]
}


@test "sessions: this machine's, archived left out, and which one is calling" {
    WHOAMI=me run rpc '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"sessions","arguments":{}}}'
    [ "$(echo "$output" | jq -r '.result.content[0].text | fromjson | [.you, (.sessions | map(.name) | join(","))] | join("|")')" = "me|a" ] || fail "$output"
    [ "$(echo "$output" | jq -r '.result.content[0].text | fromjson | .sessions[0] | has("usage")')" = false ]
}

@test "session_read, session_message and jobs pass names that can't be options, and messages say who sent them" {
    WHOAMI=me run rpc \
        '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"session_read","arguments":{"name":"a","lines":20}}}' \
        '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"session_message","arguments":{"name":"a","text":"--now hi"}}}' \
        '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"session_read","arguments":{"name":"--now"}}}' \
        '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"job_start","arguments":{"command":["python3","train.py","--epochs","3"],"dir":"/p","name":"train"}}}' \
        '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"job_start","arguments":{"command":"rm -rf ~"}}}' \
        '{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"job_log","arguments":{"name":"train","lines":5}}}' \
        '{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"job_stop","arguments":{"name":"train"}}}'
    grep -qx -- "--json agent read a --lines 20" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    grep -qx -- "agent send a --from me -- --now hi" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    grep -qx -- "job run --name train --dir /p --notify me -- python3 train.py --epochs 3" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    grep -qx -- "job log train --lines 5" "$CLI_LOG"
    grep -qx -- "job stop train" "$CLI_LOG"
    ! grep -q -- "read --now" "$CLI_LOG"
    [ "$(grep -c '^job run' "$CLI_LOG")" -eq 1 ]
    [ "$(echo "$output" | jq -s -r '.[2].result.isError, .[4].result.isError' | paste -sd' ')" = "true true" ]
    # outside a session: a message can't say who sent it, so it isn't sent; a job just isn't watched for you
    : > "$CLI_LOG"
    run rpc '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"session_message","arguments":{"name":"a","text":"x"}}}' \
            '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"job_start","arguments":{"command":["make"],"notify_me":true}}}'
    ! grep -q -- "agent send" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    [ "$(echo "$output" | jq -s -r '.[0].result.isError')" = true ] || fail "$output"
    grep -qx -- "job run -- make" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
}


@test "inbox is the calling session's; replies name the message they answer, and only an id can be one" {
    WHOAMI=me run rpc \
        '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"inbox","arguments":{"unread":true}}}' \
        '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"session_message","arguments":{"name":"a","text":"done","reply_to":"m17-ab12"}}}' \
        '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"session_message","arguments":{"name":"a","text":"x","reply_to":"--now"}}}'
    grep -qx -- "--json agent inbox me --unread" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    grep -qx -- "agent send a --from me --reply-to m17-ab12 -- done" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    [ "$(grep -c '^agent send' "$CLI_LOG")" -eq 1 ] || fail "$(cat "$CLI_LOG")"
    [ "$(echo "$output" | jq -s -r '.[2].result.isError')" = true ]
    # outside a session there is no inbox to read
    : > "$CLI_LOG"
    run rpc '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"inbox","arguments":{}}}'
    [ "$(echo "$output" | jq -r '.result.isError')" = true ] || fail "$output"
    ! grep -q 'agent inbox' "$CLI_LOG"
}


@test "machine tools: work to another machine only with names that can't be options, and how it ends to this session" {
    WHOAMI=me run rpc \
        '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"machines","arguments":{}}}' \
        '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"machine_job","arguments":{"machine":"desk","command":["python3","train.py"],"name":"train"}}}' \
        '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"machine_run","arguments":{"machine":"desk","agent":"claude","prompt":"--version please","sandbox":false}}}' \
        '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"machine_fetch","arguments":{"machine":"desk","session":"s1","dir":"/p"}}}' \
        '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"machine_job","arguments":{"machine":"-oProxyCommand=x","command":["true"]}}}' \
        '{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"machine_job","arguments":{"machine":"desk","command":"rm -rf ~"}}}' \
        '{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"machine_run","arguments":{"machine":"desk","agent":"--x","prompt":"p"}}}' \
        '{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"machine_fetch","arguments":{"machine":"desk","session":"-s"}}}' \
        '{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"machine_job","arguments":{"machine":"desk","command":["true"],"dir":"-x"}}}' \
        '{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"machine_run","arguments":{"machine":"desk","agent":"claude","prompt":"p","name":"a b"}}}'
    grep -qx -- "--json machine check" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    grep -qx -- "machine job desk --name train --notify me -- python3 train.py" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    grep -qx -- "machine run desk claude --stage --prompt --version please" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    grep -qx -- "machine fetch desk s1 --dir /p" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    [ "$(grep -c '^machine ' "$CLI_LOG")" -eq 3 ] || fail "$(cat "$CLI_LOG")"
    [ "$(echo "$output" | jq -s -r '[.[4,5,6,7,8,9].result.isError] | all')" = true ] || fail "$output"
}


@test "session_message reaches a session on another machine by <session>@<machine>, and only that shape" {
    WHOAMI=me run rpc \
        '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"session_message","arguments":{"name":"train@desk","text":"done?"}}}' \
        '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"session_message","arguments":{"name":"train@-o","text":"x"}}}' \
        '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"session_message","arguments":{"name":"a@b@c","text":"x"}}}'
    grep -qx -- "agent send train@desk --from me -- done?" "$CLI_LOG" || fail "$(cat "$CLI_LOG")"
    [ "$(grep -c '^agent send' "$CLI_LOG")" -eq 1 ] || fail "$(cat "$CLI_LOG")"
}


# An agent in the agents toolbox, as the host sees it: the agent (its record
# in its environment) under conmon (the environment of whoever ran toolbox
# run), and flatpak-spawn with a scrubbed environment (as Codex starts its
# servers) holding the socket it handed over as stdin. The server runs under
# flatpak-session-helper, outside that tree. Here python3 plays each part,
# run through a link of that part's name.
box() {
    local helper=$1 boxed=${2:-}
    local t=$BATS_TEST_TMPDIR py; py=$(command -v python3)
    ln -sf "$py" "$t/conmon"; ln -sf "$py" "$t/flatpak-session-helper"
    cat > "$t/box.py" <<'PY'
import os, socket, subprocess, sys
role, py, helper, mcp = sys.argv[1:5]
me = os.path.abspath(__file__)
if role == "conmon":
    env = {k: v for k, v in os.environ.items() if k != "PULSAR_SESSION_RECORD"}
    if os.environ.get("BOXED"):
        env["PULSAR_SESSION_RECORD"] = os.environ["BOXED"]
    sys.exit(subprocess.call([py, me, "agent", py, helper, mcp], env=env))
if role == "agent":
    a, b = socket.socketpair()
    spawn = subprocess.Popen(["/bin/sleep", "30"], stdin=b, env={})
    env = {k: v for k, v in os.environ.items() if k != "PULSAR_SESSION_RECORD"}
    srv = subprocess.Popen([helper, me, "helper", py, helper, mcp], stdin=b, stdout=subprocess.PIPE, env=env)
    b.close()
    a.sendall(b'{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"inbox","arguments":{}}}\n')
    a.shutdown(socket.SHUT_WR)
    sys.stdout.write(srv.stdout.read().decode())
    srv.wait(); spawn.kill()
if role == "helper":
    p = subprocess.Popen([py, mcp])
    os.close(0)
    sys.exit(p.wait())
PY
    PULSAR_SESSION_RECORD="$t/sessions/outer.session" BOXED="$boxed" \
        "$t/conmon" "$t/box.py" conmon "$py" "$helper" "$MCP"
}

@test "an agent in the toolbox is known by its session, though flatpak-spawn passes on nothing" {
    run box "$BATS_TEST_TMPDIR/flatpak-session-helper" "$BATS_TEST_TMPDIR/sessions/boxed.session"
    grep -qx -- "--json agent inbox boxed" "$CLI_LOG" || fail "$output; $(cat "$CLI_LOG")"
    [ "$(echo "$output" | jq -r '.result.isError')" = false ] || fail "$output"
}

@test "only under flatpak-session-helper, and never by the shell that ran toolbox run" {
    # not started through flatpak-spawn: the caller is its parent, which the CLI walks
    run box "$(command -v python3)" "$BATS_TEST_TMPDIR/sessions/boxed.session"
    [ "$(echo "$output" | jq -r '.result.isError')" = true ] || fail "$output"
    # an agent in no session, started by toolbox run from one's shell
    : > "$CLI_LOG"
    run box "$BATS_TEST_TMPDIR/flatpak-session-helper"
    [ "$(echo "$output" | jq -r '.result.isError')" = true ] || fail "$output"
    [ "$(grep -c 'agent inbox' "$CLI_LOG")" -eq 0 ] || fail "$(cat "$CLI_LOG")"
}
