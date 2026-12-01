# shellcheck shell=bash
# Part of pulsar (cli/pulsar reads it): sessions reading and messaging each other: send, inbox, mail, the log.

# ---------------------------------------------------------------------------
# agent read / send / whoami -- one session looking at, and talking to,
# another. What an agent reads is the session's screen, scrollback included:
# every agent has one, and it is what the user sees. What it sends goes into
# the message log and the other session's inbox. Then the delivery setting
# (delivery in agent.conf; Agents > Preferences) decides:
#   human (Human-Driven, the default): that's all. Pulsar never types it into
#     that agent's prompt, never wakes the agent with it and never hands it
#     over from a hook. It reaches the agent only when you let it: Paste into
#     prompt in the Agents app (then your Enter), or you telling the agent
#     to read its inbox. No agent's turn starts without you.
#   automatic: it goes in on its own, labelled, at the end of the agent's
#     turn: Claude's Stop hook keeps it going with the message, and a
#     background hook wakes it when it sits idle; agy's Stop hook does the
#     same; Codex and opencode get it typed into their prompt, only when
#     they sit at it after a turn and nobody is looking at the session.
#     Never on a permission question. A sandboxed session keeps its
#     messages staged: every sandboxed session can write the files that say
#     when its turn ended.
# Every message is logged; one session may send another 10 in 10 minutes
# (message_cap in agent.conf), and messages = off stops them.
# ---------------------------------------------------------------------------
MSG_LOG="${AGENT_SESSIONS}/messages.log"
# The message log as JSON lines, one a line, a damaged line left out (an
# interrupted append mustn't stop the cap or blank every inbox).
msg_log_json() {
    [ -f "$MSG_LOG" ] || return 0
    jq -c -R 'fromjson? // empty | select(type == "object")' "$MSG_LOG"
}
# kept to the last 10000 messages once it passes 20000
msg_log_trim() {
    [ -f "$MSG_LOG" ] && [ "$(wc -l < "$MSG_LOG")" -gt 20000 ] || return 0
    tail -n 10000 "$MSG_LOG" > "${MSG_LOG}.tmp" && mv -f "${MSG_LOG}.tmp" "$MSG_LOG"
}

# The Agents app's inbox: deleted messages, "<id> <when>" a line, kept
# MSG_TRASH_DAYS days, then taken out of the log for good. A deleted
# message reaches no agent: no listing, count or --take shows it.
MSG_TRASH="${AGENT_SESSIONS}/messages.trash"
MSG_TRASH_DAYS=${PULSAR_MSG_TRASH_DAYS:-30}
case "$MSG_TRASH_DAYS" in ''|*[!0-9]*) MSG_TRASH_DAYS=30 ;; esac
msg_trashed() { [ ! -f "$MSG_TRASH" ] || awk 'NF >= 1 { print $1 }' "$MSG_TRASH"; }

# m<time>-<64 random bits>: two messages in the same second never share one
msg_new_id() {
    local r; r=$(od -An -N8 -tx8 /dev/urandom 2>/dev/null | tr -d ' \n') || r=""
    [[ "$r" =~ ^[0-9a-f]{16}$ ]] || r=$(printf '%04x%04x%04x%04x' "$RANDOM" "$RANDOM" "$RANDOM" "$RANDOM")
    printf 'm%s-%s\n' "$1" "$r"
}

# one rewrite of the log or the trash at a time, and no append during one
msg_lock() {
    mkdir -p "$AGENT_SESSIONS"
    exec {msglockfd}>"${AGENT_SESSIONS}/messages.lock"
    flock -w 10 "$msglockfd" || die "the message log is busy; try again"
}

# Messages deleted before <cutoff> (now - MSG_TRASH_DAYS days by default)
# out of the log and the trash.
msg_purge() {
    [ -s "$MSG_TRASH" ] || return 0
    local cut=${1:-$(( $(date +%s) - MSG_TRASH_DAYS * 86400 ))} old
    old=$(awk -v c="$cut" 'NF >= 2 && $2 < c { print $1 }' "$MSG_TRASH")
    [ -n "$old" ] || return 0
    if [ -f "$MSG_LOG" ]; then
        jq -c -R --arg ids " $(tr '\n' ' ' <<<"$old") " \
            'fromjson? // empty | select(type == "object") | select(((.id // "") as $i | $i != "" and ($ids | contains(" \($i) "))) | not)' \
            "$MSG_LOG" > "${MSG_LOG}.tmp" && mv -f "${MSG_LOG}.tmp" "$MSG_LOG"
    fi
    awk -v c="$cut" 'NF >= 2 && $2 >= c' "$MSG_TRASH" > "${MSG_TRASH}.tmp" && mv -f "${MSG_TRASH}.tmp" "$MSG_TRASH"
}

# agent.conf: messages = on|off, message_cap = N (Agents > Preferences)
agent_conf_get() {
    [ -r "$AGENT_CONF" ] || return 1
    awk -F' *= *' -v k="$1" '$1 == k { v = $2 } END { if (v == "") exit 1; print v }' "$AGENT_CONF"
}
msg_cap() {
    local c=${PULSAR_MSG_CAP:-}
    [ -n "$c" ] || c=$(agent_conf_get message_cap) || c=10
    case "$c" in ''|*[!0-9]*|0) c=10 ;; esac
    printf '%s\n' "$c"
}

# human (the default) or automatic: see the top of this file
delivery_mode() {
    local d; d=$(agent_conf_get delivery) || d=human
    case "$d" in automatic) printf 'automatic\n' ;; *) printf 'human\n' ;; esac
}
# on or off (the default): a new session tells the others in its project
announce_mode() {
    local a; a=$(agent_conf_get announce) || a=off
    case "$a" in on) printf 'on\n' ;; *) printf 'off\n' ;; esac
}

# pulsar agent messages [on|off] [--cap N]: whether sessions may message each
# other, and how many in 10 minutes from one to another.
# pulsar agent messages delivery human|automatic: how a message reaches the
# agent. pulsar agent messages announce on|off: whether a session started in
# a folder tells the other sessions in its project (agent_announce).
agent_messages() {
    local usage="usage: pulsar agent messages [on|off] [--cap N] [delivery human|automatic] [announce on|off]"
    local onoff="" cap="" delivery="" announce=""
    while [ $# -gt 0 ]; do
        case "$1" in
            on|off) onoff=$1 ;;
            --cap) [ $# -ge 2 ] || die "$usage"; cap=$2; shift ;;
            delivery) [ $# -ge 2 ] || die "$usage"
                case "$2" in human|automatic) delivery=$2 ;; *) die "delivery is human or automatic" ;; esac
                shift ;;
            announce) [ $# -ge 2 ] || die "$usage"
                case "$2" in on|off) announce=$2 ;; *) die "announce is on or off" ;; esac
                shift ;;
            -h|--help) printf '%s\n' "$usage"; return 0 ;;
            *) die "$usage" ;;
        esac
        shift
    done
    case "$cap" in '') ;; *[!0-9]*|0) die "--cap is a number from 1" ;; esac
    [ -z "$onoff" ] || setting_write messages "$onoff" 0 ""
    [ -z "$cap" ] || setting_write message_cap "$cap" 0 ""
    [ -z "$announce" ] || setting_write announce "$announce" 0 ""
    if [ -n "$delivery" ]; then
        setting_write delivery "$delivery" 0 ""
        # back to Human-Driven: nothing is left where a hook would hand it over
        if [ "$delivery" = human ]; then
            local r
            for r in "$AGENT_SESSIONS"/*.session; do
                [ -e "$r" ] || continue
                mail_clear "$(basename "$r" .session)"
            done
        fi
    fi
    local now; now=$(agent_conf_get messages) || now=on
    if [ "${JSON:-0}" = 1 ]; then
        jq -n -c --arg m "$now" --argjson c "$(msg_cap)" --arg d "$(delivery_mode)" --arg a "$(announce_mode)" \
            '{messages: $m, message_cap: $c, delivery: $d, announce: $a}'
    else
        printf 'messages between sessions: %s, at most %s from one to another in 10 minutes\n' "$now" "$(msg_cap)"
        if [ "$(delivery_mode)" = automatic ]; then
            printf 'delivery: automatic (a message goes in at the end of the agent'"'"'s turn)\n'
        else
            printf 'delivery: human-driven (a message waits until you hand it over)\n'
        fi
        printf 'announce a new session to its project: %s\n' "$(announce_mode)"
    fi
}

# What the Agents app's Preferences show: the default agent, the installed
# ones, the global sandbox and push settings, and messages.
agent_settings() {
    [ $# -eq 0 ] || die "usage: pulsar agent settings"
    need jq
    local def inst sb push msgs n
    def=$(agent_default_name 2>/dev/null) || def=""
    inst=""
    while IFS=$'\t' read -r n _; do agent_command "$n" >/dev/null && inst+="${inst:+ }${n}"; done < <(agent_rows)
    sb=$(setting_resolve sandbox ""); sb=${sb%%$'\t'*}
    push=$(setting_resolve push ""); push=${push%%$'\t'*}
    msgs=$(agent_conf_get messages) || msgs=on
    if [ "${JSON:-0}" = 1 ]; then
        jq -n -c --arg d "$def" --arg i "$inst" --arg s "$sb" --arg p "$push" --arg m "$msgs" --argjson c "$(msg_cap)" \
            --arg dl "$(delivery_mode)" --arg an "$(announce_mode)" \
            '{default: (if $d == "" then null else $d end), installed: ($i | split(" ") | map(select(. != ""))),
              sandbox: $s, push: $p, messages: $m, message_cap: $c, delivery: $dl, announce: $an}'
    else
        printf 'default   %s\ninstalled %s\nsandbox   %s\npush      %s\nmessages  %s, at most %s in 10 minutes\ndelivery  %s\nannounce  %s\n' \
            "${def:-none}" "${inst:-none}" "$sb" "$push" "$msgs" "$(msg_cap)" "$(delivery_mode)" "$(announce_mode)"
    fi
}

agent_read() {
    local usage="usage: pulsar agent read <session> [--lines N] [--json]" n="" lines=80
    while [ $# -gt 0 ]; do
        case "$1" in
            --lines) [ $# -ge 2 ] || die "$usage"; lines=$2; shift ;;
            -h|--help) printf '%s\n' "$usage"; return 0 ;;
            -*) die "$usage" ;;
            *) [ -z "$n" ] || die "$usage"; n=$1 ;;
        esac
        shift
    done
    case "$n" in ''|*[!A-Za-z0-9_-]*) die "$usage" ;; esac
    case "$lines" in ''|*[!0-9]*) die "--lines wants a number" ;; esac
    [ "$lines" -le 2000 ] || lines=2000
    { have tmux && atmux_running "$n"; } || die "$n is not running (pulsar agent sessions)"
    local text
    text=$(atmux capture-pane -p -J -S "-${lines}" -t "=${n}:" 2>/dev/null | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}') \
        || die "could not read $n"
    if [ "${JSON:-0}" = 1 ]; then
        need jq
        jq -n -c --arg n "$n" --arg a "$(session_get "$n" agent || true)" --arg t "$text" \
            '{name: $n, agent: (if $a == "" then null else $a end), text: $t}'
    else
        printf '%s\n' "$text"
    fi
}

# Which session this is, for an agent (or its MCP server) asking: the pane's
# own record, else the tmux pane whose process this descends from.
agent_whoami() {
    local p pid name
    if [ -n "${PULSAR_SESSION_RECORD:-}" ]; then
        name=$(basename "$PULSAR_SESSION_RECORD" .session)
    elif have tmux; then
        local panes; panes=$(atmux list-panes -a -F '#{pane_pid} #{session_name}' 2>/dev/null | awk '$2 !~ /~/') || panes=""
        pid=$PPID
        while [ -n "$pid" ] && [ "$pid" -gt 1 ] 2>/dev/null; do
            name=$(awk -v p="$pid" '$1 == p { print $2; exit }' <<<"$panes")
            [ -z "$name" ] || break
            p=$(awk '/^PPid:/ { print $2 }' "/proc/${pid}/status" 2>/dev/null) || p=""
            pid=$p
        done
    fi
    [ -n "${name:-}" ] || die "not in an agent session"
    if [ "${JSON:-0}" = 1 ]; then jq -n -c --arg n "$name" '{name: $n}'; else printf '%s\n' "$name"; fi
}

agent_send() {
    local usage="usage: pulsar agent send <session> [--from <session>] [--reply-to <id>] <text> | --file <path> | --stdin"
    local to="" from="" text="" re="" job="" src=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --from) [ $# -ge 2 ] || die "$usage"; from=$2; shift ;;
            # the text from a file or stdin: the command line stays one
            # line, the same every time (an agent's "always allow" matches it)
            --file|--stdin|--job) [ "${AGENT_STAGE:-0}" = 0 ] || die "agent stage takes a message's text, not $1" ;;&
            --file) [ $# -ge 2 ] || die "$usage"; src=$2; shift ;;
            --stdin) src=- ;;
            # Pulsar's own notice that a job ended (job done), labelled so:
            # only from that job's own pane, which holds its token
            --job) [ $# -ge 2 ] || die "$usage"; job=$2; shift ;;
            # it typed the message in even while you watched; nothing is
            # typed while you watch now, whatever the delivery setting
            --now) die "--now is gone: a message goes in at the end of the agent's turn (Automatic delivery) or when you hand it over (Human-Driven)" ;;
            --reply-to) [ $# -ge 2 ] || die "$usage"; re=$2; shift ;;
            -h|--help) printf '%s\n' "$usage"; return 0 ;;
            --) shift; text="$*"; break ;;
            *) if [ -z "$to" ]; then to=$1; else text="$*"; break; fi ;;
        esac
        shift
    done
    if [ -n "$src" ]; then
        [ -z "$text" ] || die "the text is either on the command line or from --file/--stdin, not both"
        if [ "$src" = - ]; then
            text=$(cat) || die "could not read the text from stdin"
        else
            [ -f "$src" ] && [ -r "$src" ] || die "no file to read the text from: $src"
            text=$(cat -- "$src") || die "could not read $src"
        fi
    fi
    # <session>@<machine>: to a session on another of your machines, through
    # that machine's own `agent stage` (its inbox, its rules, its cap); from
    # <you>@<this machine's name>, so it says where it came from. An older
    # Pulsar there has no `agent stage` and refuses it: its `agent send`
    # types messages in, so none goes to it.
    if [[ "$to" == *@* ]]; then
        local rname=${to%@*} rm=${to##*@}
        case "$rname" in ''|-*|*[!A-Za-z0-9_-]*) die "$usage" ;; esac
        case "$rm" in ''|*[!a-z0-9-]*) die "$usage" ;; esac
        case "$from" in *[!A-Za-z0-9_-]*) die "--from is a session's name here" ;; esac
        [ -n "${text//[[:space:]]/}" ] || die "$usage"
        if [ "$(agent_conf_get messages || true)" = off ]; then
            die "messages between sessions are off (Agents > Preferences, or pulsar agent messages on)"
        fi
        local here; here=$(hostname -s 2>/dev/null | tr '[:upper:]' '[:lower:]' | tr -c 'a-z0-9-\n' '-') || here=""
        local -a fwd=(agent stage "$rname")
        [ -z "$from" ] || fwd+=(--from "${from}@${here:-here}")
        [ -z "$re" ] || fwd+=(--reply-to "$re")
        need jq
        local out at; at=$(date +%s)
        if ! out=$(cmd_machine exec "$rm" -- "${fwd[@]}" -- "$text" 2>&1); then
            case "$out" in
                *"unknown agent command: stage"*)
                    die "${rm} runs an older Pulsar, which types messages into the agent's prompt; update ${rm} to message it" ;;
            esac
            die "${out:-could not reach ${rm}}"
        fi
        # logged here once it's there, under the id it has there, so the
        # Inbox lists it as sent
        local id; id=$(grep -o -m 1 '(m[0-9]*-[0-9a-f]*)' <<<"$out" | tr -d '()') || id=""
        [ -n "$id" ] || id=$(msg_new_id "$at")
        mkdir -p "$AGENT_SESSIONS"
        msg_lock
        jq -n -c --arg i "$id" --arg f "$from" --arg t "$to" --arg x "$text" --argjson a "$at" --arg r "$re" \
            '{id: $i, at: $a, from: $f, to: $t, text: $x} + (if $r == "" then {} else {re: $r} end)' >> "$MSG_LOG"
        exec {msglockfd}>&-
        printf '%s\n' "$out"
        return
    fi
    case "$to" in ''|-*|*[!A-Za-z0-9_-]*) die "$usage" ;; esac
    # from another machine's session it reads <session>@<machine>
    case "$from" in *@*@*|@*|*@) die "--from is a session's name" ;; esac
    case "$from" in *[!A-Za-z0-9_@-]*) die "--from is a session's name" ;; esac
    [ -n "${text//[[:space:]]/}" ] || die "$usage"
    [ "$from" != "$to" ] || die "a session can't message itself"
    { have tmux && atmux_running "$to"; } || die "$to is not running (pulsar agent sessions)"
    # Any agent takes a message, sandboxed or not: what can't go in on its
    # own (Human-Driven, a sandbox, an agent whose turn end Pulsar can't
    # tell) waits for you to hand it over.
    case "$job" in ''|[A-Za-z0-9_]*) ;; *) die "--job is a job's name" ;; esac
    case "$job" in *[!A-Za-z0-9_-]*) die "--job is a job's name" ;; esac
    if [ -n "$job" ]; then
        local jt; jt=$(job_get "$job" token 2>/dev/null) || jt=""
        [ -n "$jt" ] && [ "${PULSAR_JOB_TOKEN:-}" = "$jt" ] && [ "$(job_get "$job" notify 2>/dev/null || true)" = "$to" ] \
            || die "--job is for Pulsar's own notice that a job ended, from that job"
    fi
    need jq
    mkdir -p "$AGENT_SESSIONS"
    # one message at a time into a session's queue (sends, deliveries and
    # hooks run at once): the lock goes with this process
    exec {lockfd}>"${AGENT_SESSIONS}/${to}.lock"
    flock -w 10 "$lockfd" || die "${to}'s messages are busy; try again"
    local at; at=$(date +%s)
    # the switch and the cap hold for every sender, named or not; Pulsar's
    # own job notices are one per job and only to the session that asked
    if [ -z "$job" ] && [ "$(agent_conf_get messages || true)" = off ]; then
        die "messages between sessions are off (Agents > Preferences, or pulsar agent messages on)"
    fi
    local log; log=$(msg_log_json) || die "could not read the message log ${MSG_LOG}"
    if [ -z "$job" ]; then
        local cap recent; cap=$(msg_cap)
        recent=$(jq -s --arg f "$from" --arg t "$to" --argjson since $((at - 600)) \
            '[.[] | select(.from == $f and .to == $t and .job == null and .at >= $since)] | length' <<<"$log") \
            || die "could not read the message log ${MSG_LOG}"
        [ "$recent" -lt "$cap" ] || die "${from:-a sender that gave no name} has sent ${to} ${recent} messages in 10 minutes; that's the limit (a loop?)"
    fi
    if [ -n "$re" ]; then
        [[ "$re" =~ ^m[0-9]+-[0-9a-f]+$ ]] || die "--reply-to is a message's id (pulsar agent inbox)"
        jq -e -s --arg r "$re" 'any(.[]; .id == $r)' <<<"$log" >/dev/null || die "no message ${re} (pulsar agent inbox)"
    fi
    local id; id=$(msg_new_id "$at")
    local line mode; mode=$(delivery_mode)
    # auto: sent while delivery was Automatic, so it goes in on its own; one
    # staged under Human-Driven stays yours to hand over after a switch.
    # announce: Pulsar's notice that the sender's session started
    # (agent_announce sets it; cmd_agent clears it from the environment).
    line=$(jq -n -c --arg i "$id" --arg f "$from" --arg t "$to" --arg x "$text" --argjson a "$at" --arg r "$re" --arg j "$job" \
        --arg au "$mode" --arg an "${AGENT_SEND_ANNOUNCE:-}" \
        '{id: $i, at: $a, from: $f, to: $t, text: $x} + (if $r == "" then {} else {re: $r} end)
         + (if $j == "" then {} else {job: $j} end)
         + (if $au == "automatic" then {auto: true} else {} end)
         + (if $an == "1" then {announce: true} else {} end)')
    msg_lock
    printf '%s\n' "$line" >> "$MSG_LOG"
    msg_log_trim
    exec {msglockfd}>&-
    if [ "$mode" != automatic ]; then
        # nothing left where a hook would hand it over
        mail_clear "$to"
        printf 'staged for %s (%s): it reaches the agent when you paste it in from the Agents app, or tell the agent to read its inbox\n' "$to" "$id"
        return 0
    fi
    msg_deliver_now "$to" "$id"
}

# Automatic delivery of what waits for <to> (agent_send holds its lock):
# handed to Claude's waiter, typed in at its prompt, or left for the end of
# its turn. Says what happened to message <id>.
msg_deliver_now() {
    local to=$1 id=$2 agent
    agent=$(session_get "$to" agent || true)
    if [ "$(session_get "$to" sandbox || true)" = on ]; then
        printf 'staged for %s (%s): it is sandboxed, so its messages wait for you even with Automatic delivery\n' "$to" "$id"
        return 0
    fi
    if ! deliverable_agent "$agent"; then
        printf 'staged for %s (%s): it runs %s, whose turn ends Pulsar can'"'"'t tell, so it waits for you\n' \
            "$to" "$id" "${agent:-an unknown agent}"
        return 0
    fi
    if [ "$agent" = claude ] && mail_paths "$to" >/dev/null; then
        # Claude: its mail waiter takes it between turns, nothing typed
        agent_mail_render "$to"
        if mail_wait "$to"; then
            printf 'delivered to %s (%s)\n' "$to" "$id"; return 0
        fi
    fi
    # typed only at a turn's end, at its own prompt, with nobody looking
    if at_prompt "$(alert_now "$to")" && ! atmux_watched "$to" && agent_deliver "$to"; then
        printf 'delivered to %s (%s)\n' "$to" "$id"; return 0
    fi
    agent_mail_render "$to"
    printf 'queued for %s (%s): it goes in at the end of its turn\n' "$to" "$id"
}

# The agents whose turn ends Pulsar can tell: Claude's Stop, and the
# turn-end hooks it gives agy, Codex and opencode.
deliverable_agent() { case "${1:-}" in claude|agy|codex|opencode) return 0 ;; *) return 1 ;; esac; }

# A turn's end, with the agent at its own prompt: Claude's Stop, and the
# turn-end hooks Pulsar gives the others (Waiting). Never a Notification (a
# permission question, which the Enter after the text would answer) or a
# bare bell.
at_prompt() { case "${1:-}" in Stop|Waiting) return 0 ;; *) return 1 ;; esac; }

# The messages to <n> that go in on their own (sent under Automatic, not
# read, not deleted), as JSON lines, oldest first.
msg_pending() {
    local n=$1
    [ -f "$MSG_LOG" ] && grep -qF "\"to\":\"${n}\"" "$MSG_LOG" || return 0
    msg_log_json | jq -c --arg n "$n" --rawfile r <(cat "${AGENT_SESSIONS}/${n}.read" 2>/dev/null || true) \
        --arg t " $(msg_trashed | tr '\n' ' ') " '
        ($r | split("\n") | map(select(. != ""))) as $seen
        | select(.id and .to == $n and .auto == true)
        | select(.id as $i | ($seen | index($i)) == null and ($t | contains(" \($i) ") | not))'
}

# Those messages to <n> marked read: they reached the agent.
msg_mark_delivered() {
    local n=$1; shift
    [ $# -gt 0 ] || return 0
    mkdir -p "$AGENT_SESSIONS"
    msg_lock
    printf '%s\n' "$@" >> "${AGENT_SESSIONS}/${n}.read"
    exec {msglockfd}>&-
}

# What waits for <to>, into its prompt as one message, then Enter. Only
# under Automatic, outside a sandbox, into an agent still running in its pane
# that asked for bracketed paste (an agent's prompt: a line end stays in the
# text instead of running a line). The one place the CLI types into a pane.
agent_deliver() {
    local to=$1 pending text
    [ "$(delivery_mode)" = automatic ] || return 1
    [ "$(session_get "$to" sandbox || true)" != on ] || return 1
    deliverable_agent "$(session_get "$to" agent || true)" || return 1
    # its agent exited: the pane is a shell now, where the text would run
    [ -z "$(atmux display -p -t "=${to}:" '#{@pulsar-exited}' 2>/dev/null)" ] || return 1
    [ "$(atmux display-message -p -t "=${to}:" '#{pane_in_mode} #{bracket_paste_flag}' 2>/dev/null)" = "0 1" ] || return 1
    pending=$(msg_pending "$to") || return 1
    [ -n "$pending" ] || return 1
    # typed: the mail is taken back first, so a hook can't give it again
    mail_cancel "$to"
    text=$(inbox_text <(printf '%s\n' "$pending")) || return 1
    printf '%s' "$text" | atmux load-buffer -b pulsar-message - || return 1
    atmux paste-buffer -p -d -b pulsar-message -t "=${to}:" || return 1
    sleep 0.2
    atmux send-keys -t "=${to}:" Enter
    local -a ids; mapfile -t ids < <(jq -r '.id' <<<"$pending")
    msg_mark_delivered "$to" "${ids[@]}"
    # it has something to do now: not waiting any more
    atmux set-option -u -t "=${to}:" @pulsar-alert 2>/dev/null || true
}

# Where a session's Stop hook looks for its mail: Claude's in your home
# (<conversation>.mail), agy's beside the session's record. Never in a
# sandbox's home: every sandboxed session shares it and can write it.
mail_paths() {
    local n=$1 agent id
    [ "$(session_get "$n" sandbox || true)" != on ] || return 1
    agent=$(session_get "$n" agent) || return 1
    case "$agent" in
        claude)
            id=$(hook_id "$n") || id=""
            [ -n "$id" ] || return 1
            printf '%s\n' "${HOME}/${AGENT_ALERTS_REL}/${id}.mail" ;;
        agy) printf '%s\n' "${AGENT_SESSIONS}/${n}.mail" ;;
        *) return 1 ;;
    esac
}

# What waits for <n>, as the answer its Stop hook gives: line 1 the hook's
# JSON (Claude's "block", agy's "continue", the messages as the reason),
# line 2 the ids it carries, then the messages. No file when nothing waits
# or delivery is Human-Driven.
agent_mail_render() {
    local n=$1 m json="" idline="" text="" pending=""
    local -a paths
    mapfile -t paths < <(mail_paths "$n") || true
    [ ${#paths[@]} -gt 0 ] || return 0
    [ "$(delivery_mode)" != automatic ] || pending=$(msg_pending "$n") || pending=""
    if [ -n "$pending" ]; then
        text=$(inbox_text <(printf '%s\n' "$pending")) || return 0
        local word="block"; [ "$(session_get "$n" agent || true)" != agy ] || word="continue"
        json=$(jq -n -c --arg r "$text" --arg d "$word" '{decision: $d, reason: $r}') || return 0
        idline=$(jq -r '.id' <<<"$pending" | tr '\n' ' ')
    fi
    for m in "${paths[@]}"; do
        if [ -n "$pending" ]; then
            mkdir -p "$(dirname "$m")"
            printf '%s\n%s\n%s\n' "$json" "$idline" "$text" > "${m}.tmp" && mv -f "${m}.tmp" "$m"
        else
            rm -f "$m"
        fi
    done
}

# Whether Claude's mail waiter took the mail within a few seconds.
mail_wait() {
    local m left=$(( ${PULSAR_MAIL_WAIT:-3} * 10 ))
    local -a paths
    mapfile -t paths < <(mail_paths "$1") || true
    while :; do
        local pending=0
        for m in "${paths[@]}"; do [ ! -f "$m" ] || pending=1; done
        [ "$pending" = 1 ] || return 0
        [ "$left" -gt 0 ] || return 1
        sleep 0.1; left=$((left - 1))
    done
}

# Mail taken back before typing: renamed away, so a hook can't take it too.
mail_cancel() {
    local m
    local -a paths
    mapfile -t paths < <(mail_paths "$1") || true
    for m in "${paths[@]}"; do mv -f "$m" "${m}.cancel" 2>/dev/null && rm -f "${m}.cancel"; done
    return 0
}

# After a Stop hook (or Claude's waiter) took mail: those messages reached
# the agent, so they're read; what came since goes in the next mail.
# Returns 1 when nothing was taken.
agent_mail_taken() {
    local n=$1 m took=1
    local -a paths ids
    mapfile -t paths < <(mail_paths "$n") || true
    for m in "${paths[@]}"; do
        [ -f "${m}.taken" ] || continue
        took=0
        read -r -a ids < <(sed -n 2p "${m}.taken")
        rm -f "${m}.taken"
        msg_mark_delivered "$n" "${ids[@]}"
    done
    [ "$took" = 0 ] || return 1
    agent_mail_render "$n"
    atmux set-option -u -t "=${n}:" @pulsar-alert 2>/dev/null || true
    return 0
}

# agent_announce <session>: a session just started in a folder tells every
# other running session on this machine in the same project (the same git
# repository, worktrees included; else the same folder) who it is, through
# agent send: the switch, the cap, the log, the inbox and the delivery
# setting all hold. Only when announce is on.
agent_announce() {
    local me=$1 dir key agent desc where branch="" top o
    [ "$(announce_mode)" = on ] && have tmux || return 0
    dir=$(session_get "$me" dir) || return 0
    key=$(project_key "$me") || return 0
    agent=$(session_get "$me" agent) || agent=""
    desc=$agent
    if [ -n "$agent" ] && agent_row "$agent"; then desc=${A_DESC%% (*}; fi
    where="in ${dir/#"$HOME"/\~}"
    if top=$(session_top "$me"); then
        branch=$(ugit "$top" symbolic-ref --short -q HEAD 2>/dev/null) || branch=""
        local UGIT_DIR UGIT_COMMON
        if ugit_dirs "$top" && [ "$UGIT_DIR" != "$UGIT_COMMON" ]; then
            where+=", a worktree${branch:+ on the branch ${branch}}"
            branch=""
        fi
    fi
    [ -z "$branch" ] || where+=", on the branch ${branch}"
    local text="The agent session ${me} (${desc:-an agent}) started ${where}, in your project. To write to it: pulsar agent send ${me} --from <your session> <text>, or session_message in pulsar mcp."
    while IFS= read -r o; do
        case "$o" in ''|"$me"|*[!A-Za-z0-9_-]*) continue ;; esac
        [ -e "${AGENT_SESSIONS}/${o}.session" ] || continue
        [ "$(project_key "$o" 2>/dev/null)" = "$key" ] || continue
        ( AGENT_SEND_ANNOUNCE=1 agent_send "$o" --from "$me" -- "$text" ) >/dev/null 2>&1 || true
    done < <(atmux list-sessions -F '#{session_name}' 2>/dev/null)
}

# A session's project, for agent_announce: its git repository's common dir
# (a worktree shares its checkout's), else its folder.
project_key() {
    local top d UGIT_DIR UGIT_COMMON
    if top=$(session_top "$1") && ugit_dirs "$top"; then
        realpath -- "$UGIT_COMMON"
    else
        d=$(session_get "$1" dir) && [ -d "$d" ] || return 1
        realpath -- "$d"
    fi
}

# Messages as the agent reads them: each labelled with who sent it and its
# id, which a reply names.
inbox_text() {
    # a line in a message that starts with "[" gets a space before it, so no
    # message can pass a line of its own off as one of these headers. A
    # terminal takes a lone carriage return for a line end too, so those are
    # line ends here first; other control characters (escape sequences) go.
    jq -r -s 'map(
        (if .job then "[Pulsar: the job \(.job) has ended"
         elif .announce then "[Pulsar: a session started in this project, \(.from)"
         elif .from == "" or .from == "you" then "[A message via Pulsar, from a sender that gave no name"
         else "[From the agent session \(.from), via Pulsar" end)
        + (if .id then ", id \(.id)" else "" end)
        + (if .re then ", answering \(.re)" else "" end) + "]\n"
        + (.text | gsub("\r\n?"; "\n") | gsub("[\u0000-\u0008\u000b-\u001f\u007f-\u009f]"; "")
           | split("\n") | map(if startswith("[") then " " + . else . end) | join("\n"))) | join("\n\n")' "$1"
}

# Nothing left for a session's hooks to hand over (Human-Driven delivery):
# its mail (<id>.mail for Claude, beside the record for agy) and the queue an
# older Pulsar typed in (<session>.inbox).
mail_clear() {
    local n=$1 id
    rm -f "${AGENT_SESSIONS}/${n}.inbox" "${AGENT_SESSIONS}/${n}.mail"
    id=$(hook_id "$n" 2>/dev/null) || id=""
    [ -z "$id" ] || rm -f "${HOME}/${AGENT_ALERTS_REL}/${id}.mail"
    return 0
}

# inbox_manage <op> <id>...: the Agents app's inbox, across every session.
inbox_manage() {
    local op=$1 i to rf now; shift
    msg_lock
    msg_purge
    local log; log=$(msg_log_json) || die "could not read the message log ${MSG_LOG}"
    if [ "$op" = everyone ]; then
        exec {msglockfd}>&-
        [ "${JSON:-0}" = 1 ] || die "--everyone is for the Agents app; add --json"
        local reads="" f
        for f in "$AGENT_SESSIONS"/*.read; do
            [ -e "$f" ] || continue
            reads+=$(sed "s|^|$(basename "$f" .read) |" "$f")$'\n'
        done
        jq -c -s --arg r "$reads" --rawfile t <(cat "$MSG_TRASH" 2>/dev/null || true) '
            ($r | split("\n") | map(select(. != "")) | map({(.): true}) | add // {}) as $read
            | ($t | split("\n") | map(select(. != "") | split(" ")) | map({(.[0]): ((.[1] // "0") | tonumber? // 0)}) | add // {}) as $del
            | map(select(.id)
                  | . + {read: ((.to | contains("@")) or ($read["\(.to) \(.id)"] // false)),
                         deleted: ($del[.id] // null)})' <<<"$log"
        return 0
    fi
    if [ "$op" = empty-trash ]; then
        local k; k=$(msg_trashed | grep -c . || true)
        msg_purge "$(( $(date +%s) + 1 ))"
        exec {msglockfd}>&-
        printf 'deleted %s message%s for good\n' "$k" "$([ "$k" = 1 ] || echo s)"
        return 0
    fi
    now=$(date +%s)
    for i in "$@"; do
        to=$(jq -r --arg i "$i" 'select(.id == $i) | .to' <<<"$log" | head -n 1)
        [ -n "$to" ] || { exec {msglockfd}>&-; die "no message ${i} (pulsar agent inbox --everyone --json)"; }
        case "$op" in
            delete) grep -q "^${i} " "$MSG_TRASH" 2>/dev/null || printf '%s %s\n' "$i" "$now" >> "$MSG_TRASH" ;;
            restore) [ ! -f "$MSG_TRASH" ] || { grep -v "^${i} " "$MSG_TRASH" > "${MSG_TRASH}.tmp" || true; mv -f "${MSG_TRASH}.tmp" "$MSG_TRASH"; } ;;
            set-read|set-unread)
                # a message to another machine's session is read there
                case "$to" in *@*|''|*[!A-Za-z0-9_-]*) continue ;; esac
                rf="${AGENT_SESSIONS}/${to}.read"
                if [ "$op" = set-read ]; then
                    grep -qxF "$i" "$rf" 2>/dev/null || printf '%s\n' "$i" >> "$rf"
                elif [ -f "$rf" ]; then
                    grep -vxF "$i" "$rf" > "${rf}.tmp" || true; mv -f "${rf}.tmp" "$rf"
                fi ;;
        esac
    done
    exec {msglockfd}>&-
    printf '%s %s message%s\n' "$(case "$op" in set-read) echo "marked read" ;; set-unread) echo "marked unread" ;; delete) echo deleted ;; restore) echo restored ;; esac)" \
        "$#" "$([ "$#" = 1 ] || echo s)"
}

# --take ... --paste <into>: the Agents app is about to paste them into that
# session's prompt (its own, or another's to forward them). A terminal sends each line end of a paste as Enter
# unless the program in the pane asked for bracketed paste (agents' prompts
# do), so it goes only into a pane that did: never into a shell left behind
# or a program that would run each line. A pane scrolled back (copy mode)
# would take the text as keys, so it's brought back to the bottom first.
inbox_paste_ready() {
    { have tmux && atmux_running "$1"; } || die "$1 is not running"
    local f; f=$(atmux display-message -p -t "=$1:" '#{pane_in_mode} #{bracket_paste_flag}' 2>/dev/null) || f=""
    if [ "${f%% *}" = 1 ]; then
        atmux copy-mode -q -t "=$1:" 2>/dev/null || true
        f=$(atmux display-message -p -t "=$1:" '#{pane_in_mode} #{bracket_paste_flag}' 2>/dev/null) || f=""
    fi
    [ "$f" = "0 1" ] || die "the program in ${1} isn't taking a paste now (it didn't ask for bracketed paste, so each line would run): Copy them instead, nothing was taken"
}

# pulsar agent inbox [<session>] [--unread] [--keep]: the messages to and from
# a session (default: the one this runs in), oldest first. Reading marks the
# ones to it as read, unless --keep. A message to it that isn't read is
# staged: it has reached nobody yet.
# --take <id>...: those messages to it as the agent reads them (labelled,
# inbox_text), marked read: what Paste into prompt in the Agents app puts in
# the agent's prompt, for you to send.
# --mark-read: every message to it marked read, without giving it any.
# The Agents app's inbox, every session's at once (no <session>):
# --everyone --json lists them all, with read and deleted; --set-read,
# --set-unread, --delete and --restore <id>... change those, and
# --empty-trash deletes the deleted ones for good.
agent_inbox() {
    local usage="usage: pulsar agent inbox [<session>] [--unread] [--keep] [--take <id>... [--paste <into>]] [--mark-read] [--json]
       pulsar agent inbox --everyone --json | --set-read|--set-unread|--delete|--restore <id>... | --empty-trash"
    local n="" unread=0 keep=0 markall=0 op="" paste=""
    local -a take=() ids=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --unread) unread=1 ;;
            --keep) keep=1 ;;
            --mark-read) markall=1 ;;
            --paste) [ $# -ge 2 ] || die "$usage"
                case "$2" in ''|-*|*[!A-Za-z0-9_-]*) die "--paste names the session it goes into" ;; esac
                paste=$2; shift ;;
            --everyone|--empty-trash) [ -z "$op" ] || die "$usage"; op=${1#--} ;;
            --set-read|--set-unread|--delete|--restore)
                [ -z "$op" ] || [ "$op" = "${1#--}" ] || die "$usage"; op=${1#--}
                [ $# -ge 2 ] || die "$usage"
                [[ "$2" =~ ^m[0-9]+-[0-9a-f]+$ ]] || die "$1 takes a message's id (pulsar agent inbox)"
                ids+=("$2"); shift ;;
            --take) [ $# -ge 2 ] || die "$usage"
                [[ "$2" =~ ^m[0-9]+-[0-9a-f]+$ ]] || die "--take is a message's id (pulsar agent inbox)"
                take+=("$2"); shift ;;
            -h|--help) printf '%s\n' "$usage"; return 0 ;;
            -*) die "$usage" ;;
            *) [ -z "$n" ] || die "$usage"; n=$1 ;;
        esac
        shift
    done
    if [ -n "$op" ]; then
        [ -z "$n" ] && [ ${#take[@]} -eq 0 ] && [ "$markall" = 0 ] || die "$usage"
        need jq
        inbox_manage "$op" "${ids[@]}"
        return
    fi
    [ -n "$n" ] || n=$(JSON=0 agent_whoami 2>/dev/null) || die "which session? pulsar agent inbox <session>"
    case "$n" in *[!A-Za-z0-9_-]*) die "$usage" ;; esac
    need jq
    msg_lock; msg_purge; exec {msglockfd}>&-
    local read="${AGENT_SESSIONS}/${n}.read" rows trash
    trash=$(msg_trashed | tr '\n' ' ')
    if [ "$markall" = 1 ]; then
        [ ${#take[@]} -eq 0 ] || die "--take or --mark-read, not both"
        local new k=0
        new=$(msg_log_json | jq -r --arg n "$n" 'select(.id and .to == $n) | .id' \
            | grep -vxF -f <(cat "$read" 2>/dev/null; msg_trashed; echo .) || true)
        mkdir -p "$AGENT_SESSIONS"
        msg_lock
        [ -z "$new" ] || { printf '%s\n' "$new" >> "$read"; k=$(grep -c . <<<"$new"); }
        exec {msglockfd}>&-
        printf 'marked %s message%s to %s read\n' "$k" "$([ "$k" = 1 ] || echo s)" "$n"
        return 0
    fi
    [ -z "$paste" ] || [ ${#take[@]} -gt 0 ] || die "--paste goes with --take"
    if [ ${#take[@]} -gt 0 ]; then
        mapfile -t take < <(printf '%s\n' "${take[@]}" | awk '!seen[$0]++')
        [ -z "$paste" ] || inbox_paste_ready "$paste"
        local want=" ${take[*]} " got
        got=$(msg_log_json | jq -c --arg n "$n" --arg ids "$want" \
            --arg t " $trash " 'select(.id and .to == $n) | .id as $i | select(($ids | contains(" \($i) ")) and ($t | contains(" \($i) ") | not))') \
            || die "could not read the message log ${MSG_LOG}"
        [ "$(grep -c . <<<"$got")" -eq ${#take[@]} ] || die "not every one of ${take[*]} is a message to ${n} (pulsar agent inbox ${n})"
        mkdir -p "$AGENT_SESSIONS"
        inbox_text <(printf '%s\n' "$got") || die "could not read the messages"
        msg_lock
        printf '%s\n' "${take[@]}" >> "$read"
        exec {msglockfd}>&-
        return 0
    fi
    # reading another session's inbox doesn't mark its messages read
    local me; me=$(JSON=0 agent_whoami 2>/dev/null) || me=""
    [ "$n" = "$me" ] || [ -z "$me" ] || keep=1
    rows=$(msg_log_json | jq -c -s --arg n "$n" --rawfile r <(cat "$read" 2>/dev/null || true) --argjson u "$unread" --arg t " $trash " '
        ($r | split("\n") | map(select(. != ""))) as $seen
        | map(select(.id and (.to == $n or .from == $n) and (.id as $i | $t | contains(" \($i) ") | not))
              | . + {read: (.to != $n or ((.id) as $i | $seen | index($i)) != null)})
        | if $u == 1 then map(select(.read | not)) else . end') || rows='[]'
    if [ "$keep" = 0 ]; then
        mkdir -p "$AGENT_SESSIONS"
        msg_lock
        jq -r --arg n "$n" '.[] | select(.to == $n and (.read | not)) | .id' <<<"$rows" >> "$read"
        exec {msglockfd}>&-
    fi
    if [ "${JSON:-0}" = 1 ]; then printf '%s\n' "$rows"; return 0; fi
    [ "$(jq length <<<"$rows")" -gt 0 ] || { printf 'no messages%s for %s\n' "$([ "$unread" = 1 ] && echo ' unread')" "$n"; return 0; }
    jq -r --arg n "$n" '.[] | "\(if .to == $n then "from \(if .from == "" then "outside a session" else .from end)" else "to \(.to)" end)  \(.at | strftime("%b %d %H:%M"))  \(.id)\(if .re then "  answering \(.re)" else "" end)\(if .read then "" else "  new" end)\n\(.text)\n"' <<<"$rows"
}
