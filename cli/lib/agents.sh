# shellcheck shell=bash
# Part of pulsar (cli/pulsar reads it): pulsar agent: the agents table, the
# shims, Pulsar's MCP entry and turn hooks, the default agent, and the part
# of the agent command the Rust front (rust/pulsar-cli) hands over.

# ---------------------------------------------------------------------------
# agent add -- a coding agent CLI, in a toolbox, on demand.
#
# Nothing here runs until somebody asks for a named agent. The image installs
# no agent and favours none: the table below is the whole of the opinion, and
# every row uses the install its vendor documents (checked 2026-09-26), not a
# packaging of ours that would need maintaining.
#
# WHERE THINGS GO, and why each is where it is:
#
#   the runtime   node/npm or uv, inside the `agents` toolbox via its own
#                 passwordless sudo. That is container root, not host root:
#                 the image and the host's rpm database never see it.
#   the agent     $XDG_DATA_HOME/pulsar/agents, one npm/uv prefix, written as
#                 the user. It is in $HOME, which the box shares, so an
#                 upgrade or a removed box leaves it where it was.
#   the command   ~/.local/bin/<cli>, a shim that runs the agent in the box,
#                 so `claude` or `codex` works from any host terminal.
#
# Every agent goes through npm or uv even where the vendor ALSO offers a curl
# script, because those scripts install their own launcher at exactly
# ~/.local/bin/<cli> -- the path the shim needs -- and $HOME is shared, so
# running one inside the box would overwrite the shim from the host's point of
# view. npm is a documented method for all four npm-shipped agents, and uv is
# aider's own recommended installer.
#
# The toolbox is a TIDINESS boundary, not a security one. It shares $HOME, the
# session bus and (through flatpak-spawn) a way out to the host. What keeps an
# agent from breaking the OS is the OS: /usr is read-only, and every change
# to it becomes a NEW deployment with the old one still bootable -- including
# the `rpm-ostree install` that stock polkit lets a wheel desktop session run
# without a password. See docs/AGENTS-SAFETY.md.
# ---------------------------------------------------------------------------
AGENT_SHIMS=${PULSAR_AGENT_SHIMS:-$HOME/.local/bin}
SHIM_MARK="# pulsar-agent-shim"

# name <TAB> command <TAB> installer <TAB> package <TAB> prompt <TAB> description.
# installer: npm or uv (the package, inside the box), or download (the
# vendor's own release manifest; agy publishes no package). prompt is how
# `agent ask` hands it a first message and stays interactive: arg (a
# positional prompt), i (-i), prompt (--prompt, sent once a model is ready),
# read (none: the report goes in with --read). Deliberately nothing
# Microsoft-owned: GitHub Copilot's CLI is a fine opt-in for anyone who wants
# it, but a row here is a default suggestion, and that is not one.
AGENTS_TABLE='claude	claude	npm	@anthropic-ai/claude-code	arg	Claude Code (Anthropic)
codex	codex	npm	@openai/codex	arg	Codex CLI (OpenAI)
agy	agy	download	antigravity.google	i	Antigravity CLI (Google)
opencode	opencode	npm	@opencode/cli	prompt	opencode (open source, any provider)'

# Rows that are no longer suggested, kept so an install made from them still
# runs, links and comes off again. `agent list` shows one only once it is
# installed, and `agent add` still installs it, with RETIRED_WHY said first.
#   gemini  Google moved free and AI Pro/Ultra accounts to Antigravity CLI on
#           2026-06-18; Gemini CLI now signs in only Code Assist Standard or
#           Enterprise accounts and paid API or Vertex keys.
#   aider   no release since 0.86.2 (2026-02-12), no commit since 2026-05-22.
AGENTS_RETIRED='gemini	gemini	npm	@google/gemini-cli	i	Gemini CLI (Google)
aider	aider	uv	aider-chat	read	aider (open source, any provider)'

# Loads one row into A_NAME A_BIN A_PROMPT A_DESC (the installer and its
# package are the front's); fails on an unknown name.
agent_row() {
    local line
    line=$(printf '%s\n%s\n' "$AGENTS_TABLE" "$AGENTS_RETIRED" | awk -F'\t' -v n="$1" '$1 == n') || true
    [ -n "$line" ] || return 1
    IFS=$'\t' read -r A_NAME A_BIN _ _ A_PROMPT A_DESC <<<"$line"
}

agent_names() { printf '%s\n' "$AGENTS_TABLE" | cut -f1 | paste -sd' ' -; }

# The rows to show and to look through for installs: every suggested one,
# and a retired one only where it is installed, as Pulsar's or natively.
agent_rows() {
    local n b rest
    printf '%s\n' "$AGENTS_TABLE"
    while IFS=$'\t' read -r n b rest; do
        if is_our_shim "${AGENT_SHIMS}/${b}" || native_launcher "$b" >/dev/null; then
            printf '%s\t%s\t%s\n' "$n" "$b" "$rest"
        fi
    done <<<"$AGENTS_RETIRED"
}

# Ours means it carries the marker. Anything else at that path -- a native
# installer's launcher, a user's own wrapper -- is not ours to replace.
is_our_shim() { [ -f "$1" ] && grep -qxF "$SHIM_MARK" "$1" 2>/dev/null; }

# An install this recipe did not make: the vendor's own installer (Claude
# Code's install.sh puts a launcher at ~/.local/bin/claude), npm -g in some
# other prefix, a distro package. People install agents that way whatever
# the docs say, and it is a perfectly good way to run one, so it is
# SUPPORTED, not refused: this recipe will not install a second copy over it
# or remove it, but it still gives it the machine guide. Prints the path.
native_launcher() {
    local b=$1 shim="${AGENT_SHIMS}/$1" found
    if { [ -e "$shim" ] || [ -L "$shim" ]; } && ! is_our_shim "$shim"; then
        printf '%s\n' "$shim"; return 0
    fi
    found=$(command -v "$b" 2>/dev/null) || return 1
    [ "$found" != "$shim" ] || return 1
    printf '%s\n' "$found"
}

# Skills: /usr/share/pulsar/skills/<name>/SKILL.md, in the Agent Skills
# layout (a folder, a SKILL.md with name and description) that each of these
# reads from a folder of its own, per its docs. Linked one skill at a time,
# so a user's own skills beside them are never touched, and linked rather
# than copied so they follow the image. aider reads no skills. Codex moved
# its user skills to ~/.agents/skills and keeps $CODEX_HOME/skills only for
# old installs; agy's global skills are ~/.gemini/config/skills, which its
# desktop app shares.

# ---------------------------------------------------------------------------
# mcp -- this machine's facts as MCP tools (rust/pulsar-mcp). `agent add`
# registers it in each agent's own MCP config, as an entry named "pulsar"
# that is written only if none exists and removed only if it is ours.
#
# An agent in the agents toolbox cannot see /usr/bin/pulsar, so its entry
# starts the server on the host through flatpak-spawn; a native install runs
# on the host already.
# ---------------------------------------------------------------------------
MCP_TOOL=${PULSAR_MCP:-/usr/libexec/pulsar/pulsar-mcp}

# The command an agent's MCP entry runs, as a JSON array: host or box.
mcp_argv_json() {
    local cli
    cli=$(realpath "$SELF")
    if [ "${1:-}" = box ]; then
        jq -n -c --arg c "$cli" '["flatpak-spawn", "--host", $c, "mcp"]'
    else
        jq -n -c --arg c "$cli" '[$c, "mcp"]'
    fi
}

# A JSON config's .<path> gets our entry, only if it has none. Atomic.
json_add_entry() {
    local file=$1 path=$2 entry=$3 tmp
    mkdir -p "$(dirname "$file")"
    [ -s "$file" ] || printf '{}\n' > "$file"
    jq -e . "$file" >/dev/null 2>&1 || { printf '%s is not JSON; add the pulsar MCP server to it yourself\n' "$file"; return 0; }
    if jq -e "getpath(${path}) != null" "$file" >/dev/null; then
        printf '%s already has an MCP server named pulsar; left alone\n' "$file"; return 0
    fi
    tmp=$(mktemp "${file}.XXXXXX")
    jq --argjson e "$entry" "setpath(${path}; \$e)" "$file" > "$tmp" && chmod --reference="$file" "$tmp" && mv "$tmp" "$file"
    printf 'registered the pulsar MCP server in %s\n' "$file"
}

register_mcp() {
    local where=${1:-box} argv cmd f
    [ -x "$MCP_TOOL" ] || return 0
    have jq || return 0
    argv=$(mcp_argv_json "$where")
    case "$A_NAME" in
        claude)
            json_add_entry "$HOME/.claude.json" '["mcpServers","pulsar"]' \
                "$(jq -n -c --argjson a "$argv" '{type: "stdio", command: $a[0], args: $a[1:]}')" ;;
        gemini)
            json_add_entry "$HOME/.gemini/settings.json" '["mcpServers","pulsar"]' \
                "$(jq -n -c --argjson a "$argv" '{command: $a[0], args: $a[1:]}')" ;;
        # agy reads its servers from here, not from ~/.gemini/settings.json
        agy)
            json_add_entry "$HOME/.gemini/config/mcp_config.json" '["mcpServers","pulsar"]' \
                "$(jq -n -c --argjson a "$argv" '{command: $a[0], args: $a[1:]}')" ;;
        opencode)
            json_add_entry "${XDG_CONFIG_HOME:-$HOME/.config}/opencode/opencode.json" '["mcp","pulsar"]' \
                "$(jq -n -c --argjson a "$argv" '{type: "local", command: $a, enabled: true}')" ;;
        codex)
            f="${CODEX_HOME:-$HOME/.codex}/config.toml"
            if [ -f "$f" ] && grep -q '^\[mcp_servers\.pulsar\]' "$f"; then
                printf '%s already has an MCP server named pulsar; left alone\n' "$f"; return 0
            fi
            mkdir -p "$(dirname "$f")"
            cmd=$(printf '%s' "$argv" | jq -r '.[0] | tojson')
            local gap="" rest
            [ ! -s "$f" ] || gap=$'\n'
            rest=$(printf '%s' "$argv" | jq -c '.[1:]')
            printf '%s# pulsar-mcp: written by pulsar agent add codex\n[mcp_servers.pulsar]\ncommand = %s\nargs = %s\n' \
                "$gap" "$cmd" "$rest" >> "$f"
            printf 'registered the pulsar MCP server in %s\n' "$f" ;;
    esac
}

# Turn-end bells for the agents that don't take Claude's hooks: each rings
# the bell of the pane it runs in (PULSAR_TTY, which the pane sets; in the
# sandbox, the container's own terminal, which is the pane's), and tmux's
# alert-bell hook does the rest, as for Claude (agent_notify).
# shellcheck disable=SC2016  # expanded by the hook's sh
AGENT_BELL='printf "\a" > "${PULSAR_TTY:-/dev/tty}" 2>/dev/null; exit 0'
# A turn's real end, told apart from any bell an agent's output rings: the
# turn-end hooks Pulsar gives Codex and agy leave <session>.turn beside the
# session's record (not in a sandbox, which can't see it), then ring.
# shellcheck disable=SC2016  # expanded by the hook's sh
AGENT_TURN='[ -z "${PULSAR_SESSION_RECORD:-}" ] || : > "${PULSAR_SESSION_RECORD%.session}.turn" 2>/dev/null; '

# Codex runs its `notify` program after every turn. Given on its command line
# (-c, for this session only), and only when the user has no notify of their
# own, since this would take its place. Prints the arguments, or nothing.
codex_turn_notify() {
    local f="${CODEX_HOME:-$HOME/.codex}/config.toml"
    [ -f "$f" ] && grep -qE '^[[:space:]]*notify[[:space:]]*=' "$f" && return 0
    printf '%s\n' -c "notify=['sh','-c','${AGENT_TURN}${AGENT_BELL}']"
}

# agy reads hooks only from its hooks.json (its --settings can't add one), so
# Pulsar keeps one entry there, named pulsar, beside the user's: a Stop hook
# that rings only inside a Pulsar session (PULSAR_TTY, or the sandbox) and
# only once agy is fully idle (not while a subagent works). Added when an agy
# session starts, removed by agent remove agy.
agy_turn_hook() {
    have jq || return 0
    local f="${HOME}/.gemini/config/hooks.json" cmd tmp
    # shellcheck disable=SC2016
    # At a real turn end (fullyIdle) in a Pulsar session: mail from other
    # sessions (agent_mail_render, <session>.mail beside its record, written
    # only while delivery is Automatic and never for a sandboxed session) is
    # agy's own "keep going", {"decision": "continue", "reason": ...}, taken
    # by renaming it as Claude's is; then the turn's mark and the bell, for
    # Pulsar. With no mail, nothing on stdout: agy reads a Stop hook's output
    # as an instruction.
    cmd='p=$(cat); case "$p" in *"\"fullyIdle\":false"*|*"\"fullyIdle\": false"*) exit 0 ;; esac; [ -n "${PULSAR_TTY}${PULSAR_SANDBOX}" ] || exit 0; m="${PULSAR_SESSION_RECORD%.session}.mail"; [ -n "${PULSAR_SESSION_RECORD:-}" ] && [ -f "$m" ] && mv -f "$m" "$m.taken" 2>/dev/null && head -n 1 "$m.taken"; '"${AGENT_TURN}${AGENT_BELL}"
    # Before each model call (agy's PreInvocation; its hooks.json has no
    # prompt-submit event): a turn is under way, so the session no longer
    # waits for you. Pulsar can't tell that from agy's screen, which changes
    # as much when you open /context or type a draft. Straight to the
    # session's own option on the agents' server (the pane's $TMUX), with
    # no bell: one per model call would ring a plain terminal over and over.
    # Not in a sandbox, which has no tmux.
    local start
    # shellcheck disable=SC2016
    start='cat > /dev/null; [ -n "${TMUX:-}" ] && [ -n "${PULSAR_SESSION_RECORD:-}" ] || exit 0; n=${PULSAR_SESSION_RECORD##*/}; tmux set-option -u -t "=${n%.session}:" @pulsar-alert 2>/dev/null; exit 0'
    mkdir -p "$(dirname "$f")"
    [ -s "$f" ] || printf '{}\n' > "$f"
    jq -e 'type == "object"' "$f" >/dev/null 2>&1 || { printf '%s is not JSON; left alone\n' "$f"; return 0; }
    # ours as this version writes it: nothing to do. An older one of ours
    # (it rings $PULSAR_TTY) is replaced; a "pulsar" entry the user wrote stays.
    local have had; have=$(jq -r '.pulsar.Stop[0].command // empty' "$f" 2>/dev/null) || have=""
    had=$(jq -r '.pulsar.PreInvocation[0].command // empty' "$f" 2>/dev/null) || had=""
    [ "$have" != "$cmd" ] || [ "$had" != "$start" ] || return 0
    if jq -e '.pulsar' "$f" >/dev/null 2>&1 && [[ "$have" != *PULSAR_TTY* ]]; then return 0; fi
    tmp=$(mktemp "${f}.XXXXXX")
    jq --arg c "$cmd" --arg s "$start" '.pulsar = {Stop: [{type: "command", command: $c, timeout: 5}],
            PreInvocation: [{type: "command", command: $s, timeout: 5}]}' "$f" > "$tmp" \
        && chmod --reference="$f" "$tmp" && mv "$tmp" "$f"
    printf 'added the pulsar turn-end hook to %s\n' "$f"
}



cmd_agent() {
    local sub=${1:-}
    shift || true
    # Pulsar's own "a session started here" notices are agent_announce's
    # alone, never from the environment of whoever runs agent send
    unset AGENT_SEND_ANNOUNCE
    # The rest of agent (the guide, list, add, remove, guard, sandbox, run
    # without --tmux, sessions, usage, read, send, stage, whoami, hooks,
    # sizes, seen, messages, inbox, settings, ask and default) is the Rust
    # front's, /usr/bin/pulsar (rust/pulsar-cli), which hands this file
    # only what it hasn't ported.
    case "$sub" in
        run)
            no_json "agent run"
            need_user "agent run"
            agent_run "$@" ;;
        undo)
            need_user "agent undo"
            agent_undo "$@" ;;
        diff)
            need_user "agent diff"
            agent_diff "$@" ;;
        notify)
            need_user "agent notify"
            agent_notify "$@" ;;
        disk)
            need_user "agent disk"
            agent_disk "$@" ;;
        attach)
            no_json "agent attach"
            need_user "agent attach"
            agent_attach "$@" ;;
        model)
            no_json "agent model"
            need_user "agent model"
            agent_model "$@" ;;
        *) die "unknown agent command: ${sub} (see: pulsar agent --help)" ;;
    esac
}

# ---------------------------------------------------------------------------
# The agent a report goes to (report.sh, messages.sh): the default one.
# ---------------------------------------------------------------------------
AGENT_DEFAULT_FILE=${PULSAR_AGENT_DEFAULT:-${XDG_CONFIG_HOME:-$HOME/.config}/pulsar/agent}

# Prints the path that runs agent $1 here, or fails if it is not installed.
agent_command() {
    agent_row "$1" || return 1
    if is_our_shim "${AGENT_SHIMS}/${A_BIN}"; then
        printf '%s\n' "${AGENT_SHIMS}/${A_BIN}"
    else
        native_launcher "$A_BIN"
    fi
}

# The one set with `agent default`, else the only agent installed.
agent_default_name() {
    local n
    if [ -r "$AGENT_DEFAULT_FILE" ]; then
        n=$(head -1 "$AGENT_DEFAULT_FILE")
        if agent_command "$n" >/dev/null; then printf '%s\n' "$n"; return 0; fi
    fi
    local -a found=()
    while IFS=$'\t' read -r n _; do
        agent_command "$n" >/dev/null && found+=("$n")
    done < <(agent_rows)
    [ ${#found[@]} -eq 1 ] || return 1
    printf '%s\n' "${found[0]}"
}
