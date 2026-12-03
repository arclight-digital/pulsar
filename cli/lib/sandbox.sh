# shellcheck shell=bash
# Part of pulsar (cli/pulsar reads it): pulsar agent run and the sandbox it runs agents in.

# ---------------------------------------------------------------------------
# agent sandbox -- the agent sees the project, not the rest of $HOME, and
# pushes through a gate that never hands it a credential.
#
# Off, an agent runs in the agents toolbox: it shares $HOME, the session bus
# and the user's keys. On, `pulsar agent run` starts it in a rootless podman
# container that holds:
#
#   the project       the git root it was started in, read-write, except
#                     what git runs things from, read-only: a hook or a
#                     core.fsmonitor planted there would run on the host the
#                     next time the USER runs git in it (sandbox_git_mounts)
#   its own state     ~/.claude, ~/.codex, ...: one login, both modes
#   git identity      ~/.gitconfig and ~/.config/git, read-only
#   the guide         AGENTS.md and the skills, read-only
#   the gate          one socket (pulsar-agent-gate): push and pull through
#                     the user's credentials, on the host, under a policy
#
# and nothing else of $HOME: a private tmpfs sits under those mounts. No
# session bus, no flatpak-spawn, no SSH agent. The network stays open (the
# agent needs its API): the sandbox limits what it can READ, not where it
# can send it. SELinux label separation is off, as toolbox has it, so the
# user's files are never relabeled; the mounts do the isolating.
#
# Settings, most specific first. Whatever the agent can write can only
# TIGHTEN, so a sandboxed agent cannot loosen its own next session:
#
#   repo      <root>/.pulsar/agent.toml   sandbox = "on"; push = "off"|"branches"
#   yours     ~/.config/pulsar/agent-projects (per git root; outside the project)
#   global    ~/.config/pulsar/agent.conf
#   default   sandbox off, push on
# ---------------------------------------------------------------------------
AGENT_CONF=${PULSAR_AGENT_CONF:-${XDG_CONFIG_HOME:-$HOME/.config}/pulsar/agent.conf}
AGENT_PROJECTS=${PULSAR_AGENT_PROJECTS:-${XDG_CONFIG_HOME:-$HOME/.config}/pulsar/agent-projects}

# The project an agent started here is working in: the git root, else here.
project_root() {
    # host-git: reads a path, runs nothing
    git -C "${1:-$PWD}" rev-parse --show-toplevel 2>/dev/null || (cd "${1:-$PWD}" && pwd -P)
}

# key (sandbox|push) -> "value <TAB> where it came from", for project $2.
setting_resolve() {
    local key=$1 root=$2 base="" src="" repo=""
    if [ -r "$AGENT_PROJECTS" ]; then
        base=$(awk -F'\t' -v k="$key" -v p="$root" '$1 == k && $2 == p { v = $3 } END { print v }' "$AGENT_PROJECTS")
        [ -z "$base" ] || src="this project, yours"
    fi
    if [ -z "$base" ] && [ -r "$AGENT_CONF" ]; then
        base=$(awk -F' *= *' -v k="$key" '$1 == k { v = $2 } END { print v }' "$AGENT_CONF")
        [ -z "$base" ] || src="global"
    fi
    if [ -z "$base" ]; then
        case "$key" in sandbox) base=off ;; push|wrap) base=on ;; esac
        src=default
    fi
    # The repo file can only tighten: sandbox on; push off or branches.
    if [ -r "${root}/.pulsar/agent.toml" ]; then
        # shellcheck disable=SC2016  # awk's own $2
        repo=$(timeout 5 awk -F' *= *' -v k="$key" '/^[[:space:]]*\[/ { exit } $1 == k { sub(/[[:space:]]*#.*/, "", $2); gsub(/["\047[:space:]]/, "", $2); v = $2 } END { print v }' \
            "${root}/.pulsar/agent.toml" 2>/dev/null) || repo=""
    fi
    case "$key:$repo" in
        # named as the source even when it changes nothing: --no-sandbox
        # (agent_mode) can't overrule the project
        sandbox:on)
            base=on; src="this project: .pulsar/agent.toml" ;;
        push:off)
            [ "$base" = off ] || { base=off; src="this project: .pulsar/agent.toml"; } ;;
        push:branches)
            [ "$base" != on ] || { base=branches; src="this project: .pulsar/agent.toml"; } ;;
    esac
    printf '%s\t%s\n' "$base" "$src"
}

# The sandbox's own home, per agent, persistent: its history and caches live
# here. The user's settings flow IN at every start; nothing flows out but the
# login. A sandboxed agent that edits its own settings -- adds a hook, an MCP
# server -- edits this copy, which the next start overwrites, and which the
# unsandboxed agent never reads. Mounting the real ~/.claude read-write would
# let exactly that run on the host.
SANDBOX_HOMES=${PULSAR_SANDBOX_HOMES:-${XDG_DATA_HOME:-$HOME/.local/share}/pulsar/sandbox}

# Git runs things out of its own files: a hook, core.fsmonitor, any config it
# is pointed at. The project is read-write in here, so each of those the agent
# could write would run on the host the next time you ran git in the project,
# or your editor did in the background. .git/config and .git/hooks being
# read-only closed only the front door. The others:
#
#   .git itself        moved aside, it takes its read-only mounts with it,
#                      and a new .git with a config of the agent's takes its
#                      place; bound onto itself, it is a mount point, and a
#                      mount point cannot be renamed
#   .git/commondir     git then reads config and hooks from wherever it
#                      points; a plain repository never has one
#   submodules         their git directories under .git/modules have a
#                      config and hooks of their own, and a gitlink in the
#                      index plus a .git file or folder anywhere in the tree
#                      makes the user's `git status` run git in it
#   config it names    core.hooksPath (husky's .husky/_), include.path and
#                      includeIf: in the project, they are .git/hooks and
#                      .git/config by another name
#
# What a mount can close is closed before the agent starts. What it cannot --
# a file that does not exist yet, since mounting over it would make it on the
# host -- is checked when the session ends, before Pulsar runs git itself.

# The project whose settings apply here: the git root, or for one of its
# worktrees inside it, the main checkout, so `sandbox on --here` covers both.
settings_root() {
    local r m
    r=$(project_root "${1:-$PWD}")
    if m=$(worktree_main "$r"); then printf '%s\n' "${m%%$'\t'*}"; else printf '%s\n' "$r"; fi
}

# on|off: whether an agent starts sandboxed in project $2, given --sandbox
# (on), --no-sandbox (off) or neither ("") as $1. A repo that says sandbox
# beats --no-sandbox. Call as $(...) || exit 1: a refusal dies in the subshell.
agent_mode() {
    local mode=$1 root=$2 eff
    eff=$(setting_resolve sandbox "$root")
    if [ "$mode" = off ] && [ "${eff#*$'\t'}" = "this project: .pulsar/agent.toml" ]; then
        die "this project's .pulsar/agent.toml says to sandbox agents; remove that line to run one unsandboxed here"
    fi
    [ -n "$mode" ] || mode=${eff%%$'\t'*}
    printf '%s\n' "$mode"
}

AGENT_RUN_USAGE="usage: pulsar agent run <name> [--sandbox|--no-sandbox] [--tmux <session> [--new] [--dir <path> | <path>] [--worktree] [--title <text>] [--prompt <text>]] [-- args]"

# The one place that decides how an agent starts: the shim calls this.
# Only what follows -- reaches the agent. A bare word after the name is the
# session's folder (`--tmux work ~/code/x`), never the agent's first prompt.
agent_run() {
    local name="" mode="" tname="" fresh=0 dir="" tmux=0 worktree=0 bare=""
    AGENT_RUN_TITLE=""; AGENT_RUN_PROMPT=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --sandbox) mode=on ;;
            --no-sandbox) mode=off ;;
            --tmux) [ $# -ge 2 ] || die "--tmux wants a session name"; tmux=1; tname=$2; shift ;;
            --tmux=*) tmux=1; tname=${1#--tmux=} ;;
            --new) fresh=1 ;;
            --worktree) worktree=1 ;;
            --dir) [ $# -ge 2 ] || die "--dir wants a folder"; dir=$2; shift ;;
            --dir=*) dir=${1#--dir=} ;;
            --title) [ $# -ge 2 ] || die "--title wants a title"; AGENT_RUN_TITLE=$2; shift ;;
            --prompt) [ $# -ge 2 ] || die "--prompt wants what to ask the agent"; AGENT_RUN_PROMPT=$2; shift ;;
            --) shift; break ;;
            -*) die "unknown option: $1 (${AGENT_RUN_USAGE})" ;;
            *)
                if [ -z "$name" ]; then name=$1
                elif [ -z "$bare" ]; then bare=$1
                else die "one folder only, got ${bare} and $1; arguments for the agent go after --"
                fi ;;
        esac
        shift
    done
    [ -n "$name" ] || die "$AGENT_RUN_USAGE"
    agent_row "$name" || die "unknown agent: ${name} (known: $(agent_names))"
    if [ -n "$bare" ]; then
        [ "$tmux" = 1 ] || die "a folder goes with --tmux <session>, got ${bare}; arguments for the agent go after --"
        [ -z "$dir" ] || die "two folders, --dir ${dir} and ${bare}"
        [ -d "$bare" ] || die "not a folder: ${bare}; arguments for the agent go after --"
        dir=$bare
    fi
    [ "$tmux" = 1 ] || [ -z "${AGENT_RUN_TITLE:-}${AGENT_RUN_PROMPT:-}" ] || die "--title and --prompt go with --tmux <session>"
    if [ "$tmux" = 1 ]; then
        agent_tmux "$tname" "$name" "$mode" "$fresh" "$dir" "$worktree" "$@"
        return
    fi
    # without --tmux, the agent starts through the Rust front (/usr/bin/pulsar)
    die "agent run without --tmux is /usr/bin/pulsar's"
}
